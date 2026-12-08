use aes::{
    Aes128,
    cipher::{BlockModeEncrypt, KeyIvInit, StreamCipher},
};
use anyhow::{Context, Result, anyhow};
use binrw::{BinRead, BinWrite};
use byteorder::{BigEndian, ByteOrder, LittleEndian};
use log::{debug, info};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufWriter};

use crate::nintendo::ctr::constants::{
    CTR_MEDIA_UNIT_SIZE, CTR_NCSD_PARTITIONS, EXEFS_ENTRY_SIZE, EXEFS_HEADER_SIZE,
    EXEFS_MAX_FILE_ENTRIES, EXEFS_SECTION_BANNER, EXEFS_SECTION_ICON,
    NCCH_FLAGS_EXTRA_CRYPTO_INDEX, NCCH_FLAGS_OFFSET, NCCH_FLAGS7_FIXED_KEY, NCCH_FLAGS7_NOCRYPTO,
    NCCH_FLAGS7_SEED_CRYPTO, NCCH_MAGIC_OFFSET, NCSD_PARTITION_COUNT, NCSD_PARTITION_ENTRY_SIZE,
    NCSD_PARTITION_TABLE_OFFSET, key_x,
};
use crate::nintendo::ctr::copy_to_private_scratch;
use crate::nintendo::ctr::decrypt::cia::{
    Aes128Ctr, derive_ctr_key, extra_crypto_index, fixed_key, get_ncch_aes_counter, get_new_key,
    read_ncsd_title_id,
};
use crate::nintendo::ctr::decrypt::model::NcchSection;
use crate::nintendo::ctr::decrypt::util::{derive_title_key_from_ticket, gen_iv};
use crate::nintendo::ctr::models::cia::{
    CIA_HEADER_SIZE, CiaFile, CiaFileWithoutContent, CiaHeader,
};
use crate::nintendo::ctr::models::exe_fs_header::ExeFSHeader;
use crate::nintendo::ctr::models::ncch_header::NcchHeader;
use crate::nintendo::ctr::models::title_metadata::{ContentInfoRecord, TitleMetadata};
use crate::nintendo::ctr::seed::SeedSource;
use crate::nintendo::ctr::util::{align_64, is_twl_title_id, mirrored_output, run_batch};
use crate::nintendo::ctr::z3ds::models::underlying_magic;
use crate::util::embedded_keys::EmbeddedKey;
use crate::util::{CancelToken, Cancelled, ProgressReporter, scratch_output_file};

const ENCRYPT_EXTS: &[&str] = &["cia", "3ds", "cci", "cxi"];
const COPY_BUF: usize = 4 * 1024 * 1024;
const CRYPTO_BUF: usize = 4 * 1024 * 1024;

/// Derives the output path for an encrypted ROM by inserting `.encrypted`
/// before the file extension.
pub fn derive_encrypted_path(input: &Path) -> PathBuf {
    crate::util::with_tag(input, "encrypted")
}

/// Re-encrypt the decrypted NCSD or NCCH ROM at `input` to `output`.
pub async fn encrypt_rom(
    input: &Path,
    output: &Path,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<()> {
    let mut file = File::open(input).await?;

    let mut magic_buf = [0u8; 4];
    file.seek(SeekFrom::Start(NCCH_MAGIC_OFFSET as u64)).await?;
    file.read_exact(&mut magic_buf).await?;
    drop(file);

    if magic_buf == underlying_magic::NCSD {
        info!("Detected NCSD format (.3ds/.cci)");
        encrypt_ncsd(input, output, seeds, progress, &cancel).await
    } else if magic_buf == underlying_magic::NCCH {
        info!("Detected standalone NCCH format (.cxi)");
        encrypt_ncch(input, output, seeds, progress, &cancel).await
    } else {
        let mut file = File::open(input).await?;
        let mut header_check = [0u8; 4];
        file.read_exact(&mut header_check).await?;
        drop(file);

        if u32::from_le_bytes(header_check) == CIA_HEADER_SIZE {
            info!("Detected CIA format");
            encrypt_cia(input, output, seeds, progress, &cancel).await
        } else {
            Err(anyhow!(
                "unrecognized format: no NCSD/NCCH magic at 0x100 and not a CIA file"
            ))
        }
    }
}

async fn encrypt_ncsd(
    input: &Path,
    output: &Path,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let input_size = fs::metadata(input).await?.len();
    progress.start(input_size, "Encrypting NCSD");

    let (input_path, output_path, token) =
        (input.to_path_buf(), output.to_path_buf(), cancel.clone());
    let (_staging, tmp, out) = tokio::task::spawn_blocking(move || {
        copy_to_private_scratch(&input_path, &output_path, &token)
    })
    .await??;
    let mut out = File::from_std(out);
    encrypt_ncsd_partitions(input, &mut out, seeds, progress, cancel).await?;
    drop(out);
    crate::util::publish_temp(tmp, output, true)?;
    progress.finish();
    info!("Encrypted NCSD file");
    Ok(())
}

async fn encrypt_ncch(
    input: &Path,
    output: &Path,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let input_size = fs::metadata(input).await?.len();
    progress.start(input_size, "Encrypting NCCH");

    let (input_path, output_path, token) =
        (input.to_path_buf(), output.to_path_buf(), cancel.clone());
    let (_staging, tmp, out) = tokio::task::spawn_blocking(move || {
        copy_to_private_scratch(&input_path, &output_path, &token)
    })
    .await??;
    let mut out = File::from_std(out);
    encrypt_ncch_at(&mut out, 0, [0u8; 8], seeds, progress, cancel).await?;
    drop(out);
    crate::util::publish_temp(tmp, output, true)?;
    progress.finish();
    info!("Encrypted NCCH file");
    Ok(())
}

/// Encrypts every supported ROM file (`.cia`, `.3ds`, `.cci`, `.cxi`) found
/// under `input_dir`, observing `cancel` between files.
pub async fn encrypt_rom_batch(
    input_dir: &Path,
    output_dir: Option<&Path>,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    total_progress: &dyn ProgressReporter,
    max_depth: Option<usize>,
    cancel: CancelToken,
) -> Result<()> {
    run_batch(
        input_dir,
        ENCRYPT_EXTS,
        false,
        ("Encrypting", "encrypt"),
        max_depth,
        total_progress,
        &cancel,
        async |path| {
            let output =
                mirrored_output(&derive_encrypted_path(path), input_dir, output_dir).await?;
            debug!("Encrypting {} -> {}", path.display(), output.display());
            encrypt_rom(path, &output, seeds, progress, cancel.clone()).await
        },
    )
    .await
}

async fn encrypt_ncsd_partitions(
    input: &Path,
    output: &mut File,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let mut rom_file = File::open(input).await?;

    let mut magic_buf = [0u8; 4];
    rom_file
        .seek(SeekFrom::Start(NCCH_MAGIC_OFFSET as u64))
        .await?;
    rom_file.read_exact(&mut magic_buf).await?;
    if magic_buf != underlying_magic::NCSD {
        anyhow::bail!("not a valid NCSD file: wrong magic");
    }

    let title_id = read_ncsd_title_id(&mut rom_file).await?;

    rom_file
        .seek(SeekFrom::Start(NCSD_PARTITION_TABLE_OFFSET as u64))
        .await?;
    let mut table_buf = [0u8; NCSD_PARTITION_COUNT * NCSD_PARTITION_ENTRY_SIZE];
    rom_file.read_exact(&mut table_buf).await?;

    for (i, partition_name) in CTR_NCSD_PARTITIONS.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }

        let entry_offset = i * NCSD_PARTITION_ENTRY_SIZE;
        let offset_mu = u32::from_le_bytes(table_buf[entry_offset..entry_offset + 4].try_into()?);
        let size_mu = u32::from_le_bytes(table_buf[entry_offset + 4..entry_offset + 8].try_into()?);

        if offset_mu == 0 && size_mu == 0 {
            continue;
        }

        let partition_offset = offset_mu as u64 * CTR_MEDIA_UNIT_SIZE as u64;
        debug!(
            "  Partition {i} ({partition_name}) at offset 0x{partition_offset:X}, size {size_mu} MU",
        );

        encrypt_ncch_at(output, partition_offset, title_id, seeds, progress, cancel).await?;
    }

    Ok(())
}

async fn encrypt_cia(
    input: &Path,
    output: &Path,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let input_size = fs::metadata(input).await?.len();
    progress.start(input_size, "Encrypting CIA");

    let (file, tmp) = scratch_output_file(output)?.into_parts();
    let (content_file, _content_tmp) = scratch_output_file(output)?.into_parts();
    let mut content_file = File::from_std(content_file);
    async {
        let mut std_in = std::fs::File::open(input)?;
        let mut header_buf = [0u8; CIA_HEADER_SIZE as usize];
        std_in.read_exact(&mut header_buf)?;
        let header =
            crate::nintendo::ctr::models::cia::CiaHeader::read_le(&mut Cursor::new(header_buf))?;
        std_in.seek(SeekFrom::Start(0))?;
        let cia = CiaFileWithoutContent::read_le(&mut std_in)?;
        let layout = CiaLayout::new(&header);
        let title_key = derive_title_key_from_ticket(&mut std_in, layout.ticket_offset)?;
        let ticket_title_id = cia.ticket.ticket_data.title_id.to_be_bytes();
        // TWL/DSiWare content is a modcrypt SRL, not an NCCH. Re-encrypting only
        // re-applies the outer titlekey CBC layer; the NCCH walk is bypassed and
        // the TMD content hash stays over the plaintext SRL.
        let is_twl = is_twl_title_id(cia.ticket.ticket_data.title_id);

        let mut encrypted_cia = CiaFile {
            header: cia.header,
            cert_chain: cia.cert_chain,
            ticket: cia.ticket,
            tmd: cia.tmd,
            content_data: vec![],
            meta_data: None,
        };
        for record in &mut encrypted_cia.tmd.content_chunk_records {
            record.content_type.set_encrypted(true);
        }

        let mut preamble = Cursor::new(Vec::new());
        encrypted_cia.write_le(&mut preamble)?;
        let preamble_len = preamble.get_ref().len() as u64;

        let mut out = BufWriter::new(File::from_std(file));
        out.write_all(preamble.get_ref()).await?;
        out.flush().await?;

        // Contents whose TMD record carries the optional flag may be missing
        // from a partial (CDN-sourced) CIA; the header's content_index
        // bitfield marks which ones are actually present. Older CIAs from
        // this tool never set any bits, so an all-zero bitfield falls back
        // to "every record is present".
        let any_bit_set = encrypted_cia.header.content_index.iter().any(|&b| b != 0);

        let mut content_hashes = Vec::with_capacity(encrypted_cia.tmd.content_chunk_records.len());
        let mut next_content_offs = 0u64;
        for record in &encrypted_cia.tmd.content_chunk_records {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }

            if any_bit_set
                && !encrypted_cia
                    .header
                    .has_content_index(record.content_index as usize)
            {
                continue;
            }

            let content_offset = layout.content_offset + next_content_offs;
            copy_range_to_file(
                input,
                &mut content_file,
                content_offset,
                record.content_size,
                cancel,
            )
            .await?;

            if !is_twl {
                encrypt_ncch_at(
                    &mut content_file,
                    0,
                    ticket_title_id,
                    seeds,
                    progress,
                    cancel,
                )
                .await?;
            }

            let hash = write_cbc_encrypted_content(
                &mut content_file,
                out.get_mut(),
                &title_key,
                record.content_index,
                is_twl,
                progress,
                cancel,
            )
            .await?;
            content_hashes.push(hash);

            next_content_offs += align_64(record.content_size);
        }

        progress.finish();
        update_tmd_hashes(
            &mut encrypted_cia.tmd,
            &encrypted_cia.header,
            &content_hashes,
        )?;

        let mut finalized = Cursor::new(Vec::new());
        encrypted_cia.write_le(&mut finalized)?;
        if finalized.get_ref().len() as u64 != preamble_len {
            anyhow::bail!("CIA preamble length changed after hash fixup");
        }

        let end_pos = out.get_mut().stream_position().await?;
        out.get_mut().seek(SeekFrom::Start(0)).await?;
        out.get_mut().write_all(finalized.get_ref()).await?;
        out.get_mut().seek(SeekFrom::Start(end_pos)).await?;

        if header.meta_size > 0 {
            let aligned = align_64(end_pos);
            if aligned > end_pos {
                out.write_all(&vec![0u8; (aligned - end_pos) as usize])
                    .await?;
            }
            copy_tail_meta(input, out.get_mut(), header.meta_size as u64, cancel).await?;
        }

        out.flush().await?;
        Ok::<(), anyhow::Error>(())
    }
    .await?;

    crate::util::publish_temp(tmp, output, true)?;
    info!("Encrypted CIA file");
    Ok(())
}

async fn encrypt_ncch_at(
    file: &mut File,
    ncch_offset: u64,
    mut title_id: [u8; 8],
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    file.seek(SeekFrom::Start(ncch_offset)).await?;
    let mut header_bytes = [0u8; 0x200];
    file.read_exact(&mut header_bytes).await?;
    let header = NcchHeader::read(&mut Cursor::new(&header_bytes))?;
    if &header.magic != b"NCCH" {
        anyhow::bail!("not a valid NCCH partition at 0x{ncch_offset:X}");
    }

    if header.is_encrypted() {
        anyhow::bail!("input NCCH at 0x{ncch_offset:X} already appears encrypted");
    }

    if title_id.iter().all(|&x| x == 0) {
        title_id = header.programid;
        title_id.reverse();
    }

    let crypto = NcchCrypto::from_header(&header, title_id, seeds).await?;

    header_bytes[NCCH_FLAGS_OFFSET + 7] &= !NCCH_FLAGS7_NOCRYPTO;
    file.seek(SeekFrom::Start(ncch_offset)).await?;
    file.write_all(&header_bytes).await?;

    if header.exhdrsize != 0 {
        let counter = get_ncch_aes_counter(&header, NcchSection::ExHeader);
        let key = crypto.base_or_fixed_key()?;
        encrypt_stream_section(
            file,
            ncch_offset + EXEFS_HEADER_SIZE as u64,
            header.exhdrsize as u64 * 2,
            StreamCrypto { key, counter },
            progress,
            cancel,
        )
        .await?;
    }

    if header.exefssize != 0 {
        let counter = get_ncch_aes_counter(&header, NcchSection::ExeFS);
        encrypt_exefs_section(
            file,
            ncch_offset + (header.exefsoffset as u64 * CTR_MEDIA_UNIT_SIZE as u64),
            header.exefssize as u64 * CTR_MEDIA_UNIT_SIZE as u64,
            &crypto,
            counter,
            progress,
        )
        .await?;
    }

    if header.romfssize != 0 {
        let counter = get_ncch_aes_counter(&header, NcchSection::RomFS);
        let key = crypto.romfs_key()?;
        encrypt_stream_section(
            file,
            ncch_offset + (header.romfsoffset as u64 * CTR_MEDIA_UNIT_SIZE as u64),
            header.romfssize as u64 * CTR_MEDIA_UNIT_SIZE as u64,
            StreamCrypto { key, counter },
            progress,
            cancel,
        )
        .await?;
    }

    file.flush().await?;
    Ok(())
}

struct NcchCrypto {
    uses_extra_crypto: u8,
    use_seed_crypto: bool,
    fixed_crypto: u8,
    ncch_key_y: u128,
    key_y: u128,
}

impl NcchCrypto {
    async fn from_header(
        header: &NcchHeader,
        title_id: [u8; 8],
        seeds: &SeedSource,
    ) -> Result<Self> {
        let ncch_key_y = BigEndian::read_u128(header.signature[0..16].try_into()?);
        let uses_extra_crypto = header.flags[NCCH_FLAGS_EXTRA_CRYPTO_INDEX];

        let mut fixed_crypto = 0;
        if (header.flags[7] & NCCH_FLAGS7_FIXED_KEY) != 0 {
            let mut tid = header.titleid;
            tid.reverse();
            fixed_crypto = if (tid[3] & 16) != 0 { 2 } else { 1 };
        }

        let use_seed_crypto = (header.flags[7] & NCCH_FLAGS7_SEED_CRYPTO) != 0;
        let mut key_y = ncch_key_y;
        if use_seed_crypto {
            key_y = get_new_key(ncch_key_y, header, title_id, seeds).await?;
        }

        Ok(Self {
            uses_extra_crypto,
            use_seed_crypto,
            fixed_crypto,
            ncch_key_y,
            key_y,
        })
    }

    fn base_or_fixed_key(&self) -> EmbeddedKey<[u8; 16]> {
        match fixed_key(self.fixed_crypto)? {
            Some(key) => Ok(key),
            None => derive_ctr_key(key_x(0)?, self.ncch_key_y),
        }
    }

    fn extra_key(&self) -> EmbeddedKey<[u8; 16]> {
        derive_ctr_key(
            key_x(extra_crypto_index(self.uses_extra_crypto))?,
            self.key_y,
        )
    }

    fn romfs_key(&self) -> EmbeddedKey<[u8; 16]> {
        match fixed_key(self.fixed_crypto)? {
            Some(key) => Ok(key),
            None => self.extra_key(),
        }
    }
}

/// AES-CTR keying for one streamed section.
struct StreamCrypto {
    key: [u8; 16],
    counter: [u8; 16],
}

async fn encrypt_stream_section(
    file: &mut File,
    offset: u64,
    size: u64,
    crypto: StreamCrypto,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let StreamCrypto { key, counter } = crypto;

    let mut remaining = size;
    let mut done = 0u64;
    let mut buf = vec![0u8; CRYPTO_BUF];
    while remaining > 0 {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }

        let take = remaining.min(CRYPTO_BUF as u64) as usize;
        file.seek(SeekFrom::Start(offset + done)).await?;
        file.read_exact(&mut buf[..take]).await?;
        let chunk = &mut buf[..take];
        Aes128Ctr::new_from_slices(&key, &advance_counter(&counter, done))?.apply_keystream(chunk);
        file.seek(SeekFrom::Start(offset + done)).await?;
        file.write_all(chunk).await?;
        progress.inc(take as u64);
        remaining -= take as u64;
        done += take as u64;
    }

    Ok(())
}

async fn encrypt_exefs_section(
    file: &mut File,
    offset: u64,
    size: u64,
    crypto: &NcchCrypto,
    counter: [u8; 16],
    progress: &dyn ProgressReporter,
) -> Result<()> {
    let mut plain = vec![0u8; size as usize];
    file.seek(SeekFrom::Start(offset)).await?;
    file.read_exact(&mut plain).await.context("reading ExeFS")?;

    let mut encrypted = plain.clone();
    Aes128Ctr::new_from_slices(&crypto.base_or_fixed_key()?, &counter)?
        .apply_keystream(&mut encrypted);

    if crypto.uses_extra_crypto != 0 || crypto.use_seed_crypto {
        let mut extra_encrypted = plain.clone();
        Aes128Ctr::new_from_slices(&crypto.extra_key()?, &counter)?
            .apply_keystream(&mut extra_encrypted);

        for entry_idx in 0usize..EXEFS_MAX_FILE_ENTRIES {
            let entry_start = entry_idx * EXEFS_ENTRY_SIZE;
            let entry_end = entry_start + EXEFS_ENTRY_SIZE;
            if entry_end > plain.len() {
                break;
            }
            let exe_info = ExeFSHeader::read(&mut Cursor::new(&plain[entry_start..entry_end]))?;
            let file_offset =
                LittleEndian::read_u32(&exe_info.file_offset) as usize + EXEFS_HEADER_SIZE;
            let file_size = LittleEndian::read_u32(&exe_info.file_size) as usize;
            if file_size == 0 || file_offset + file_size > plain.len() {
                continue;
            }

            let use_extra = match exe_info.file_name.iter().rposition(|&x| x != 0) {
                Some(name_end) if exe_info.file_name[..=name_end].is_ascii() => {
                    exe_info.file_name[..=name_end] != EXEFS_SECTION_ICON
                        && exe_info.file_name[..=name_end] != EXEFS_SECTION_BANNER
                }
                _ => true,
            };

            if use_extra {
                encrypted[file_offset..file_offset + file_size]
                    .copy_from_slice(&extra_encrypted[file_offset..file_offset + file_size]);
            }
        }
    }

    file.seek(SeekFrom::Start(offset)).await?;
    file.write_all(&encrypted).await.context("writing ExeFS")?;
    progress.inc(size);
    Ok(())
}

fn advance_counter(base: &[u8; 16], byte_offset: u64) -> [u8; 16] {
    let blocks = (byte_offset / 16) as u128;
    u128::from_be_bytes(*base)
        .wrapping_add(blocks)
        .to_be_bytes()
}

async fn copy_range_to_file(
    input: &Path,
    dst: &mut File,
    offset: u64,
    size: u64,
    cancel: &CancelToken,
) -> Result<()> {
    let mut src = File::open(input).await?;
    dst.set_len(0).await?;
    dst.seek(SeekFrom::Start(0)).await?;
    src.seek(SeekFrom::Start(offset)).await?;
    copy_exact(&mut src, dst, size, cancel).await?;
    dst.flush().await?;
    Ok(())
}

async fn copy_tail_meta(
    input: &Path,
    output: &mut File,
    meta_size: u64,
    cancel: &CancelToken,
) -> Result<()> {
    let input_len = fs::metadata(input).await?.len();
    if input_len < meta_size {
        anyhow::bail!("CIA header declares meta_size larger than input file");
    }
    let mut src = File::open(input).await?;
    src.seek(SeekFrom::Start(input_len - meta_size)).await?;
    copy_exact(&mut src, output, meta_size, cancel).await
}

async fn copy_exact(src: &mut File, dst: &mut File, size: u64, cancel: &CancelToken) -> Result<()> {
    let mut remaining = size;
    let mut buf = vec![0u8; COPY_BUF];
    while remaining > 0 {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let take = remaining.min(COPY_BUF as u64) as usize;
        src.read_exact(&mut buf[..take]).await?;
        dst.write_all(&buf[..take]).await?;
        remaining -= take as u64;
    }
    Ok(())
}

async fn write_cbc_encrypted_content(
    src: &mut File,
    output: &mut File,
    title_key: &[u8; 16],
    content_index: u16,
    hash_plaintext: bool,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<[u8; 32]> {
    src.seek(SeekFrom::Start(0)).await?;
    let size = src.metadata().await?.len();
    if size % 16 != 0 {
        anyhow::bail!("CIA content size is not AES-CBC block aligned: {size}");
    }

    let mut cipher = cbc::Encryptor::<Aes128>::new_from_slices(title_key, &gen_iv(content_index))?;
    let mut hasher = Sha256::new();
    let mut remaining = size;
    let mut buf = vec![0u8; COPY_BUF];
    while remaining > 0 {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }

        let take = remaining.min(COPY_BUF as u64) as usize;
        src.read_exact(&mut buf[..take]).await?;
        // TWL TMD hashes cover the plaintext SRL, so hash before encrypting;
        // NCCH TMD hashes cover the ciphertext, so hash after.
        if hash_plaintext {
            hasher.update(&buf[..take]);
        }
        for block in buf[..take].as_chunks_mut::<16>().0 {
            cipher.encrypt_block(block.into());
        }
        if !hash_plaintext {
            hasher.update(&buf[..take]);
        }
        output.write_all(&buf[..take]).await?;
        progress.inc(take as u64);
        remaining -= take as u64;
    }

    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

fn update_tmd_hashes(
    tmd: &mut TitleMetadata,
    header: &CiaHeader,
    content_hashes: &[[u8; 32]],
) -> Result<()> {
    let any_bit_set = header.content_index.iter().any(|&b| b != 0);
    let is_present = |content_index: u16| -> bool {
        !any_bit_set || header.has_content_index(content_index as usize)
    };

    let present_count = tmd
        .content_chunk_records
        .iter()
        .filter(|r| is_present(r.content_index))
        .count();
    if content_hashes.len() != present_count {
        anyhow::bail!(
            "encrypted {} contents but TMD declares {} present records",
            content_hashes.len(),
            present_count
        );
    }

    for (record, hash) in tmd
        .content_chunk_records
        .iter_mut()
        .filter(|r| is_present(r.content_index))
        .zip(content_hashes)
    {
        record.hash = hash.to_vec();
    }

    for content_info_record in &mut tmd.content_info_records {
        let start = content_info_record.content_index_offset as usize;
        let count = content_info_record.content_command_count as usize;
        let end = start + count;
        let mut hasher = Sha256::new();
        let chunks = tmd
            .content_chunk_records
            .get(start..end)
            .ok_or_else(|| anyhow!("TMD content info range out of bounds"))?;
        for chunk in chunks {
            let mut buf = Cursor::new(Vec::new());
            chunk.write_be(&mut buf)?;
            hasher.update(buf.get_ref());
        }
        content_info_record.hash = hasher.finalize().to_vec();
    }

    let mut hasher = Sha256::new();
    for content_info_record in &tmd.content_info_records {
        hash_content_info_record(&mut hasher, content_info_record)?;
    }
    tmd.header.content_info_records_hash = hasher.finalize().to_vec();
    Ok(())
}

fn hash_content_info_record(hasher: &mut Sha256, record: &ContentInfoRecord) -> Result<()> {
    let mut cursor = Cursor::new(Vec::new());
    record.content_index_offset.write_be(&mut cursor)?;
    record.content_command_count.write_be(&mut cursor)?;
    cursor.get_mut().extend_from_slice(&record.hash);
    hasher.update(cursor.get_ref());
    Ok(())
}

struct CiaLayout {
    ticket_offset: u64,
    content_offset: u64,
}

impl CiaLayout {
    fn new(header: &crate::nintendo::ctr::models::cia::CiaHeader) -> Self {
        let cert_offset = align_64(header.header_size as u64);
        let ticket_offset = align_64(cert_offset + header.cert_chain_size as u64);
        let tmd_offset = align_64(ticket_offset + header.ticket_size as u64);
        let content_offset = align_64(tmd_offset + header.tmd_size as u64);
        Self {
            ticket_offset,
            content_offset,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::ctr::constants::CIA_CONTENT_INDEX_SIZE;
    #[cfg(feature = "embedded-keys")]
    use crate::nintendo::ctr::decrypt::cia::parse_and_decrypt_ncch;
    use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_tmd};
    #[cfg(feature = "embedded-keys")]
    use crate::nintendo::ctr::test_fixtures::{make_cert, make_ncch_header_bytes, make_ticket};
    #[cfg(feature = "embedded-keys")]
    use crate::util::NoProgress;
    #[cfg(feature = "embedded-keys")]
    use binrw::{BinWrite, Endian};

    #[test]
    fn update_tmd_hashes_rejects_out_of_bounds_tmd_info_range() {
        let mut tmd = make_tmd(
            SYNTH_CIA_TITLE_ID,
            vec![(0, 0, vec![0u8; 16], [0u8; 32])],
            false,
        );
        tmd.content_info_records[1].content_index_offset = 2;
        tmd.content_info_records[1].content_command_count = 0;
        let header = CiaHeader {
            header_size: CIA_HEADER_SIZE,
            cia_type: 0,
            version: 0,
            cert_chain_size: 0,
            ticket_size: 0,
            tmd_size: 0,
            meta_size: 0,
            content_size: 16,
            content_index: vec![0; CIA_CONTENT_INDEX_SIZE],
        };

        let error = update_tmd_hashes(&mut tmd, &header, &[[0u8; 32]]).unwrap_err();
        assert_eq!(error.to_string(), "TMD content info range out of bounds");
    }

    #[cfg(feature = "embedded-keys")]
    fn make_plain_ncch_with_romfs() -> Vec<u8> {
        let romfs_offset_mu = 2u32;
        let romfs_size_mu = 1u32;
        let mut data =
            vec![0u8; ((romfs_offset_mu + romfs_size_mu) * CTR_MEDIA_UNIT_SIZE) as usize];
        let header = make_ncch_header_bytes(SYNTH_CIA_TITLE_ID);
        data[..header.len()].copy_from_slice(&header);
        data[0x118..0x120].copy_from_slice(&SYNTH_CIA_TITLE_ID.to_le_bytes());
        data[0x1B0..0x1B4].copy_from_slice(&romfs_offset_mu.to_le_bytes());
        data[0x1B4..0x1B8].copy_from_slice(&romfs_size_mu.to_le_bytes());
        for (i, b) in data[(romfs_offset_mu as usize * CTR_MEDIA_UNIT_SIZE as usize)..]
            .iter_mut()
            .enumerate()
        {
            *b = (i as u8).wrapping_mul(17);
        }
        data
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn ncch_encrypt_decrypt_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let plain_path = dir.path().join("plain.cxi");
        let encrypted_path = dir.path().join("encrypted.cxi");
        let decrypted_path = dir.path().join("decrypted.cxi");
        let plain = make_plain_ncch_with_romfs();
        std::fs::write(&plain_path, &plain).unwrap();

        encrypt_rom(
            &plain_path,
            &encrypted_path,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        let mut out = File::create(&decrypted_path).await.unwrap();
        parse_and_decrypt_ncch(
            &encrypted_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        out.flush().await.unwrap();

        assert_eq!(std::fs::read(&decrypted_path).unwrap(), plain);
    }

    /// Decrypt must keep the flags7 bits it does not own, and flags[3] for 7.x
    /// crypto, or re-encrypt cannot restore the original NCCH bytes.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn ncch_round_trip_preserves_flags7_bits() {
        const MANUAL_DISCLOSURE: u8 = 0x40;
        const NO_MOUNT_ROMFS: u8 = 0x02;

        for (flags3, bits) in [
            (0, MANUAL_DISCLOSURE),
            (0, MANUAL_DISCLOSURE | NO_MOUNT_ROMFS),
            (1, MANUAL_DISCLOSURE),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut plain = make_plain_ncch_with_romfs();
            plain[NCCH_FLAGS_OFFSET + 7] |= bits;
            plain[NCCH_FLAGS_OFFSET + NCCH_FLAGS_EXTRA_CRYPTO_INDEX] = flags3;
            let plain_path = dir.path().join("plain.cxi");
            let encrypted_path = dir.path().join("encrypted.cxi");
            let decrypted_path = dir.path().join("decrypted.cxi");
            let reencrypted_path = dir.path().join("reencrypted.cxi");
            std::fs::write(&plain_path, &plain).unwrap();

            encrypt_rom(
                &plain_path,
                &encrypted_path,
                &SeedSource::default(),
                &NoProgress,
                CancelToken::new(),
            )
            .await
            .unwrap();
            crate::nintendo::ctr::decrypt_rom(
                &encrypted_path,
                &decrypted_path,
                &SeedSource::default(),
                &NoProgress,
                CancelToken::new(),
            )
            .await
            .unwrap();
            encrypt_rom(
                &decrypted_path,
                &reencrypted_path,
                &SeedSource::default(),
                &NoProgress,
                CancelToken::new(),
            )
            .await
            .unwrap();

            let encrypted = std::fs::read(&encrypted_path).unwrap();
            assert_eq!(
                std::fs::read(&decrypted_path).unwrap(),
                plain,
                "decrypt must restore the plaintext, flags3 {flags3}, flags7 {bits:#04x}"
            );
            assert_eq!(
                std::fs::read(&reencrypted_path).unwrap(),
                encrypted,
                "re-encrypt must restore the ciphertext, flags3 {flags3}, flags7 {bits:#04x}"
            );
            assert_eq!(
                encrypted[NCCH_FLAGS_OFFSET + 7],
                plain[NCCH_FLAGS_OFFSET + 7] & !NCCH_FLAGS7_NOCRYPTO,
                "encrypt must only clear NoCrypto, flags3 {flags3}, flags7 {bits:#04x}"
            );
        }
    }

    /// Decrypt clears the fixed-key bit and keeps the other flags, so a decrypted
    /// image never asks readers for a fixed key. The seed bit is covered by
    /// `decrypted_flags7_clears_only_fixed_key_and_seed`.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_clears_fixed_key_keeps_other_flags() {
        const MANUAL_DISCLOSURE: u8 = 0x40;

        let dir = tempfile::tempdir().unwrap();
        let mut plain = make_plain_ncch_with_romfs();
        plain[NCCH_FLAGS_OFFSET + 7] =
            NCCH_FLAGS7_NOCRYPTO | NCCH_FLAGS7_FIXED_KEY | MANUAL_DISCLOSURE;
        let plain_path = dir.path().join("plain.cxi");
        let encrypted_path = dir.path().join("encrypted.cxi");
        let decrypted_path = dir.path().join("decrypted.cxi");
        std::fs::write(&plain_path, &plain).unwrap();
        let mut expected = plain.clone();
        expected[NCCH_FLAGS_OFFSET + 7] = NCCH_FLAGS7_NOCRYPTO | MANUAL_DISCLOSURE;

        encrypt_rom(
            &plain_path,
            &encrypted_path,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        crate::nintendo::ctr::decrypt_rom(
            &encrypted_path,
            &decrypted_path,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let decrypted = std::fs::read(&decrypted_path).unwrap();
        assert_eq!(
            decrypted[NCCH_FLAGS_OFFSET + 7],
            NCCH_FLAGS7_NOCRYPTO | MANUAL_DISCLOSURE,
            "decrypt must clear the fixed-key bit and keep ManualDisclosure"
        );
        assert_bytes_eq(&decrypted, &expected);
    }

    /// NCSD partitions go through the same NCCH header rewrite, so ManualDisclosure
    /// and NoMountRomFS must survive a .3ds round trip with real RomFS sections.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn ncsd_round_trip_preserves_manual_disclosure() {
        use crate::nintendo::ctr::test_fixtures::make_fake_ncsd;

        const MANUAL_DISCLOSURE: u8 = 0x40;
        const NO_MOUNT_ROMFS: u8 = 0x02;

        // Partition 0 sits at media unit 4 and its RomFS at media unit 2 of the NCCH.
        let partition0 = 4 * CTR_MEDIA_UNIT_SIZE as usize;
        let romfs = partition0 + 2 * CTR_MEDIA_UNIT_SIZE as usize
            ..partition0 + 3 * CTR_MEDIA_UNIT_SIZE as usize;

        for bits in [MANUAL_DISCLOSURE, MANUAL_DISCLOSURE | NO_MOUNT_ROMFS] {
            let dir = tempfile::tempdir().unwrap();
            let ncch = make_plain_ncch_with_romfs();
            let mut plain = make_fake_ncsd(SYNTH_CIA_TITLE_ID)[..partition0].to_vec();
            let image_mu = (partition0 + ncch.len()) as u32 / CTR_MEDIA_UNIT_SIZE;
            let partition_mu = ncch.len() as u32 / CTR_MEDIA_UNIT_SIZE;
            plain[0x104..0x108].copy_from_slice(&image_mu.to_le_bytes());
            plain[0x108..0x110].copy_from_slice(&SYNTH_CIA_TITLE_ID.to_le_bytes());
            plain[0x124..0x128].copy_from_slice(&partition_mu.to_le_bytes());
            plain.extend_from_slice(&ncch);
            plain[partition0 + NCCH_FLAGS_OFFSET + 7] |= bits;

            let plain_path = dir.path().join("plain.3ds");
            let encrypted_path = dir.path().join("encrypted.3ds");
            let decrypted_path = dir.path().join("decrypted.3ds");
            let reencrypted_path = dir.path().join("reencrypted.3ds");
            std::fs::write(&plain_path, &plain).unwrap();

            encrypt_rom(
                &plain_path,
                &encrypted_path,
                &SeedSource::default(),
                &NoProgress,
                CancelToken::new(),
            )
            .await
            .unwrap();
            crate::nintendo::ctr::decrypt_rom(
                &encrypted_path,
                &decrypted_path,
                &SeedSource::default(),
                &NoProgress,
                CancelToken::new(),
            )
            .await
            .unwrap();
            encrypt_rom(
                &decrypted_path,
                &reencrypted_path,
                &SeedSource::default(),
                &NoProgress,
                CancelToken::new(),
            )
            .await
            .unwrap();

            let encrypted = std::fs::read(&encrypted_path).unwrap();
            assert_bytes_eq(&std::fs::read(&decrypted_path).unwrap(), &plain);
            assert_bytes_eq(&std::fs::read(&reencrypted_path).unwrap(), &encrypted);
            assert_ne!(
                &encrypted[romfs.clone()],
                &plain[romfs.clone()],
                "RomFS must be ciphertext after encrypt, bits {bits:#04x}"
            );
        }
    }

    /// The staged copy is normalized, so a read-only input encrypts instead
    /// of failing its rewrite open, and an executable, world-writable input
    /// (common on FAT and SMB mounts) does not pass those bits on.
    #[cfg(feature = "embedded-keys")]
    #[cfg(unix)]
    #[tokio::test]
    async fn encrypt_ncch_normalizes_the_input_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let plain = make_plain_ncch_with_romfs();
        for input_mode in [0o444, 0o777] {
            let plain_path = dir.path().join(format!("plain-{input_mode:o}.cxi"));
            let encrypted_path = dir.path().join(format!("encrypted-{input_mode:o}.cxi"));
            std::fs::write(&plain_path, &plain).unwrap();
            std::fs::set_permissions(&plain_path, std::fs::Permissions::from_mode(input_mode))
                .unwrap();

            encrypt_rom(
                &plain_path,
                &encrypted_path,
                &SeedSource::default(),
                &NoProgress,
                CancelToken::new(),
            )
            .await
            .unwrap();

            let meta = std::fs::metadata(&encrypted_path).unwrap();
            assert_eq!(meta.len(), plain.len() as u64);
            assert_eq!(
                meta.permissions().mode() & 0o7777,
                0o644,
                "input {input_mode:o}"
            );
        }
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cia_encrypt_decrypt_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let plain_content = make_plain_ncch_with_romfs();
        let content_hash = {
            let mut h = Sha256::new();
            h.update(&plain_content);
            let d = h.finalize();
            let mut out = [0u8; 32];
            out.copy_from_slice(&d);
            out
        };

        let cert_chain = vec![
            make_cert(b"CA00000003", 0xAA),
            make_cert(b"CP0000000b", 0xBB),
            make_cert(b"XS0000000c", 0xCC),
        ];
        let ticket = make_ticket(SYNTH_CIA_TITLE_ID);
        let mut tmd = make_tmd(
            SYNTH_CIA_TITLE_ID,
            vec![(0, 0, plain_content.clone(), content_hash)],
            false,
        );

        let ticket_size = {
            let mut buf = Vec::new();
            ticket
                .write_options(&mut Cursor::new(&mut buf), Endian::Big, ())
                .unwrap();
            buf.len() as u32
        };
        let tmd_size = {
            let mut buf = Vec::new();
            tmd.write_options(&mut Cursor::new(&mut buf), Endian::Big, ())
                .unwrap();
            buf.len() as u32
        };

        let header = crate::nintendo::ctr::models::cia::CiaHeader {
            header_size: CIA_HEADER_SIZE,
            cia_type: 0,
            version: 0,
            cert_chain_size: 0x0A00,
            ticket_size,
            tmd_size,
            meta_size: 0,
            content_size: plain_content.len() as u64,
            content_index: vec![0x00; CIA_CONTENT_INDEX_SIZE],
        };
        update_tmd_hashes(&mut tmd, &header, &[content_hash]).unwrap();

        let mut plain_cia = CiaFile {
            header,
            cert_chain,
            ticket,
            tmd,
            content_data: plain_content,
            meta_data: None,
        };
        plain_cia.apply_content_indexes();

        let plain_path = dir.path().join("plain.cia");
        let encrypted_path = dir.path().join("encrypted.cia");
        let decrypted_path = dir.path().join("decrypted.cia");
        let mut buf = Vec::new();
        plain_cia
            .write_options(&mut Cursor::new(&mut buf), Endian::Little, ())
            .unwrap();
        std::fs::write(&plain_path, &buf).unwrap();

        encrypt_rom(
            &plain_path,
            &encrypted_path,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        crate::nintendo::ctr::decrypt_cia(
            &encrypted_path,
            &decrypted_path,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let decrypted_bytes = std::fs::read(&decrypted_path).unwrap();
        let decrypted_cia =
            CiaFile::read_options(&mut Cursor::new(&decrypted_bytes), Endian::Little, ()).unwrap();
        assert_bytes_eq(&decrypted_cia.content_data, &plain_cia.content_data);
        assert_bytes_eq(&decrypted_bytes, &buf);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cia_twl_encrypt_round_trip() {
        use crate::nintendo::ctr::constants::CTR_COMMON_KEYS_HEX;
        use crate::nintendo::ctr::decrypt::util::cbc_decrypt;

        const TWL_TITLE_ID: u64 = 0x0004_8004_0000_0000;

        let dir = tempfile::tempdir().unwrap();

        // Plaintext TWL SRL content: block-aligned bytes that are not an NCCH.
        let plain_content: Vec<u8> = (0..0x400u32)
            .map(|i| (i as u8).wrapping_mul(53).wrapping_add(11))
            .collect();
        let content_hash = {
            let mut h = Sha256::new();
            h.update(&plain_content);
            let mut out = [0u8; 32];
            out.copy_from_slice(&h.finalize());
            out
        };

        // Derive the title key exactly as decrypt does, then CBC-encrypt the
        // plaintext SRL to produce the ciphertext the encrypted CIA ships.
        let mut tid_iv = [0u8; 16];
        tid_iv[..8].copy_from_slice(&TWL_TITLE_ID.to_be_bytes());
        let mut title_key = [0xFFu8; 16]; // make_ticket's title_key field
        cbc_decrypt(&CTR_COMMON_KEYS_HEX.unwrap()[1], &tid_iv, &mut title_key).unwrap();

        let mut enc_content = plain_content.clone();
        {
            let mut cipher =
                cbc::Encryptor::<Aes128>::new_from_slices(&title_key, &gen_iv(0)).unwrap();
            for block in enc_content.as_chunks_mut::<16>().0 {
                cipher.encrypt_block(block.into());
            }
        }

        let cert_chain = vec![
            make_cert(b"CA00000003", 0xAA),
            make_cert(b"CP0000000b", 0xBB),
            make_cert(b"XS0000000c", 0xCC),
        ];
        let ticket = make_ticket(TWL_TITLE_ID);
        // TWL TMD hash is over plaintext, so store the plaintext hash.
        let tmd = make_tmd(
            TWL_TITLE_ID,
            vec![(0, 0, plain_content.clone(), content_hash)],
            true,
        );

        let ticket_size = {
            let mut buf = Vec::new();
            ticket
                .write_options(&mut Cursor::new(&mut buf), Endian::Big, ())
                .unwrap();
            buf.len() as u32
        };
        let tmd_size = {
            let mut buf = Vec::new();
            tmd.write_options(&mut Cursor::new(&mut buf), Endian::Big, ())
                .unwrap();
            buf.len() as u32
        };

        let header = crate::nintendo::ctr::models::cia::CiaHeader {
            header_size: CIA_HEADER_SIZE,
            cia_type: 0,
            version: 0,
            cert_chain_size: 0x0A00,
            ticket_size,
            tmd_size,
            meta_size: 0,
            content_size: enc_content.len() as u64,
            content_index: vec![0x00; CIA_CONTENT_INDEX_SIZE],
        };

        let mut encrypted_cia = CiaFile {
            header,
            cert_chain,
            ticket,
            tmd,
            content_data: enc_content.clone(),
            meta_data: None,
        };
        encrypted_cia.apply_content_indexes();

        let original_path = dir.path().join("original.cia");
        let decrypted_path = dir.path().join("decrypted.cia");
        let reencrypted_path = dir.path().join("reencrypted.cia");
        let mut buf = Vec::new();
        encrypted_cia
            .write_options(&mut Cursor::new(&mut buf), Endian::Little, ())
            .unwrap();
        std::fs::write(&original_path, &buf).unwrap();

        crate::nintendo::ctr::decrypt_cia(
            &original_path,
            &decrypted_path,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        encrypt_rom(
            &decrypted_path,
            &reencrypted_path,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let re_bytes = std::fs::read(&reencrypted_path).unwrap();
        let re_cia =
            CiaFile::read_options(&mut Cursor::new(&re_bytes), Endian::Little, ()).unwrap();
        assert_bytes_eq(&re_cia.content_data, &enc_content);
        assert!(
            re_cia
                .tmd
                .content_chunk_records
                .iter()
                .all(|r| r.content_type.0 & 1 != 0),
            "encrypted bit must be set on every TWL content record"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cia_encrypt_decrypt_preserves_nonzero_index_romfs() {
        use crate::nintendo::ctr::decrypt::util::cbc_decrypt;
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;

        let romfs_offset = 2 * CTR_MEDIA_UNIT_SIZE as usize;
        let mut content0 = make_plain_ncch_with_romfs();
        content0[romfs_offset..romfs_offset + 4].copy_from_slice(b"IVFC");
        let mut content3 = make_plain_ncch_with_romfs();
        content3[romfs_offset..romfs_offset + 4].copy_from_slice(b"IVFC");
        let hash_content = |content: &[u8]| {
            let digest = Sha256::digest(content);
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&digest);
            hash
        };
        let mut content_data = content0.clone();
        content_data.extend_from_slice(&content3);
        let (_tmp, plain_path) = synth_cia_with_content(
            SYNTH_CIA_TITLE_ID,
            vec![
                (0, 0, content0.clone(), hash_content(&content0)),
                (1, 3, content3.clone(), hash_content(&content3)),
            ],
            content_data,
            false,
        );
        let encrypted_path = plain_path.with_extension("encrypted.cia");
        let decrypted_path = plain_path.with_extension("decrypted.cia");
        let plain_cia = std::fs::read(&plain_path).unwrap();

        encrypt_rom(
            &plain_path,
            &encrypted_path,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        crate::nintendo::ctr::decrypt_cia(
            &encrypted_path,
            &decrypted_path,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let decrypted_bytes = std::fs::read(&decrypted_path).unwrap();
        let original =
            CiaFile::read_options(&mut Cursor::new(&plain_cia), Endian::Little, ()).unwrap();
        let decrypted =
            CiaFile::read_options(&mut Cursor::new(&decrypted_bytes), Endian::Little, ()).unwrap();
        assert_bytes_eq(&decrypted.content_data, &original.content_data);

        let encrypted_bytes = std::fs::read(&encrypted_path).unwrap();
        let encrypted_cia =
            CiaFile::read_options(&mut Cursor::new(&encrypted_bytes), Endian::Little, ()).unwrap();
        let mut cia_cursor = Cursor::new(encrypted_bytes.as_slice());
        let title_key = derive_title_key_from_ticket(
            &mut cia_cursor,
            CiaLayout::new(&encrypted_cia.header).ticket_offset,
        )
        .unwrap();
        let second_record = &encrypted_cia.tmd.content_chunk_records[1];
        assert_eq!(second_record.content_index, 3);
        let second_offset =
            align_64(encrypted_cia.tmd.content_chunk_records[0].content_size) as usize;
        let second_end = second_offset + second_record.content_size as usize;
        let mut second_content = encrypted_cia.content_data[second_offset..second_end].to_vec();
        cbc_decrypt(
            &title_key,
            &gen_iv(second_record.content_index),
            &mut second_content,
        )
        .unwrap();

        let ncch_header = NcchHeader::read(&mut Cursor::new(&second_content[..0x200])).unwrap();
        let crypto = NcchCrypto::from_header(
            &ncch_header,
            SYNTH_CIA_TITLE_ID.to_be_bytes(),
            &SeedSource::default(),
        )
        .await
        .unwrap();
        let mut romfs =
            second_content[romfs_offset..romfs_offset + CTR_MEDIA_UNIT_SIZE as usize].to_vec();
        Aes128Ctr::new_from_slices(
            &crypto.romfs_key().unwrap(),
            &get_ncch_aes_counter(&ncch_header, NcchSection::RomFS),
        )
        .unwrap()
        .apply_keystream(&mut romfs);
        assert_eq!(&romfs[..4], b"IVFC");
    }

    #[cfg(feature = "embedded-keys")]
    fn assert_bytes_eq(left: &[u8], right: &[u8]) {
        if left == right {
            return;
        }
        let pos = left
            .iter()
            .zip(right)
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| left.len().min(right.len()));
        panic!(
            "byte mismatch at {pos}: left={:?} right={:?}, len left={} right={}",
            left.get(pos),
            right.get(pos),
            left.len(),
            right.len()
        );
    }
}
