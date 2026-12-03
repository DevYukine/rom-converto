use crate::nintendo::ctr::constants::{
    CERT_SIG_TYPE_MAX, CERT_SIG_TYPE_MIN, CIA_CERT_CHAIN_SIZE, CIA_CONTENT_INDEX_SIZE,
};
use crate::nintendo::ctr::decrypt::cia::parse_and_decrypt_cia;
use crate::nintendo::ctr::models::certificate::Certificate;
use crate::nintendo::ctr::models::cia::{
    CIA_HEADER_SIZE, CiaFile, CiaFileWithoutContent, CiaHeader,
};
use crate::nintendo::ctr::models::ticket::Ticket;
use crate::nintendo::ctr::models::title_metadata::TitleMetadata;
use crate::nintendo::ctr::seed::SeedSource;
use crate::nintendo::ctr::util::align_64;
use crate::util::{CancelToken, Cancelled, ProgressReporter};
use binrw::{BinRead, BinWrite, Endian};
use byteorder::{BigEndian, ReadBytesExt};
use sha2::{Digest, Sha256};
use std::io::{Cursor, SeekFrom};
use std::path::Path;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufWriter};

/// Buffer size for streaming content files from disk to the CIA output.
const CONTENT_COPY_BUF: usize = 4 * 1024 * 1024;

pub async fn decrypt_from_encrypted_cia(
    input: &Path,
    out_writer: &mut BufWriter<File>,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> anyhow::Result<()> {
    let input_size = tokio::fs::metadata(input).await?.len();
    progress.start(input_size, "Decrypting CIA");

    let input_path = input.to_owned();
    let original_cia = tokio::task::spawn_blocking(move || {
        let mut source = std::fs::File::open(input_path)?;
        CiaFileWithoutContent::read_le(&mut source).map_err(anyhow::Error::from)
    })
    .await??;

    let meta_size = u64::from(original_cia.header.meta_size);
    if meta_size > input_size {
        anyhow::bail!(
            "CIA header declares meta_size {} but source file is only {} bytes",
            meta_size,
            input_size
        );
    }
    let meta_start = input_size - meta_size;
    let mut source = File::open(input).await?;
    source.seek(SeekFrom::Start(meta_start)).await?;

    let mut decrypted_cia = CiaFile {
        header: original_cia.header,
        cert_chain: original_cia.cert_chain,
        ticket: original_cia.ticket,
        tmd: original_cia.tmd,
        content_data: vec![],
        meta_data: None,
    };

    for content_chunk_record in &mut decrypted_cia.tmd.content_chunk_records {
        content_chunk_record.content_type.set_encrypted(false);
    }

    // The preamble byte length is independent of the hash values it carries,
    // so reserve it now, stream the decrypted content past it, then come back
    // and write the finalized preamble. This keeps the decrypt streaming with
    // no scratch files.
    let mut preamble = Cursor::new(Vec::new());
    decrypted_cia.write_le(&mut preamble)?;
    let preamble_len = preamble.get_ref().len() as u64;

    out_writer.write_all(preamble.get_ref()).await?;
    out_writer.flush().await?;

    let out_file = out_writer.get_mut();
    out_file.seek(SeekFrom::Start(preamble_len)).await?;
    let content_hashes = parse_and_decrypt_cia(input, out_file, seeds, progress, cancel).await?;
    progress.finish();

    // Older CIAs produced by this tool never set the header's content_index
    // bitmap. Treat an all-zero bitmap as "every declared record is present"
    // so those files keep decrypting their content instead of silently
    // becoming empty.
    let legacy_all_present = decrypted_cia.header.content_index.iter().all(|&b| b == 0)
        && !decrypted_cia.tmd.content_chunk_records.is_empty();
    let present_count = decrypted_cia
        .tmd
        .content_chunk_records
        .iter()
        .filter(|record| {
            legacy_all_present
                || decrypted_cia
                    .header
                    .has_content_index(record.content_index as usize)
        })
        .count();
    if content_hashes.len() != present_count {
        anyhow::bail!(
            "decrypted {} contents but TMD declares {} present records",
            content_hashes.len(),
            present_count
        );
    }
    let header = &decrypted_cia.header;
    let mut hashes = content_hashes.into_iter();
    for record in decrypted_cia.tmd.content_chunk_records.iter_mut() {
        if (legacy_all_present || header.has_content_index(record.content_index as usize))
            && let Some(hash) = hashes.next()
        {
            record.hash = hash.to_vec();
        }
    }

    for content_info_record in &mut decrypted_cia.tmd.content_info_records {
        let start = content_info_record.content_index_offset as usize;
        let count = content_info_record.content_command_count as usize;
        let end = start + count;
        let mut hasher = Sha256::new();

        let chunks = decrypted_cia
            .tmd
            .content_chunk_records
            .get(start..end)
            .ok_or_else(|| anyhow::anyhow!("TMD content info range out of bounds"))?;
        for chunk in chunks {
            let mut buf = Cursor::new(Vec::new());
            chunk.write_be(&mut buf)?;
            hasher.update(buf.get_ref());
        }

        content_info_record.hash = hasher.finalize().to_vec();
    }

    let mut hasher = Sha256::new();

    for content_info_record in &mut decrypted_cia.tmd.content_info_records {
        let mut cursor = Cursor::new(Vec::new());
        content_info_record
            .content_index_offset
            .write_be(&mut cursor)?;
        content_info_record
            .content_command_count
            .write_be(&mut cursor)?;
        cursor
            .get_mut()
            .extend_from_slice(&content_info_record.hash);

        hasher.update(cursor.get_ref());
    }

    decrypted_cia.tmd.header.content_info_records_hash = hasher.finalize().to_vec();

    let mut finalized = Cursor::new(Vec::new());
    decrypted_cia.write_le(&mut finalized)?;
    if finalized.get_ref().len() as u64 != preamble_len {
        anyhow::bail!("CIA preamble length changed after hash fixup");
    }

    let out_file = out_writer.get_mut();
    let end_pos = out_file.stream_position().await?;
    out_file.seek(SeekFrom::Start(0)).await?;
    out_file.write_all(finalized.get_ref()).await?;
    out_file.seek(SeekFrom::Start(end_pos)).await?;

    if meta_size > 0 {
        let aligned = align_64(end_pos);
        if aligned > end_pos {
            let pad = [0u8; 64];
            out_file
                .write_all(&pad[..(aligned - end_pos) as usize])
                .await?;
        }
        let mut remaining = meta_size;
        let mut buffer = vec![0u8; CONTENT_COPY_BUF];
        while remaining > 0 {
            let len = remaining.min(buffer.len() as u64) as usize;
            source.read_exact(&mut buffer[..len]).await?;
            out_file.write_all(&buffer[..len]).await?;
            remaining -= len as u64;
        }
    }

    Ok(())
}

/// Inputs for [`write_cia`]. `path` is the CDN directory holding the
/// content `.app` files; each metadata path is paired with its already
/// parsed value because the certificate chain is read from the file
/// while the parsed struct supplies the record list.
pub struct CiaWriteArgs<'a> {
    pub path: &'a Path,
    pub tmd_path: &'a Path,
    pub tmd: TitleMetadata,
    pub tik_path: &'a Path,
    pub tik: Ticket,
    pub progress: &'a dyn ProgressReporter,
    pub cancel: &'a CancelToken,
}

/// Writes a CIA, streaming content files from disk straight to the output.
///
/// Peak memory is bounded by the TMD/ticket preamble (a few KB) plus a 4 MB
/// copy buffer.
pub async fn write_cia(out: &mut BufWriter<File>, args: CiaWriteArgs<'_>) -> anyhow::Result<()> {
    let CiaWriteArgs {
        path,
        tmd_path,
        tmd,
        tik_path,
        tik,
        progress,
        cancel,
    } = args;
    // Pre-scan for content files missing from the CDN directory. An optional
    // content (e.g. DLC not owned by the account) can legitimately be
    // absent; anything else missing is a hard error.
    let mut present_indices: Vec<usize> = Vec::new();
    for (i, record) in tmd.content_chunk_records.iter().enumerate() {
        let content_file = format!("{:08x}", record.content_id);
        let content_path = path.join(&content_file);
        match tokio::fs::metadata(&content_path).await {
            Ok(_) => present_indices.push(i),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if record.content_type.is_optional() {
                    progress.warn(&format!(
                        "skipping missing optional content {}",
                        content_path.display()
                    ));
                } else {
                    anyhow::bail!("missing content file {}", content_path.display());
                }
            }
            Err(e) => return Err(e.into()),
        }
    }

    let total_content_size: u64 = present_indices
        .iter()
        .map(|&i| tmd.content_chunk_records[i].content_size)
        .sum();
    progress.start(total_content_size, "Building CIA");

    let tmd_certs = read_certificate_chain(tmd_path).await?;
    let tik_certs = read_certificate_chain(tik_path).await?;
    let cert_chain: Vec<Certificate> = merge_certificate_chains(tmd_certs, tik_certs);

    // Ticket and TMD have variable BinWrite sizes. Serialize them to scratch
    // buffers so the CIA header declares lengths that match BinRead.
    let mut tmd_buf = Vec::new();
    tmd.write_options(&mut Cursor::new(&mut tmd_buf), Endian::Big, ())?;
    let tmd_size = tmd_buf.len() as u32;

    let mut tik_buf = Vec::new();
    tik.write_options(&mut Cursor::new(&mut tik_buf), Endian::Big, ())?;
    let ticket_size = tik_buf.len() as u32;

    // CiaFileWithoutContent::write_options emits header → cert → ticket →
    // TMD → padding up to content_start, which is the full preamble.
    let mut cia_wo = CiaFileWithoutContent {
        header: CiaHeader {
            header_size: CIA_HEADER_SIZE,
            cia_type: 0,
            version: 0,
            cert_chain_size: CIA_CERT_CHAIN_SIZE,
            ticket_size,
            tmd_size,
            meta_size: 0,
            content_size: total_content_size,
            content_index: vec![0u8; CIA_CONTENT_INDEX_SIZE],
        },
        cert_chain,
        ticket: tik,
        tmd,
    };
    for &i in &present_indices {
        let content_index = cia_wo.tmd.content_chunk_records[i].content_index;
        cia_wo.header.set_content_index(content_index as usize);
    }

    let mut preamble = Vec::new();
    cia_wo.write_options(&mut Cursor::new(&mut preamble), Endian::Little, ())?;
    out.write_all(&preamble).await?;

    // Stream each surviving content file directly to the output. The size
    // check below is what stops a truncated/corrupt .app from producing a
    // CIA whose header content_size disagrees with the bytes actually
    // written.
    let mut buf = vec![0u8; CONTENT_COPY_BUF];
    for &i in &present_indices {
        let entry = &cia_wo.tmd.content_chunk_records[i];
        let content_file = format!("{:08x}", entry.content_id);
        let content_path = path.join(&content_file);

        let actual_size = tokio::fs::metadata(&content_path).await?.len();
        if actual_size != entry.content_size {
            anyhow::bail!(
                "content file {} size mismatch: TMD declares {} bytes but file is {} bytes",
                content_path.display(),
                entry.content_size,
                actual_size,
            );
        }

        let mut f = File::open(&content_path).await?;
        let mut written: u64 = 0;
        loop {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let n = f.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).await?;
            progress.inc(n as u64);
            written += n as u64;
        }
        if written != entry.content_size {
            anyhow::bail!(
                "content file {} short read: expected {} bytes, got {}",
                content_path.display(),
                entry.content_size,
                written,
            );
        }
    }

    out.flush().await?;
    progress.finish();

    Ok(())
}

/// Reads the certificate chain that trails a TMD or Ticket file.
async fn read_certificate_chain(file_path: &Path) -> anyhow::Result<Vec<Certificate>> {
    let content = tokio::fs::read(file_path).await?;
    let mut cursor = Cursor::new(&content);

    // The file starts with either a TMD or a Ticket; certificates follow, so
    // parse the leading structure only to advance the cursor past it.
    let start_pos = cursor.position();
    if TitleMetadata::read_options(&mut cursor, Endian::Big, ()).is_err() {
        std::io::Seek::seek(&mut cursor, SeekFrom::Start(start_pos))?;
        Ticket::read_options(&mut cursor, Endian::Big, ())
            .map_err(|_| anyhow::anyhow!("file is neither TMD nor ticket"))?;
    }

    let mut certificates = Vec::new();

    while cursor.position() < content.len() as u64 {
        if content.len() as u64 - cursor.position() < 4 {
            break;
        }

        // Peek at the sig type so the loop stops cleanly when the trailing
        // region hits padding or unrelated data instead of a valid cert.
        let pos = cursor.position();
        let sig_type_bytes = match ReadBytesExt::read_u32::<BigEndian>(&mut cursor) {
            Ok(val) => val,
            Err(_) => break,
        };
        std::io::Seek::seek(&mut cursor, SeekFrom::Start(pos))?;

        if !matches!(sig_type_bytes, CERT_SIG_TYPE_MIN..=CERT_SIG_TYPE_MAX) {
            break;
        }

        match Certificate::read_options(&mut cursor, Endian::Big, ()) {
            Ok(cert) => certificates.push(cert),
            Err(_) => break,
        }
    }

    Ok(certificates)
}

/// Merges the TMD and Ticket certificate chains into the CIA cert chain.
fn merge_certificate_chains(
    tmd_certs: Vec<Certificate>,
    tik_certs: Vec<Certificate>,
) -> Vec<Certificate> {
    fn get_cert_name(cert: &Certificate) -> String {
        String::from_utf8_lossy(&cert.name)
            .trim_end_matches('\0')
            .to_string()
    }

    // CIA cert chain order is CA, then XS, then CP. CA may live in either source.
    let ca = tmd_certs
        .iter()
        .chain(tik_certs.iter())
        .find(|c| get_cert_name(c).starts_with("CA"));
    let xs = tik_certs
        .iter()
        .find(|c| get_cert_name(c).starts_with("XS"));
    let cp = tmd_certs
        .iter()
        .find(|c| get_cert_name(c).starts_with("CP"));

    ca.into_iter().chain(xs).chain(cp).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::ctr::models::cia::CiaFile;
    use crate::nintendo::ctr::models::title_metadata::ContentType;
    use crate::nintendo::ctr::test_fixtures::{append_be, make_cert, make_ticket, make_tmd};
    use crate::util::NoProgress;

    #[test]
    fn tmd_with_trailing_certs_parses_as_tmd() {
        let tmd = make_tmd(
            0x0004000000030000,
            vec![(0, 0, vec![0u8; 16], [0u8; 32])],
            false,
        );
        let mut buf = Vec::new();
        append_be(&mut buf, &tmd);
        append_be(&mut buf, &make_cert(b"CP0000000b", 0xBB));
        append_be(&mut buf, &make_cert(b"CA00000003", 0xAA));

        let mut cursor = Cursor::new(&buf);
        let tmd_read =
            TitleMetadata::read_options(&mut cursor, Endian::Big, ()).expect("TMD should parse");
        assert_eq!(tmd_read.header.content_count, 1);
    }

    #[tokio::test]
    async fn write_cia_streams_content_and_parses_back() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn = tmp.path();

        let make_content = |seed: u8, len: usize| -> Vec<u8> {
            (0..len).map(|i| seed.wrapping_add(i as u8)).collect()
        };

        let content_a = make_content(0x11, 0x1800);
        let content_b = make_content(0x77, 0x900);

        let hash_of = |data: &[u8]| -> [u8; 32] {
            let mut h = Sha256::new();
            h.update(data);
            let d = h.finalize();
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&d);
            arr
        };
        let hash_a = hash_of(&content_a);
        let hash_b = hash_of(&content_b);

        // Content files named by content_id (lowercase hex, 8 chars).
        std::fs::write(cdn.join("00000000"), &content_a).unwrap();
        std::fs::write(cdn.join("00000001"), &content_b).unwrap();

        let title_id = 0x0004000000030000u64;
        let tmd = make_tmd(
            title_id,
            vec![
                (0, 0, content_a.clone(), hash_a),
                (1, 1, content_b.clone(), hash_b),
            ],
            false,
        );
        let ticket = make_ticket(title_id);

        // Write TMD file: serialized TMD + trailing CP + CA cert.
        let tmd_path = cdn.join("tmd");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &tmd);
            append_be(&mut buf, &make_cert(b"CP0000000b", 0xBB));
            append_be(&mut buf, &make_cert(b"CA00000003", 0xAA));
            std::fs::write(&tmd_path, &buf).unwrap();
        }

        // Write Ticket file: serialized Ticket + trailing XS cert.
        let tik_path = cdn.join("cetk");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &ticket);
            append_be(&mut buf, &make_cert(b"XS0000000c", 0xCC));
            std::fs::write(&tik_path, &buf).unwrap();
        }

        let out_path = cdn.join("out.cia");
        {
            let f = File::create(&out_path).await.unwrap();
            let mut out = BufWriter::new(f);
            write_cia(
                &mut out,
                CiaWriteArgs {
                    path: cdn,
                    tmd_path: &tmd_path,
                    tmd: tmd.clone(),
                    tik_path: &tik_path,
                    tik: ticket,
                    progress: &NoProgress,
                    cancel: &CancelToken::new(),
                },
            )
            .await
            .unwrap();
            out.flush().await.unwrap();
        }

        // Parse the result with the normal CIA reader and assert layout.
        let bytes = std::fs::read(&out_path).unwrap();
        let cia = CiaFile::read_options(&mut Cursor::new(&bytes), Endian::Little, ())
            .expect("streamed CIA must round-trip via BinRead");

        assert_eq!(cia.tmd.header.title_id, title_id);
        assert_eq!(cia.tmd.content_chunk_records.len(), 2);
        assert_eq!(
            cia.header.content_size as usize,
            content_a.len() + content_b.len()
        );
        assert_eq!(&cia.content_data[..content_a.len()], content_a.as_slice());
        assert_eq!(&cia.content_data[content_a.len()..], content_b.as_slice());
        // Cert chain should be non-empty; exact count depends on
        // merge_certificate_chains ordering and BinRead's cert-chain parse.
        assert!(!cia.cert_chain.is_empty());
    }

    #[tokio::test]
    async fn write_cia_verifies_via_streaming_verify() {
        // End-to-end: write_cia → verify_cia (streaming content hashes, &CancelToken::new()).
        let tmp = tempfile::tempdir().unwrap();
        let cdn = tmp.path();

        let content_a: Vec<u8> = (0u16..0x2000).map(|i| (i as u8).wrapping_mul(7)).collect();
        let hash_a = {
            let mut h = Sha256::new();
            h.update(&content_a);
            let d = h.finalize();
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&d);
            arr
        };
        std::fs::write(cdn.join("00000000"), &content_a).unwrap();

        let title_id = 0x0004000000110000u64;
        let tmd = make_tmd(title_id, vec![(0, 0, content_a.clone(), hash_a)], false);
        let ticket = make_ticket(title_id);

        let tmd_path = cdn.join("tmd");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &tmd);
            append_be(&mut buf, &make_cert(b"CP0000000b", 0xBB));
            append_be(&mut buf, &make_cert(b"CA00000003", 0xAA));
            std::fs::write(&tmd_path, &buf).unwrap();
        }
        let tik_path = cdn.join("cetk");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &ticket);
            append_be(&mut buf, &make_cert(b"XS0000000c", 0xCC));
            std::fs::write(&tik_path, &buf).unwrap();
        }

        let out_path = cdn.join("streamed.cia");
        {
            let f = File::create(&out_path).await.unwrap();
            let mut out = BufWriter::new(f);
            write_cia(
                &mut out,
                CiaWriteArgs {
                    path: cdn,
                    tmd_path: &tmd_path,
                    tmd,
                    tik_path: &tik_path,
                    tik: ticket,
                    progress: &NoProgress,
                    cancel: &CancelToken::new(),
                },
            )
            .await
            .unwrap();
            out.flush().await.unwrap();
        }

        use crate::nintendo::ctr::verify::{CtrVerifyOptions, verify_cia};
        let result = verify_cia(
            &out_path,
            &CtrVerifyOptions {
                verify_content_hashes: true,
            },
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(result.title_id, format!("{title_id:016X}"));
        assert_eq!(result.content_hashes_valid, Some(true));
    }

    #[tokio::test]
    async fn write_cia_rejects_truncated_content_file() {
        // Defensive boundary check: if a content file on disk is shorter than
        // what the TMD declares, write_cia must surface an error rather than
        // produce a corrupt CIA whose header content_size disagrees with the
        // bytes actually written.
        let tmp = tempfile::tempdir().unwrap();
        let cdn = tmp.path();

        let declared: Vec<u8> = (0..0x1000u16).map(|i| (i as u8).wrapping_mul(11)).collect();
        let hash = {
            let mut h = Sha256::new();
            h.update(&declared);
            let d = h.finalize();
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&d);
            arr
        };
        // Write only HALF the declared bytes to disk.
        std::fs::write(cdn.join("00000000"), &declared[..0x800]).unwrap();

        let title_id = 0x0004000000220000u64;
        let tmd = make_tmd(title_id, vec![(0, 0, declared, hash)], false);
        let ticket = make_ticket(title_id);

        let tmd_path = cdn.join("tmd");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &tmd);
            append_be(&mut buf, &make_cert(b"CP0000000b", 0xBB));
            append_be(&mut buf, &make_cert(b"CA00000003", 0xAA));
            std::fs::write(&tmd_path, &buf).unwrap();
        }
        let tik_path = cdn.join("cetk");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &ticket);
            append_be(&mut buf, &make_cert(b"XS0000000c", 0xCC));
            std::fs::write(&tik_path, &buf).unwrap();
        }

        let out_path = cdn.join("truncated.cia");
        let f = File::create(&out_path).await.unwrap();
        let mut out = BufWriter::new(f);
        let err = write_cia(
            &mut out,
            CiaWriteArgs {
                path: cdn,
                tmd_path: &tmd_path,
                tmd,
                tik_path: &tik_path,
                tik: ticket,
                progress: &NoProgress,
                cancel: &CancelToken::new(),
            },
        )
        .await
        .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("size mismatch"),
            "expected size-mismatch error, got: {msg}"
        );
    }

    #[tokio::test]
    async fn write_cia_rejects_oversized_content_file() {
        // Same defensive check, opposite direction: a file that's longer than
        // the TMD declares must also fail loudly.
        let tmp = tempfile::tempdir().unwrap();
        let cdn = tmp.path();

        let declared: Vec<u8> = (0..0x800u16).map(|i| (i as u8).wrapping_mul(13)).collect();
        let hash = {
            let mut h = Sha256::new();
            h.update(&declared);
            let d = h.finalize();
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&d);
            arr
        };
        // Write 0x1000 bytes when TMD declares 0x800.
        let on_disk: Vec<u8> = (0..0x1000u16).map(|i| i as u8).collect();
        std::fs::write(cdn.join("00000000"), &on_disk).unwrap();

        let title_id = 0x0004000000330000u64;
        let tmd = make_tmd(title_id, vec![(0, 0, declared, hash)], false);
        let ticket = make_ticket(title_id);

        let tmd_path = cdn.join("tmd");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &tmd);
            append_be(&mut buf, &make_cert(b"CP0000000b", 0xBB));
            append_be(&mut buf, &make_cert(b"CA00000003", 0xAA));
            std::fs::write(&tmd_path, &buf).unwrap();
        }
        let tik_path = cdn.join("cetk");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &ticket);
            append_be(&mut buf, &make_cert(b"XS0000000c", 0xCC));
            std::fs::write(&tik_path, &buf).unwrap();
        }

        let out_path = cdn.join("oversized.cia");
        let f = File::create(&out_path).await.unwrap();
        let mut out = BufWriter::new(f);
        let err = write_cia(
            &mut out,
            CiaWriteArgs {
                path: cdn,
                tmd_path: &tmd_path,
                tmd,
                tik_path: &tik_path,
                tik: ticket,
                progress: &NoProgress,
                cancel: &CancelToken::new(),
            },
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("size mismatch"),
            "expected size-mismatch error, got: {err}"
        );
    }

    /// A CIA whose header declares a Meta section must keep that section in
    /// the decrypted output, both in the header's meta_size field and as
    /// trailing bytes after the content.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_from_encrypted_cia_preserves_meta_section() {
        use crate::nintendo::ctr::test_fixtures::{make_meta, synth_cia_with_meta};

        let meta = make_meta(0x5A);
        let (_tmp, in_path, expected_meta, expected_meta_size) = synth_cia_with_meta(meta);
        let out_path = in_path.with_extension("dec.cia");

        let f = File::create(&out_path).await.unwrap();
        let mut out = BufWriter::new(f);
        decrypt_from_encrypted_cia(
            &in_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        out.flush().await.unwrap();
        drop(out);

        let bytes = std::fs::read(&out_path).unwrap();
        let cia = CiaFile::read_options(&mut Cursor::new(&bytes), Endian::Little, ())
            .expect("decrypted CIA must parse");

        assert_eq!(
            cia.header.meta_size, expected_meta_size,
            "decrypted header must keep the meta_size declaration",
        );
        let meta_out = cia
            .meta_data
            .as_ref()
            .expect("decrypted CIA must keep its meta section");
        assert_eq!(
            meta_out.dependency_list, expected_meta.dependency_list,
            "dependency_list must round-trip through decrypt",
        );
        assert_eq!(
            meta_out.reserved1, expected_meta.reserved1,
            "reserved1 must round-trip through decrypt",
        );
        assert_eq!(
            meta_out.core_version, expected_meta.core_version,
            "core_version must round-trip through decrypt",
        );
        assert_eq!(
            meta_out.reserved2, expected_meta.reserved2,
            "reserved2 must round-trip through decrypt",
        );
        assert_eq!(
            meta_out.icon_data, expected_meta.icon_data,
            "icon_data must round-trip through decrypt",
        );

        // Tail bytes must exactly equal the serialized meta block.
        let mut expected_tail = Vec::new();
        expected_meta
            .write_options(&mut Cursor::new(&mut expected_tail), Endian::Little, ())
            .unwrap();
        let actual_tail = &bytes[bytes.len() - expected_tail.len()..];
        assert_eq!(actual_tail, expected_tail.as_slice(), "meta tail bytes");
    }

    /// A CIA whose header declares meta_size = 0 must not gain a meta block
    /// in the decrypted output.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_from_encrypted_cia_skips_meta_when_absent() {
        use crate::nintendo::ctr::models::cia::MetaData;
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_meta;

        let placeholder = MetaData {
            dependency_list: vec![0u8; 0x180],
            reserved1: vec![0u8; 0x180],
            core_version: 0,
            reserved2: vec![0u8; 0xFC],
            icon_data: vec![0u8; 0x36C0],
        };
        let (_tmp, in_path, _, meta_size_with) = synth_cia_with_meta(placeholder);

        // meta_size lives at header offset 0x14.
        {
            let mut bytes = std::fs::read(&in_path).unwrap();
            bytes[0x14..0x18].copy_from_slice(&0u32.to_le_bytes());
            let new_len = bytes.len() - meta_size_with as usize;
            bytes.truncate(new_len);
            std::fs::write(&in_path, &bytes).unwrap();
        }

        let out_path = in_path.with_extension("dec.cia");
        let f = File::create(&out_path).await.unwrap();
        let mut out = BufWriter::new(f);
        decrypt_from_encrypted_cia(
            &in_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        out.flush().await.unwrap();
        drop(out);

        let bytes = std::fs::read(&out_path).unwrap();
        let cia = CiaFile::read_options(&mut Cursor::new(&bytes), Endian::Little, ())
            .expect("decrypted CIA must parse");
        assert_eq!(cia.header.meta_size, 0, "header must keep meta_size = 0");
        assert!(
            cia.meta_data.is_none(),
            "no meta input must not produce a meta output",
        );
    }

    /// Regression for issue #7: a content_id whose hex form carries a digit
    /// A-F must round-trip through decrypt. The writer used uppercase hex for
    /// the `.ncch` scratch name while the read-back used lowercase, so on a
    /// case-sensitive filesystem (Linux) the read missed the file with ENOENT,
    /// producing a 0-byte output and orphaned `.ncch` fragments. DLCs tripped
    /// it because they carry enough contents that at least one id lands >= 0x0A.
    /// On case-insensitive macOS/Windows the two spellings alias the same file,
    /// which is why it never reproduced on the dev machine; this test only
    /// fails on the buggy code on a case-sensitive FS (the CI runners).
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_from_encrypted_cia_round_trips_letter_bearing_content_id() {
        use crate::nintendo::ctr::test_fixtures::synth_encrypted_cia_multi_content;

        let ids = [0x0000_0000u32, 0x0000_ABCDu32];
        let (_tmp, in_path, contents) = synth_encrypted_cia_multi_content(&ids);
        let out_path = in_path.with_extension("dec.cia");

        let f = File::create(&out_path).await.unwrap();
        let mut out = BufWriter::new(f);
        decrypt_from_encrypted_cia(
            &in_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .expect("decrypt must succeed for a content_id containing hex letters");
        out.flush().await.unwrap();
        drop(out);

        let bytes = std::fs::read(&out_path).unwrap();
        let cia = CiaFile::read_options(&mut Cursor::new(&bytes), Endian::Little, ())
            .expect("decrypted CIA must parse");

        assert_eq!(cia.tmd.content_chunk_records.len(), 2);
        assert_eq!(cia.tmd.content_chunk_records[0].content_id, ids[0]);
        assert_eq!(cia.tmd.content_chunk_records[1].content_id, ids[1]);

        // Each id must map back to its own content, proving the read-back read
        // the correct per-content file rather than cross-wiring or zeroing.
        let split = contents[0].len();
        assert_eq!(&cia.content_data[..split], contents[0].as_slice());
        assert_eq!(&cia.content_data[split..], contents[1].as_slice());

        // On success the scratch `.ncch` files must be cleaned up.
        let leftover_ncch = std::fs::read_dir(in_path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("ncch"));
        assert!(!leftover_ncch, "scratch .ncch files were left behind");
    }

    #[tokio::test]
    async fn cia_with_out_of_bounds_tmd_info_range_is_rejected_at_parse() {
        use crate::nintendo::ctr::test_fixtures::synth_encrypted_cia_multi_content;

        let (_tmp, in_path, _) = synth_encrypted_cia_multi_content(&[0]);
        let bytes = std::fs::read(&in_path).unwrap();
        let mut cia = CiaFile::read_le(&mut Cursor::new(bytes)).unwrap();
        cia.tmd.content_info_records[1].content_index_offset = 2;
        cia.tmd.content_info_records[1].content_command_count = 0;
        let mut malformed = Cursor::new(Vec::new());
        cia.write_le(&mut malformed).unwrap();
        std::fs::write(&in_path, malformed.into_inner()).unwrap();

        let file = File::create(in_path.with_extension("dec.cia"))
            .await
            .unwrap();
        let mut out = BufWriter::new(file);
        let error = decrypt_from_encrypted_cia(
            &in_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("TMD content info range out of bounds")
        );
    }

    // Older CIAs produced by this tool never set the header's content_index
    // bitmap; one with an all-zero bitmap must still decrypt every declared
    // record instead of producing empty output.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_from_encrypted_cia_legacy_all_zero_index_decrypts_all() {
        use crate::nintendo::ctr::test_fixtures::synth_encrypted_cia_multi_content;

        let ids = [0x0000_0000u32, 0x0000_0001u32];
        let (_tmp, in_path, contents) = synth_encrypted_cia_multi_content(&ids);

        // Zero out the header's content_index bitmap (offset 0x20, length
        // 0x2000) to simulate a legacy CIA that never populated it.
        {
            let mut bytes = std::fs::read(&in_path).unwrap();
            bytes[0x20..0x20 + 0x2000].fill(0);
            std::fs::write(&in_path, &bytes).unwrap();
        }

        let out_path = in_path.with_extension("dec.cia");
        let f = File::create(&out_path).await.unwrap();
        let mut out = BufWriter::new(f);
        decrypt_from_encrypted_cia(
            &in_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .expect("an all-zero content_index must fall back to decrypting every record");
        out.flush().await.unwrap();
        drop(out);

        let bytes = std::fs::read(&out_path).unwrap();
        let cia = CiaFile::read_options(&mut Cursor::new(&bytes), Endian::Little, ())
            .expect("decrypted CIA must parse");

        assert_eq!(cia.tmd.content_chunk_records.len(), 2);
        let split = contents[0].len();
        assert_eq!(
            cia.content_data.len(),
            contents[0].len() + contents[1].len(),
            "both contents must be decrypted, not zero"
        );
        assert_eq!(&cia.content_data[..split], contents[0].as_slice());
        assert_eq!(&cia.content_data[split..], contents[1].as_slice());
        assert_ne!(
            cia.tmd.content_chunk_records[0].hash,
            vec![0u8; 32],
            "record 0 must get a recomputed hash"
        );
        assert_ne!(
            cia.tmd.content_chunk_records[1].hash,
            vec![0u8; 32],
            "record 1 must get a recomputed hash"
        );
    }

    /// Sets up a CDN directory with a 3-record TMD (content_id 0/1/2) where
    /// content_id 1 is not written to disk. Returns the CDN dir, tmd/tik
    /// paths, and the TMD (with the caller free to tweak record 1's
    /// content_type before calling `write_cia`).
    fn cdn_with_missing_middle_content(
        title_id: u64,
        missing_content_type: ContentType,
    ) -> (
        tempfile::TempDir,
        std::path::PathBuf,
        std::path::PathBuf,
        TitleMetadata,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let cdn = tmp.path();

        let make_content = |seed: u8, len: usize| -> Vec<u8> {
            (0..len).map(|i| seed.wrapping_add(i as u8)).collect()
        };
        let hash_of = |data: &[u8]| -> [u8; 32] {
            let mut h = Sha256::new();
            h.update(data);
            let d = h.finalize();
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&d);
            arr
        };

        let content_a = make_content(0x11, 0x800);
        let content_c = make_content(0x33, 0x400);
        std::fs::write(cdn.join("00000000"), &content_a).unwrap();
        // content_id 1 is intentionally not written to disk.
        std::fs::write(cdn.join("00000002"), &content_c).unwrap();

        let mut tmd = make_tmd(
            title_id,
            vec![
                (0, 0, content_a.clone(), hash_of(&content_a)),
                (1, 1, vec![0u8; 0x400], [0u8; 32]),
                (2, 2, content_c.clone(), hash_of(&content_c)),
            ],
            false,
        );
        tmd.content_chunk_records[1].content_type = missing_content_type;

        let tmd_path = cdn.join("tmd");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &tmd);
            append_be(&mut buf, &make_cert(b"CP0000000b", 0xBB));
            append_be(&mut buf, &make_cert(b"CA00000003", 0xAA));
            std::fs::write(&tmd_path, &buf).unwrap();
        }
        let tik_path = cdn.join("cetk");
        {
            let ticket = make_ticket(title_id);
            let mut buf = Vec::new();
            append_be(&mut buf, &ticket);
            append_be(&mut buf, &make_cert(b"XS0000000c", 0xCC));
            std::fs::write(&tik_path, &buf).unwrap();
        }

        (tmp, tmd_path, tik_path, tmd)
    }

    #[tokio::test]
    async fn write_cia_skips_missing_optional_content() {
        let title_id = 0x0004000000040000u64;
        let (tmp, tmd_path, tik_path, tmd) =
            cdn_with_missing_middle_content(title_id, ContentType(0x4001));
        let cdn = tmp.path();
        let ticket = make_ticket(title_id);

        let out_path = cdn.join("out.cia");
        let f = File::create(&out_path).await.unwrap();
        let mut out = BufWriter::new(f);
        write_cia(
            &mut out,
            CiaWriteArgs {
                path: cdn,
                tmd_path: &tmd_path,
                tmd,
                tik_path: &tik_path,
                tik: ticket,
                progress: &NoProgress,
                cancel: &CancelToken::new(),
            },
        )
        .await
        .unwrap();
        out.flush().await.unwrap();

        let bytes = std::fs::read(&out_path).unwrap();
        let cia = CiaFile::read_options(&mut Cursor::new(&bytes), Endian::Little, ())
            .expect("CIA with a skipped optional content must still parse");

        assert_eq!(
            cia.tmd.content_chunk_records.len(),
            3,
            "TMD keeps all records intact"
        );
        assert_eq!(cia.header.content_size, 0x800 + 0x400);
        assert!(cia.header.has_content_index(0));
        assert!(
            !cia.header.has_content_index(1),
            "missing optional content must not be marked present"
        );
        assert!(cia.header.has_content_index(2));
    }

    #[tokio::test]
    async fn write_cia_fails_on_missing_required_content() {
        let title_id = 0x0004000000050000u64;
        let (tmp, tmd_path, tik_path, tmd) =
            cdn_with_missing_middle_content(title_id, ContentType(0x0001));
        let cdn = tmp.path();
        let ticket = make_ticket(title_id);

        let out_path = cdn.join("out.cia");
        let f = File::create(&out_path).await.unwrap();
        let mut out = BufWriter::new(f);
        let err = write_cia(
            &mut out,
            CiaWriteArgs {
                path: cdn,
                tmd_path: &tmd_path,
                tmd,
                tik_path: &tik_path,
                tik: ticket,
                progress: &NoProgress,
                cancel: &CancelToken::new(),
            },
        )
        .await
        .unwrap_err();

        let msg = err.to_string();
        assert!(
            msg.contains("00000001"),
            "error must name the missing content path, got: {msg}"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_partial_cia_round_trips() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_ncch_header_bytes};

        let title_id = SYNTH_CIA_TITLE_ID;
        let tmp = tempfile::tempdir().unwrap();
        let cdn = tmp.path();

        let mut content_a = make_ncch_header_bytes(title_id);
        content_a[0x40] = 0xAA;
        let mut content_c = make_ncch_header_bytes(title_id);
        content_c[0x40] = 0xCC;

        let hash_of = |data: &[u8]| -> [u8; 32] {
            let mut h = Sha256::new();
            h.update(data);
            let d = h.finalize();
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&d);
            arr
        };
        let hash_a = hash_of(&content_a);
        let hash_c = hash_of(&content_c);

        std::fs::write(cdn.join("00000000"), &content_a).unwrap();
        // content_id 1 is optional and intentionally missing from the CDN directory.
        std::fs::write(cdn.join("00000002"), &content_c).unwrap();

        let mut tmd = make_tmd(
            title_id,
            vec![
                (0, 0, content_a.clone(), hash_a),
                (1, 1, make_ncch_header_bytes(title_id), [0u8; 32]),
                (2, 2, content_c.clone(), hash_c),
            ],
            false,
        );
        tmd.content_chunk_records[1].content_type = ContentType(0x4000);

        let ticket = make_ticket(title_id);

        let tmd_path = cdn.join("tmd");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &tmd);
            append_be(&mut buf, &make_cert(b"CP0000000b", 0xBB));
            append_be(&mut buf, &make_cert(b"CA00000003", 0xAA));
            std::fs::write(&tmd_path, &buf).unwrap();
        }
        let tik_path = cdn.join("cetk");
        {
            let mut buf = Vec::new();
            append_be(&mut buf, &ticket);
            append_be(&mut buf, &make_cert(b"XS0000000c", 0xCC));
            std::fs::write(&tik_path, &buf).unwrap();
        }

        let out_path = cdn.join("partial.cia");
        {
            let f = File::create(&out_path).await.unwrap();
            let mut out = BufWriter::new(f);
            write_cia(
                &mut out,
                CiaWriteArgs {
                    path: cdn,
                    tmd_path: &tmd_path,
                    tmd,
                    tik_path: &tik_path,
                    tik: ticket,
                    progress: &NoProgress,
                    cancel: &CancelToken::new(),
                },
            )
            .await
            .unwrap();
            out.flush().await.unwrap();
        }

        let dec_path = cdn.join("partial.dec.cia");
        let f = File::create(&dec_path).await.unwrap();
        let mut out = BufWriter::new(f);
        decrypt_from_encrypted_cia(
            &out_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .expect("decrypt must succeed for a CIA with a skipped optional content");
        out.flush().await.unwrap();
        drop(out);

        let bytes = std::fs::read(&dec_path).unwrap();
        let cia = CiaFile::read_options(&mut Cursor::new(&bytes), Endian::Little, ())
            .expect("decrypted CIA must parse");

        assert_eq!(cia.tmd.content_chunk_records.len(), 3);
        assert_eq!(
            cia.tmd.content_chunk_records[0].hash,
            hash_a.to_vec(),
            "present record 0 must get its recomputed hash"
        );
        assert_eq!(
            cia.tmd.content_chunk_records[2].hash,
            hash_c.to_vec(),
            "present record 2 must get its recomputed hash"
        );
        assert_eq!(
            cia.tmd.content_chunk_records[1].hash,
            vec![0u8; 32],
            "absent record's hash must be left untouched"
        );
    }
}
