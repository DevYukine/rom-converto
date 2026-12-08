use aes::{
    Aes128,
    cipher::{KeyIvInit, StreamCipher},
};
use byteorder::{BigEndian, ByteOrder, LittleEndian};

use crate::keys::console::scramble;
use crate::nintendo::ctr::constants::{
    CTR_MEDIA_UNIT_SIZE, CTR_NCSD_PARTITIONS, CTR_SEED_COUNTRIES, EXEFS_ENTRY_SIZE,
    EXEFS_HEADER_SIZE, EXEFS_MAX_FILE_ENTRIES, EXEFS_SECTION_BANNER, EXEFS_SECTION_ICON,
    NCCH_FLAGS_EXTRA_CRYPTO_INDEX, NCCH_FLAGS_OFFSET, NCCH_FLAGS7_FIXED_KEY, NCCH_FLAGS7_NOCRYPTO,
    NCCH_FLAGS7_SEED_CRYPTO, NCCH_MAGIC, NCCH_MAGIC_OFFSET, NCSD_PARTITION_COUNT,
    NCSD_PARTITION_ENTRY_SIZE, NCSD_PARTITION_TABLE_OFFSET, NCSD_TITLE_ID_OFFSET,
    TICKET_COMMON_KEY_IDX_OFFSET, TICKET_SIG_BODY_OFFSET, TICKET_TITLE_ID_OFFSET,
    TICKET_TITLE_KEY_OFFSET, TMD_CONTENT_COUNT_OFFSET, TMD_CONTENT_RECORD_SIZE,
    TMD_CONTENT_RECORDS_OFFSET, fixed_ncch_key, key_scramble_c, key_x,
};
use crate::nintendo::ctr::decrypt::model::{CiaContent, NcchSection};
use crate::nintendo::ctr::decrypt::reader::{CiaReader, CiaReaderArgs};
use crate::nintendo::ctr::decrypt::romfs_worker::{
    RomfsChunk, RomfsChunkWork, RomfsDecryptWorker, advance_counter,
};
use crate::nintendo::ctr::decrypt::util::{cbc_decrypt, decrypt_title_key, gen_iv};
use crate::nintendo::ctr::error::NintendoCTRError;
use crate::nintendo::ctr::models::cia::{CIA_HEADER_SIZE, CiaHeader};
use crate::nintendo::ctr::models::exe_fs_header::ExeFSHeader;
use crate::nintendo::ctr::models::ncch_header::NcchHeader;
use crate::nintendo::ctr::models::title_metadata::ContentChunkRecord;
use crate::nintendo::ctr::seed::{SeedSource, derive_seed_key_y, seedcheck_value};
use crate::nintendo::ctr::util::{align_64, is_twl_title_id};
use crate::nintendo::ctr::z3ds::models::underlying_magic;
use crate::util::embedded_keys::EmbeddedKey;
use crate::util::worker_pool::{Pool, PoolChannelClosed, PoolOutcome, parallelism};
use crate::util::{CancelToken, Cancelled, ProgressReporter, extent_end};
use anyhow::{Context, anyhow};
use binrw::BinRead;
use futures::future::select_ok;
use log::debug;
use sha2::{Digest, Sha256};
use std::io::{Cursor, SeekFrom};
use std::sync::LazyLock;
use std::{collections::HashMap, path::Path, vec};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufWriter};

pub type Aes128Ctr = ctr::Ctr128BE<Aes128>;

// RomFS and ExeFS stream in fixed CHUNK_SIZE pieces; whole sections are never
// retained in memory. RomFS keeps at most ROMFS_MAX_IN_FLIGHT chunks in
// flight, counting worker threads and the reorder queue together.
const CHUNK_SIZE: usize = 32 * 1024 * 1024;
const ROMFS_MAX_IN_FLIGHT: usize = 4;

pub(crate) fn extra_crypto_index(uses_extra_crypto: u8) -> usize {
    match uses_extra_crypto {
        0 => 0,
        1 => 1,
        10 => 2,
        11 => 3,
        _ => 0,
    }
}

pub(crate) fn derive_ctr_key(key_x: u128, key_y: u128) -> EmbeddedKey<[u8; 16]> {
    Ok(u128::to_be_bytes(scramblekey(key_x, key_y)?))
}

pub(crate) fn fixed_key(fixed_crypto: u8) -> EmbeddedKey<Option<[u8; 16]>> {
    if fixed_crypto == 0 {
        return Ok(None);
    }
    Ok(Some(u128::to_be_bytes(fixed_ncch_key(
        (fixed_crypto as usize) - 1,
    )?)))
}

type ContentHasher<'a> = Option<&'a mut Sha256>;

fn hash_bytes(hasher: &mut ContentHasher<'_>, bytes: &[u8]) {
    if let Some(h) = hasher.as_deref_mut() {
        h.update(bytes);
    }
}

async fn advance_to_offset(
    writer: &mut BufWriter<&mut File>,
    cia: &mut CiaReader,
    target_offset: u64,
    hasher: &mut ContentHasher<'_>,
) -> anyhow::Result<()> {
    if let Some(gap) = target_offset.checked_sub(writer.stream_position().await?)
        && gap > 0
    {
        // Stream the gap instead of allocating it: the section offsets come
        // straight from the NCCH header, so a crafted offset must fail the
        // read rather than build a multi-gigabyte buffer first.
        let mut buf = vec![0u8; CHUNK_SIZE.min(gap as usize)];
        let mut remaining = gap;
        while remaining > 0 {
            let len = buf.len().min(remaining as usize);
            let chunk = &mut buf[..len];
            cia.read(chunk)
                .await
                .context("reading gap bytes before section")?;
            hash_bytes(hasher, chunk);
            writer
                .write_all(chunk)
                .await
                .context("writing gap bytes before section")?;
            remaining -= len as u64;
        }
    }
    Ok(())
}

async fn copy_plain_section(
    cia: &mut CiaReader,
    writer: &mut BufWriter<&mut File>,
    size: u64,
    hasher: &mut ContentHasher<'_>,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> anyhow::Result<()> {
    let mut remaining_bytes = size;
    let mut buf = vec![0u8; CHUNK_SIZE];

    while remaining_bytes > CHUNK_SIZE as u64 {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        cia.read(&mut buf).await.context("reading plain chunk")?;
        hash_bytes(hasher, &buf);
        writer
            .write_all(&buf)
            .await
            .context("writing plain chunk")?;
        remaining_bytes -= CHUNK_SIZE as u64;
        progress.inc(CHUNK_SIZE as u64);
    }

    if remaining_bytes > 0 {
        let tail = &mut buf[..remaining_bytes as usize];
        cia.read(tail).await.context("reading final plain chunk")?;
        hash_bytes(hasher, tail);
        writer
            .write_all(tail)
            .await
            .context("writing final plain chunk")?;
        progress.inc(remaining_bytes);
    }

    Ok(())
}

/// Keying for the ExHeader section: the section counter, the derived
/// base key, and the fixed-key selector that overrides it.
struct NcchCrypto<'a> {
    ctr: &'a [u8; 16],
    base_key: [u8; 16],
    fixed_crypto: u8,
}

async fn write_exheader_section(
    cia: &mut CiaReader,
    writer: &mut BufWriter<&mut File>,
    size: u32,
    crypto: NcchCrypto<'_>,
    hasher: &mut ContentHasher<'_>,
    progress: &dyn ProgressReporter,
) -> anyhow::Result<()> {
    let mut key = crypto.base_key;
    if let Some(fixed) = fixed_key(crypto.fixed_crypto)? {
        key = fixed;
    }

    // `exhdrsize` is an unvalidated header field, so decrypt through a fixed
    // buffer instead of trusting it with one allocation.
    let mut cipher = Aes128Ctr::new_from_slices(&key, crypto.ctr)?;
    let mut buf = vec![0u8; CHUNK_SIZE.min(size as usize)];
    let mut remaining = size;
    while remaining > 0 {
        let len = buf.len().min(remaining as usize);
        let chunk = &mut buf[..len];
        cia.read(chunk).await.context("reading ExHeader")?;
        cipher.apply_keystream(chunk);
        hash_bytes(hasher, chunk);
        writer.write_all(chunk).await.context("writing ExHeader")?;
        remaining -= len as u32;
    }
    progress.inc(size as u64);
    Ok(())
}

#[derive(Debug)]
struct ExefsDecryptOptions {
    size: u32,
    ctr: [u8; 16],
    base_key: [u8; 16],
    uses_extra_crypto: u8,
    fixed_crypto: u8,
    use_seed_crypto: bool,
    key_y: u128,
}

async fn write_exefs_section(
    cia: &mut CiaReader,
    writer: &mut BufWriter<&mut File>,
    opts: ExefsDecryptOptions,
    hasher: &mut ContentHasher<'_>,
    progress: &dyn ProgressReporter,
) -> anyhow::Result<()> {
    let mut working_key = opts.base_key;
    if let Some(fixed) = fixed_key(opts.fixed_crypto)? {
        working_key = fixed;
    }

    if (opts.uses_extra_crypto != 0 || opts.use_seed_crypto) && opts.size < EXEFS_HEADER_SIZE as u32
    {
        anyhow::bail!("ExeFS section is shorter than its header");
    }
    let extra_key = (opts.uses_extra_crypto != 0 || opts.use_seed_crypto)
        .then(|| {
            derive_ctr_key(
                key_x(extra_crypto_index(opts.uses_extra_crypto))?,
                opts.key_y,
            )
        })
        .transpose()?;
    let mut base_cipher = Aes128Ctr::new_from_slices(&working_key, &opts.ctr)?;
    let mut extra_cipher = extra_key
        .as_ref()
        .map(|key| Aes128Ctr::new_from_slices(key, &opts.ctr))
        .transpose()?;

    let mut remaining = u64::from(opts.size);
    let mut offset = 0u64;
    let mut encrypted = vec![0u8; CHUNK_SIZE.min(opts.size as usize)];
    let mut decrypted = extra_cipher.as_ref().map(|_| vec![0u8; encrypted.len()]);
    let mut entries = None;

    while remaining > 0 {
        let len = remaining.min(encrypted.len() as u64) as usize;
        cia.read(&mut encrypted[..len])
            .await
            .context("reading ExeFS")?;
        if let Some(decrypted) = &mut decrypted {
            decrypted[..len].copy_from_slice(&encrypted[..len]);
            base_cipher.apply_keystream(&mut decrypted[..len]);
            extra_cipher
                .as_mut()
                .expect("extra cipher is paired with the decrypted buffer")
                .apply_keystream(&mut encrypted[..len]);

            if entries.is_none() {
                let mut parsed = Vec::with_capacity(EXEFS_MAX_FILE_ENTRIES);
                for entry_idx in 0..EXEFS_MAX_FILE_ENTRIES {
                    let start = entry_idx * EXEFS_ENTRY_SIZE;
                    let exe_info = ExeFSHeader::read(&mut Cursor::new(
                        &decrypted[start..start + EXEFS_ENTRY_SIZE],
                    ))?;
                    let name_end = exe_info.file_name.iter().rposition(|&byte| byte != 0);
                    let extra_crypto = match name_end {
                        Some(end) if exe_info.file_name[..=end].is_ascii() => {
                            exe_info.file_name[..=end] != EXEFS_SECTION_ICON
                                && exe_info.file_name[..=end] != EXEFS_SECTION_BANNER
                        }
                        _ => true,
                    };
                    if extra_crypto {
                        let start = EXEFS_HEADER_SIZE as u64
                            + u64::from(LittleEndian::read_u32(&exe_info.file_offset));
                        let end = extent_end(
                            start,
                            u64::from(LittleEndian::read_u32(&exe_info.file_size)),
                            u64::from(opts.size),
                        )
                        .ok_or_else(|| anyhow::anyhow!("ExeFS entry overruns section"))?;
                        if start < end {
                            parsed.push((start, end));
                        }
                    }
                }
                entries = Some(parsed);
            }

            let chunk_end = offset + len as u64;
            for &(start, end) in entries
                .as_ref()
                .expect("ExeFS entries are initialized before processing the chunk")
            {
                let copy_start = start.max(offset);
                let copy_end = end.min(chunk_end);
                if copy_start < copy_end {
                    let range = (copy_start - offset) as usize..(copy_end - offset) as usize;
                    decrypted[range.clone()].copy_from_slice(&encrypted[range]);
                }
            }
            hash_bytes(hasher, &decrypted[..len]);
            writer
                .write_all(&decrypted[..len])
                .await
                .context("writing ExeFS")?;
        } else {
            base_cipher.apply_keystream(&mut encrypted[..len]);
            hash_bytes(hasher, &encrypted[..len]);
            writer
                .write_all(&encrypted[..len])
                .await
                .context("writing ExeFS")?;
        }
        offset += len as u64;
        remaining -= len as u64;
        progress.inc(len as u64);
    }
    Ok(())
}

/// Keying for the RomFS section. Unlike [`NcchCrypto`] the key is
/// derived here from the extra-crypto keyslot and `key_y`.
struct RomfsCrypto<'a> {
    ctr: &'a [u8; 16],
    uses_extra_crypto: u8,
    fixed_crypto: u8,
    key_y: u128,
}

async fn write_romfs_section(
    cia: &mut CiaReader,
    writer: &mut BufWriter<&mut File>,
    size: u32,
    crypto: RomfsCrypto<'_>,
    hasher: &mut ContentHasher<'_>,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> anyhow::Result<()> {
    let mut key = derive_ctr_key(
        key_x(extra_crypto_index(crypto.uses_extra_crypto))?,
        crypto.key_y,
    )?;
    if let Some(fixed) = fixed_key(crypto.fixed_crypto)? {
        key = fixed;
    }

    let base_ctr = *crypto.ctr;
    let total_size = size as u64;
    let n_chunks = total_size.div_ceil(CHUNK_SIZE as u64);

    let workers: Vec<RomfsDecryptWorker> = (0..parallelism()).map(|_| RomfsDecryptWorker).collect();
    let pool: Pool<RomfsChunkWork, RomfsChunk, NintendoCTRError> = Pool::spawn(workers);

    let mut pending: HashMap<u64, Vec<u8>> = HashMap::new();
    let mut submit_seq: u64 = 0;
    let mut write_seq: u64 = 0;
    let mut in_flight: usize = 0;
    let mut bytes_read: u64 = 0;

    let result = async {
        while write_seq < n_chunks {
            while in_flight + pending.len() < ROMFS_MAX_IN_FLIGHT && submit_seq < n_chunks {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                let this = std::cmp::min(CHUNK_SIZE as u64, total_size - bytes_read) as usize;
                let mut buf = vec![0u8; this];
                cia.read(&mut buf).await.context("reading RomFS chunk")?;
                let counter = advance_counter(&base_ctr, bytes_read);
                pool.submit(
                    submit_seq,
                    RomfsChunkWork {
                        key,
                        counter,
                        data: buf,
                    },
                )
                .map_err(NintendoCTRError::from)?;
                bytes_read += this as u64;
                submit_seq += 1;
                in_flight += 1;
            }

            let (seq, outcome) = pool.recv();
            in_flight -= 1;
            let data = match outcome {
                PoolOutcome::Done(res) => res?.data,
                PoolOutcome::Panicked => {
                    return Err(NintendoCTRError::from(PoolChannelClosed).into());
                }
            };
            pending.insert(seq, data);

            while let Some(data) = pending.remove(&write_seq) {
                hash_bytes(hasher, &data);
                writer
                    .write_all(&data)
                    .await
                    .context("writing RomFS chunk")?;
                progress.inc(data.len() as u64);
                write_seq += 1;
            }
        }
        Ok(())
    }
    .await;

    pool.shutdown();
    result
}

pub(crate) fn get_ncch_aes_counter(hdr: &NcchHeader, section: NcchSection) -> [u8; 16] {
    let mut counter: [u8; 16] = [0; 16];
    if hdr.formatversion == 2 || hdr.formatversion == 0 {
        let mut titleid: [u8; 8] = hdr.titleid;
        titleid.reverse();
        counter[0..8].copy_from_slice(&titleid);
        counter[8] = section as u8;
    } else if hdr.formatversion == 1 {
        let x = match section {
            NcchSection::ExHeader => 512,
            NcchSection::ExeFS => hdr.exefsoffset * CTR_MEDIA_UNIT_SIZE,
            NcchSection::RomFS => hdr.romfsoffset * CTR_MEDIA_UNIT_SIZE,
        };

        counter[0..8].copy_from_slice(&hdr.titleid);
        for i in 0..4 {
            counter[12 + i] = (x >> ((3 - i) * 8) & 255) as u8
        }
    }

    counter
}

fn scramblekey(key_x: u128, key_y: u128) -> EmbeddedKey<u128> {
    Ok(scramble(key_x, key_y, key_scramble_c()?))
}

async fn fetch_seed(title_id: &str) -> anyhow::Result<[u8; 16]> {
    // Nintendo's seed CDN serves a custom certificate that won't chain to the
    // standard root store, so disabling TLS validation is the simplest way to
    // reach it.
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .tls_danger_accept_invalid_certs(true)
            .build()
            .expect("Failed to create HTTP client")
    });

    let requests = CTR_SEED_COUNTRIES.iter().map(|&country| {
        let client = &*CLIENT;
        debug!("Fetching seed for {country} ({title_id})");
        let url = format!(
            "https://kagiya-ctr.cdn.nintendo.net/title/0x{title_id}/ext_key?country={country}"
        );
        Box::pin(async move {
            let resp = client.get(&url).send().await?;
            if resp.status().is_success() {
                let bytes = resp.bytes().await?;
                Ok(bytes)
            } else {
                Err(anyhow!("HTTP {} for {}", resp.status(), country))
            }
        })
    });

    let (bytes, _others) = select_ok(requests).await?;

    let key: [u8; 16] = <[u8; 16]>::try_from(bytes.as_ref())
        .map_err(|e| anyhow!("failed to parse key bytes: {}", e))?;

    Ok(key)
}

/// Parameters required to write a decrypted NCCH section.
#[derive(Debug)]
struct NcchWriteOptions {
    offset: u64,
    size: u32,
    section: NcchSection,
    counter: [u8; 16],
    uses_extra_crypto: u8,
    fixed_crypto: u8,
    use_seed_crypto: bool,
    encrypted: bool,
    keys: [u128; 2],
}

async fn write_to_file(
    writer: &mut BufWriter<&mut File>,
    cia: &mut CiaReader,
    out_base: u64,
    opts: NcchWriteOptions,
    hasher: &mut ContentHasher<'_>,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> anyhow::Result<()> {
    advance_to_offset(writer, cia, out_base + opts.offset, hasher).await?;

    if !opts.encrypted {
        copy_plain_section(cia, writer, u64::from(opts.size), hasher, progress, cancel).await?;
        return Ok(());
    }

    let base_key = derive_ctr_key(key_x(0)?, opts.keys[0])?;

    match opts.section {
        NcchSection::ExHeader => {
            write_exheader_section(
                cia,
                writer,
                opts.size,
                NcchCrypto {
                    ctr: &opts.counter,
                    base_key,
                    fixed_crypto: opts.fixed_crypto,
                },
                hasher,
                progress,
            )
            .await?
        }
        NcchSection::ExeFS => {
            write_exefs_section(
                cia,
                writer,
                ExefsDecryptOptions {
                    size: opts.size,
                    ctr: opts.counter,
                    base_key,
                    uses_extra_crypto: opts.uses_extra_crypto,
                    fixed_crypto: opts.fixed_crypto,
                    use_seed_crypto: opts.use_seed_crypto,
                    key_y: opts.keys[1],
                },
                hasher,
                progress,
            )
            .await?
        }
        NcchSection::RomFS => {
            write_romfs_section(
                cia,
                writer,
                opts.size,
                RomfsCrypto {
                    ctr: &opts.counter,
                    uses_extra_crypto: opts.uses_extra_crypto,
                    fixed_crypto: opts.fixed_crypto,
                    key_y: opts.keys[1],
                },
                hasher,
                progress,
                cancel,
            )
            .await?
        }
    };

    Ok(())
}

/// The seed KeyY for an NCCH of the title `title_id` (big-endian): the
/// first seed in the local databases of `seeds` that the header's seed
/// check verifies, else the CDN's seed. A `--seeddb` file is the only
/// source when given, so its missing seed is an error and no request goes
/// out.
pub(crate) async fn get_new_key(
    key_y: u128,
    header: &NcchHeader,
    title_id: [u8; 8],
    seeds: &SeedSource,
) -> anyhow::Result<u128> {
    let title = hex::encode(title_id);
    if let Some(seed) = seeds.local_seed(title_id, &header.seedcheck)? {
        return Ok(derive_seed_key_y(key_y, &seed));
    }
    if let Some(file) = &seeds.file {
        return Err(anyhow!(
            "{} holds no seed for title {title} that passes the seed check",
            file.display()
        ));
    }
    let seed = fetch_seed(&title).await?;
    let mut title_id_le = title_id;
    title_id_le.reverse();
    if seedcheck_value(&seed, &title_id_le) == BigEndian::read_u32(&header.seedcheck) {
        return Ok(derive_seed_key_y(key_y, &seed));
    }
    Err(anyhow!(
        "Seed verification failed: SHA256 mismatch for title {title}"
    ))
}

/// Where one NCCH lands in the output and which title it belongs to.
/// `title_id` may be all zeros, in which case the NCCH header's own
/// program ID is used. `content_size` is the size declared for the content
/// the NCCH lives in (CIA content record, NCSD partition, or the file itself),
/// which bounds the header's section offsets.
pub struct NcchOutput {
    pub out_base: u64,
    pub offs: u64,
    pub title_id: [u8; 8],
    pub content_size: u64,
}

pub async fn parse_ncch(
    cia: &mut CiaReader,
    out: &mut File,
    output: NcchOutput,
    mut hasher: ContentHasher<'_>,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> anyhow::Result<()> {
    let NcchOutput {
        out_base,
        offs,
        mut title_id,
        content_size,
    } = output;
    if cia.from_ncsd {
        debug!("  Parsing {} NCCH", CTR_NCSD_PARTITIONS[cia.cidx as usize]);
    } else if cia.single_ncch {
        debug!(
            "  Parsing NCCH in file: {}",
            cia.path.file_name().and_then(|s| s.to_str()).unwrap_or("")
        );
    } else {
        debug!("Parsing NCCH: {}", cia.cidx)
    }

    cia.seek(offs).await?;
    let mut tmp = [0u8; 512];
    cia.read(&mut tmp).await?;
    let header = NcchHeader::read(&mut Cursor::new(&tmp))?;
    // Ignore stale offsets for absent sections, and reject active section ranges
    // that fall outside the declared content before they become seek targets.
    let exefs_offset = u64::from(header.exefsoffset) * u64::from(CTR_MEDIA_UNIT_SIZE);
    let exefs_size = u64::from(header.exefssize) * u64::from(CTR_MEDIA_UNIT_SIZE);
    let romfs_offset = u64::from(header.romfsoffset) * u64::from(CTR_MEDIA_UNIT_SIZE);
    let romfs_size = u64::from(header.romfssize) * u64::from(CTR_MEDIA_UNIT_SIZE);
    if exefs_size > 0 && extent_end(exefs_offset, exefs_size, content_size).is_none() {
        return Err(anyhow!(
            "ExeFS range {exefs_offset:#x}..{:#x} exceeds the declared content size {content_size:#x}",
            exefs_offset + exefs_size
        ));
    }
    if romfs_size > 0 && extent_end(romfs_offset, romfs_size, content_size).is_none() {
        return Err(anyhow!(
            "RomFS range {romfs_offset:#x}..{:#x} exceeds the declared content size {content_size:#x}",
            romfs_offset + romfs_size
        ));
    }
    if title_id.iter().all(|&x| x == 0) {
        title_id = header.programid;
        title_id.reverse();
    }

    let ncch_key_y = BigEndian::read_u128(header.signature[0..16].try_into()?);
    let mut tid: [u8; 8] = header.titleid;
    tid.reverse();

    let uses_extra_crypto: u8 = header.flags[NCCH_FLAGS_EXTRA_CRYPTO_INDEX];

    if uses_extra_crypto != 0 {
        debug!("  Uses extra NCCH crypto, keyslot 0x25");
    }

    let mut fixed_crypto: u8 = 0;
    let mut encrypted: bool = true;

    if (header.flags[7] & NCCH_FLAGS7_FIXED_KEY) != 0 {
        if (tid[3] & 16) != 0 {
            fixed_crypto = 2
        } else {
            fixed_crypto = 1
        }
        debug!("  Uses fixed-key crypto")
    }

    if (header.flags[7] & NCCH_FLAGS7_NOCRYPTO) != 0 {
        encrypted = false;
        debug!("  Not encrypted")
    }

    let use_seed_crypto: bool = (header.flags[7] & NCCH_FLAGS7_SEED_CRYPTO) != 0;
    let mut key_y = ncch_key_y;

    if use_seed_crypto {
        // The CDN seed fetch has no timeout, so a stalled request must still
        // stop on cancel.
        key_y = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Cancelled.into()),
            key = get_new_key(ncch_key_y, &header, title_id, seeds) => key?,
        };
        debug!("Uses 9.6 NCCH Seed crypto with KeyY: {key_y:032X}");
    }

    tmp[NCCH_FLAGS_OFFSET + 7] = decrypted_flags7(tmp[NCCH_FLAGS_OFFSET + 7]);

    out.seek(SeekFrom::Start(out_base)).await?;
    let mut writer = BufWriter::new(out);

    hash_bytes(&mut hasher, &tmp);
    writer.write_all(&tmp).await?;

    if header.exhdrsize != 0 {
        let counter = get_ncch_aes_counter(&header, NcchSection::ExHeader);
        write_to_file(
            &mut writer,
            cia,
            out_base,
            NcchWriteOptions {
                offset: EXEFS_HEADER_SIZE as u64,
                size: header.exhdrsize * 2,
                section: NcchSection::ExHeader,
                counter,
                uses_extra_crypto,
                fixed_crypto,
                use_seed_crypto,
                encrypted,
                keys: [ncch_key_y, key_y],
            },
            &mut hasher,
            progress,
            cancel,
        )
        .await?;
    }

    if header.exefssize != 0 {
        let counter = get_ncch_aes_counter(&header, NcchSection::ExeFS);
        write_to_file(
            &mut writer,
            cia,
            out_base,
            NcchWriteOptions {
                offset: exefs_offset,
                size: header.exefssize * CTR_MEDIA_UNIT_SIZE,
                section: NcchSection::ExeFS,
                counter,
                uses_extra_crypto,
                fixed_crypto,
                use_seed_crypto,
                encrypted,
                keys: [ncch_key_y, key_y],
            },
            &mut hasher,
            progress,
            cancel,
        )
        .await?;
    }

    if header.romfssize != 0 {
        let counter = get_ncch_aes_counter(&header, NcchSection::RomFS);
        write_to_file(
            &mut writer,
            cia,
            out_base,
            NcchWriteOptions {
                offset: romfs_offset,
                size: header.romfssize * CTR_MEDIA_UNIT_SIZE,
                section: NcchSection::RomFS,
                counter,
                uses_extra_crypto,
                fixed_crypto,
                use_seed_crypto,
                encrypted,
                keys: [ncch_key_y, key_y],
            },
            &mut hasher,
            progress,
            cancel,
        )
        .await?;
    }

    writer.flush().await?;

    Ok(())
}

/// Keep every flag except the crypto-only fixed-key and seed bits, so `ctr encrypt`
/// restores ManualDisclosure and the rest; readers such as pyctr look up a seed
/// whenever the seed bit is set, even on decrypted data.
fn decrypted_flags7(flags7: u8) -> u8 {
    flags7 & !(NCCH_FLAGS7_FIXED_KEY | NCCH_FLAGS7_SEED_CRYPTO) | NCCH_FLAGS7_NOCRYPTO
}

/// Read the NCSD media id as a big-endian title id, the order the seed lookup
/// takes; the header stores it little-endian.
pub(crate) async fn read_ncsd_title_id(file: &mut File) -> anyhow::Result<[u8; 8]> {
    let mut title_id = [0u8; 8];
    file.seek(SeekFrom::Start(NCSD_TITLE_ID_OFFSET)).await?;
    file.read_exact(&mut title_id).await?;
    title_id.reverse();
    Ok(title_id)
}

pub async fn parse_and_decrypt_ncsd(
    input: &Path,
    out: &mut File,
    partition: Option<u8>,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> anyhow::Result<()> {
    debug!("Parsing NCSD file: {}", input.display());

    let mut rom_file = File::open(input).await?;

    // Verify NCSD magic at offset 0x100
    let mut magic_buf = [0u8; 4];
    rom_file
        .seek(SeekFrom::Start(NCCH_MAGIC_OFFSET as u64))
        .await?;
    rom_file.read_exact(&mut magic_buf).await?;
    if magic_buf != underlying_magic::NCSD {
        return Err(anyhow!("not a valid NCSD file: wrong magic"));
    }

    let title_id = read_ncsd_title_id(&mut rom_file).await?;

    // Partition table: 8 entries, each (offset_mu: u32, size_mu: u32) LE.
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

        if let Some(target) = partition
            && i as u8 != target
        {
            continue;
        }

        let partition_offset = offset_mu as u64 * CTR_MEDIA_UNIT_SIZE as u64;

        debug!(
            "  Partition {i} ({partition_name}) at offset 0x{partition_offset:X}, size {size_mu} MU",
        );

        let mut reader = CiaReader::new(CiaReaderArgs {
            file: rom_file.try_clone().await?,
            encrypted: false,
            path: input.to_path_buf(),
            key: [0u8; 16],
            cidx: i as u16,
            contentoff: 0,
            single_ncch: false,
            from_ncsd: true,
        });

        parse_ncch(
            &mut reader,
            out,
            NcchOutput {
                out_base: partition_offset,
                offs: partition_offset,
                title_id,
                content_size: u64::from(size_mu) * u64::from(CTR_MEDIA_UNIT_SIZE),
            },
            None,
            seeds,
            progress,
            cancel,
        )
        .await?;
    }

    Ok(())
}

pub async fn parse_and_decrypt_ncch(
    input: &Path,
    out: &mut File,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> anyhow::Result<()> {
    debug!("Parsing standalone NCCH file: {}", input.display());

    let rom_file = File::open(input).await?;
    let content_size = rom_file.metadata().await?.len();

    let mut reader = CiaReader::new(CiaReaderArgs {
        file: rom_file,
        encrypted: false,
        path: input.to_path_buf(),
        key: [0u8; 16],
        cidx: 0,
        contentoff: 0,
        single_ncch: true,
        from_ncsd: false,
    });

    parse_ncch(
        &mut reader,
        out,
        NcchOutput {
            out_base: 0,
            offs: 0,
            title_id: [0u8; 8],
            content_size,
        },
        None,
        seeds,
        progress,
        cancel,
    )
    .await?;

    Ok(())
}

/// Decrypts every present NCCH content of a CIA and writes the decrypted
/// bytes directly into `out` at its current position, in TMD-record order.
/// Records excluded by the header's content_index bitmap are skipped.
/// Returns the SHA-256 of each decrypted content, one per present record in
/// the order those records were processed, so the caller can recompute the
/// TMD content hashes without a read-back pass.
pub async fn parse_and_decrypt_cia(
    input: &Path,
    out: &mut File,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> anyhow::Result<Vec<[u8; 32]>> {
    debug!("Parsing CIA file: {}", input.display());

    let mut rom_file = File::open(input).await?;

    let mut header_buf = vec![0u8; CIA_HEADER_SIZE as usize];
    rom_file.read_exact(&mut header_buf).await?;
    let cia_header = CiaHeader::read_le(&mut Cursor::new(&header_buf))?;

    let cachainoff = align_64(cia_header.header_size as u64);
    let tikoff = align_64(cachainoff + cia_header.cert_chain_size as u64);
    let tmdoff = align_64(tikoff + cia_header.ticket_size as u64);
    let contentoffs = align_64(tmdoff + cia_header.tmd_size as u64);

    let (title_key, title_id) = read_ticket_title_key(&mut rom_file, tikoff).await?;

    // TWL/DSiWare content is a modcrypt SRL, not an NCCH. A decrypt only strips
    // the outer titlekey CBC layer; the NCCH probe/gate and parse are skipped.
    let is_twl = is_twl_title_id(u64::from_be_bytes(title_id));

    rom_file
        .seek(SeekFrom::Start(tmdoff + TMD_CONTENT_COUNT_OFFSET))
        .await?;
    let mut content_count: [u8; 2] = [0; 2];
    rom_file.read_exact(&mut content_count).await?;

    let content_count = BigEndian::read_u16(&content_count);
    // Older CIAs produced by this tool never set the header's content_index
    // bitmap. Treat an all-zero bitmap as "every declared record is present"
    // so those files keep decrypting their content instead of silently
    // producing an empty output.
    let legacy_all_present =
        cia_header.content_index.iter().all(|&b| b == 0) && content_count as usize > 0;

    let mut hashes: Vec<[u8; 32]> = Vec::with_capacity(content_count as usize);
    let mut next_content_offs = 0;
    let mut out_pos = out.stream_position().await?;
    for i in 0..content_count {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        rom_file
            .seek(SeekFrom::Start(
                tmdoff + TMD_CONTENT_RECORDS_OFFSET + (TMD_CONTENT_RECORD_SIZE * i as u64),
            ))
            .await?;
        let mut record_buf = vec![0u8; TMD_CONTENT_RECORD_SIZE as usize];
        rom_file.read_exact(&mut record_buf).await?;
        let record = ContentChunkRecord::read_be(&mut Cursor::new(&record_buf))?;

        let content = CiaContent {
            cid: record.content_id,
            cidx: record.content_index,
            ctype: record.content_type.0,
            csize: record.content_size,
        };

        if !legacy_all_present && !cia_header.has_content_index(content.cidx as usize) {
            continue;
        }

        let cenc = (content.ctype & 1) != 0;

        if !is_twl {
            ensure_ncch_magic(
                &mut rom_file,
                contentoffs + next_content_offs,
                &content,
                cenc,
                &title_key,
            )
            .await?;
        }

        rom_file
            .seek(SeekFrom::Start(contentoffs + next_content_offs))
            .await?;
        let mut cia_handle = CiaReader::new(CiaReaderArgs {
            file: rom_file.try_clone().await?,
            encrypted: cenc,
            path: input.to_path_buf(),
            key: title_key,
            cidx: content.cidx,
            contentoff: contentoffs + next_content_offs,
            single_ncch: false,
            from_ncsd: false,
        });
        next_content_offs += align_64(content.csize);

        let mut hasher = Sha256::new();
        if is_twl {
            copy_twl_content(
                &mut cia_handle,
                out,
                out_pos,
                content.csize,
                &mut hasher,
                progress,
                cancel,
            )
            .await?;
        } else {
            parse_ncch(
                &mut cia_handle,
                out,
                NcchOutput {
                    out_base: out_pos,
                    offs: 0,
                    title_id,
                    content_size: content.csize,
                },
                Some(&mut hasher),
                seeds,
                progress,
                cancel,
            )
            .await?;
        }
        out_pos = out.stream_position().await?;
        hashes.push(hasher.finalize().into());
    }

    Ok(hashes)
}

/// Reads the ticket's encrypted title key, title id, and common key index at
/// `tikoff` and returns the decrypted key alongside the big-endian title id.
async fn read_ticket_title_key(
    rom_file: &mut File,
    tikoff: u64,
) -> anyhow::Result<([u8; 16], [u8; 8])> {
    let sig_body = tikoff + TICKET_SIG_BODY_OFFSET;

    rom_file
        .seek(SeekFrom::Start(sig_body + TICKET_TITLE_KEY_OFFSET))
        .await?;
    let mut enckey = [0u8; 16];
    rom_file.read_exact(&mut enckey).await?;

    rom_file
        .seek(SeekFrom::Start(sig_body + TICKET_TITLE_ID_OFFSET))
        .await?;
    let mut title_id = [0u8; 8];
    rom_file.read_exact(&mut title_id).await?;

    rom_file
        .seek(SeekFrom::Start(sig_body + TICKET_COMMON_KEY_IDX_OFFSET))
        .await?;
    let mut cmnkeyidx: u8 = 0;
    rom_file
        .read_exact(std::slice::from_mut(&mut cmnkeyidx))
        .await?;

    let title_key = decrypt_title_key(cmnkeyidx as usize, &title_id, enckey)?;
    Ok((title_key, title_id))
}

/// Rejects a content whose first block is not an NCCH once decrypted, which
/// is how a wrong (usually forged) title key shows up.
async fn ensure_ncch_magic(
    rom_file: &mut File,
    offset: u64,
    content: &CiaContent,
    encrypted: bool,
    title_key: &[u8; 16],
) -> anyhow::Result<()> {
    rom_file.seek(SeekFrom::Start(offset)).await?;
    let mut probe_buf: [u8; 512] = [0; 512];
    rom_file.read_exact(&mut probe_buf).await?;

    if encrypted {
        cbc_decrypt(title_key, &gen_iv(content.cidx), &mut probe_buf)?;
    }

    if probe_buf[256..260] == *NCCH_MAGIC.as_bytes() {
        return Ok(());
    }
    Err(if encrypted {
        anyhow!(
            "content {:08x} (index {}) is not an NCCH after decryption; \
             the title key is likely wrong - supply the real cetk/ticket",
            content.cid,
            content.cidx
        )
    } else {
        anyhow!(
            "content {:08x} (index {}) is not an NCCH",
            content.cid,
            content.cidx
        )
    })
}

/// Strips only the outer titlekey CBC: streams the whole content through the
/// reader and writes the plaintext SRL verbatim. Modcrypt and any NCCH-layer
/// work are left untouched.
async fn copy_twl_content(
    cia_handle: &mut CiaReader,
    out: &mut File,
    out_pos: u64,
    csize: u64,
    hasher: &mut Sha256,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> anyhow::Result<()> {
    cia_handle.seek(0).await?;
    out.seek(SeekFrom::Start(out_pos)).await?;
    let mut writer = BufWriter::new(out);
    let mut h: ContentHasher = Some(hasher);
    copy_plain_section(cia_handle, &mut writer, csize, &mut h, progress, cancel).await?;
    writer.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::NoProgress;

    /// A `--seeddb` file is the only seed source: a seed it lacks or holds
    /// wrong fails before the CDN fallback, which this test never reaches.
    #[tokio::test]
    async fn explicit_seeddb_without_the_seed_errors_before_the_cdn() {
        use crate::nintendo::ctr::test_fixtures::{make_ncch_header_bytes, make_seeddb};
        const TITLE_ID: u64 = 0x0004_0000_0012_3400;
        let seed = [0x11; 16];
        let mut header =
            NcchHeader::read(&mut Cursor::new(make_ncch_header_bytes(TITLE_ID))).unwrap();
        header.seedcheck = seedcheck_value(&seed, &TITLE_ID.to_le_bytes()).to_be_bytes();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("seeddb.bin");
        let seeds = || SeedSource::new(dir.path(), Some(file.clone())).unwrap();
        let id = TITLE_ID.to_be_bytes();

        for entries in [vec![(TITLE_ID + 1, seed)], vec![(TITLE_ID, [0x22; 16])]] {
            std::fs::write(&file, make_seeddb(&entries)).unwrap();
            let err = get_new_key(7, &header, id, &seeds()).await.unwrap_err();
            assert!(
                err.to_string().contains(&file.display().to_string()),
                "{err}"
            );
        }
        std::fs::write(&file, make_seeddb(&[(TITLE_ID, seed)])).unwrap();
        let key_y = get_new_key(7, &header, id, &seeds()).await.unwrap();
        assert_eq!(key_y, derive_seed_key_y(7, &seed));
    }
    #[cfg(feature = "embedded-keys")]
    use binrw::BinWrite;
    #[cfg(feature = "embedded-keys")]
    use tokio::io::AsyncReadExt;
    #[cfg(feature = "embedded-keys")]
    fn make_sectioned_ncch(title_id: u64) -> (Vec<u8>, Vec<u8>) {
        use crate::nintendo::ctr::constants::{NCCH_FLAGS_OFFSET, NCCH_FLAGS7_NOCRYPTO};
        use crate::nintendo::ctr::test_fixtures::make_ncch_header_bytes;

        let key_y = 0x0123_4567_89AB_CDEF_0011_2233_4455_6677u128;
        let mut header = make_ncch_header_bytes(title_id);
        header[..16].copy_from_slice(&key_y.to_be_bytes());
        header[NCCH_FLAGS_OFFSET + 7] = 0;
        header[0x180..0x184].copy_from_slice(&0x10u32.to_le_bytes());
        header[0x1A0..0x1A4].copy_from_slice(&2u32.to_le_bytes());
        header[0x1A4..0x1A8].copy_from_slice(&1u32.to_le_bytes());
        header[0x1B0..0x1B4].copy_from_slice(&3u32.to_le_bytes());
        header[0x1B4..0x1B8].copy_from_slice(&1u32.to_le_bytes());
        let parsed = NcchHeader::read(&mut Cursor::new(&header)).unwrap();
        let key = derive_ctr_key(key_x(0).unwrap(), key_y).unwrap();

        let mut ncch = vec![0xA5; 0x800];
        ncch[..0x200].copy_from_slice(&header);

        let mut exheader: Vec<u8> = (0..0x20).map(|i| (0x31 + i) as u8).collect();
        Aes128Ctr::new_from_slices(&key, &get_ncch_aes_counter(&parsed, NcchSection::ExHeader))
            .unwrap()
            .apply_keystream(&mut exheader);
        ncch[0x200..0x220].copy_from_slice(&exheader);

        let mut exefs = vec![0x5A; 0x200];
        Aes128Ctr::new_from_slices(&key, &get_ncch_aes_counter(&parsed, NcchSection::ExeFS))
            .unwrap()
            .apply_keystream(&mut exefs);
        ncch[0x400..0x600].copy_from_slice(&exefs);

        let mut romfs = vec![0xC3; 0x200];
        romfs[..4].copy_from_slice(b"IVFC");
        Aes128Ctr::new_from_slices(&key, &get_ncch_aes_counter(&parsed, NcchSection::RomFS))
            .unwrap()
            .apply_keystream(&mut romfs);
        ncch[0x600..0x800].copy_from_slice(&romfs);

        let mut expected = ncch.clone();
        expected[NCCH_FLAGS_OFFSET + 7] |= NCCH_FLAGS7_NOCRYPTO;
        expected[0x200..0x220]
            .copy_from_slice(&(0..0x20).map(|i| (0x31 + i) as u8).collect::<Vec<_>>());
        expected[0x400..0x600].fill(0x5A);
        expected[0x600..0x800].fill(0xC3);
        expected[0x600..0x604].copy_from_slice(b"IVFC");
        (ncch, expected)
    }

    fn cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
        use block_padding::NoPadding;
        use cbc::cipher::{BlockModeEncrypt, KeyIvInit};

        let mut buf = plaintext.to_vec();
        buf.resize(plaintext.len() + 16, 0);
        cbc::Encryptor::<Aes128>::new_from_slices(key, iv)
            .unwrap()
            .encrypt_padded::<NoPadding>(&mut buf, plaintext.len())
            .unwrap()
            .to_vec()
    }

    #[cfg(feature = "embedded-keys")]
    fn synthetic_title_key(title_id: u64) -> [u8; 16] {
        use crate::nintendo::ctr::constants::CTR_COMMON_KEYS_HEX;

        let mut iv = [0u8; 16];
        iv[..8].copy_from_slice(&title_id.to_be_bytes());
        let mut title_key = [0xFFu8; 16];
        cbc_decrypt(&CTR_COMMON_KEYS_HEX.unwrap()[1], &iv, &mut title_key).unwrap();
        title_key
    }
    #[tokio::test]
    async fn write_exefs_section_accepts_short_plain_crypto_sections() {
        let key = [0x24; 16];
        let counter = [0x17; 16];
        let plaintext = vec![0x5A; 0x100];
        let mut encrypted = plaintext.clone();
        Aes128Ctr::new_from_slices(&key, &counter)
            .unwrap()
            .apply_keystream(&mut encrypted);

        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("exefs.bin");
        let out_path = tmp.path().join("out.bin");
        std::fs::write(&in_path, encrypted).unwrap();
        let in_file = File::open(&in_path).await.unwrap();
        let mut reader = CiaReader::new(CiaReaderArgs {
            file: in_file,
            encrypted: false,
            path: in_path,
            key: [0; 16],
            cidx: 0,
            contentoff: 0,
            single_ncch: true,
            from_ncsd: false,
        });
        reader.seek(0).await.unwrap();

        let mut out = File::create(&out_path).await.unwrap();
        {
            let mut writer = BufWriter::new(&mut out);
            let mut hasher: ContentHasher<'_> = None;
            write_exefs_section(
                &mut reader,
                &mut writer,
                ExefsDecryptOptions {
                    size: plaintext.len() as u32,
                    ctr: counter,
                    base_key: key,
                    uses_extra_crypto: 0,
                    fixed_crypto: 0,
                    use_seed_crypto: false,
                    key_y: 0,
                },
                &mut hasher,
                &NoProgress,
            )
            .await
            .unwrap();
            writer.flush().await.unwrap();
        }

        assert_eq!(tokio::fs::read(out_path).await.unwrap(), plaintext);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn write_exefs_section_streams_multiple_chunks() {
        let key = [0x24; 16];
        let counter = [0x17; 16];
        let key_y = 0x0123_4567_89AB_CDEF_0011_2233_4455_6677;
        let size = (CHUNK_SIZE + 17) as u32;
        let mut plaintext: Vec<u8> = (0..size)
            .map(|i| (i.wrapping_mul(31) % 251) as u8)
            .collect();
        plaintext[..EXEFS_HEADER_SIZE].fill(0);
        ExeFSHeader {
            file_name: *b"code\0\0\0\0",
            file_offset: 0u32.to_le_bytes(),
            file_size: 0x100u32.to_le_bytes(),
        }
        .write(&mut Cursor::new(&mut plaintext))
        .unwrap();
        let file_range = EXEFS_HEADER_SIZE..EXEFS_HEADER_SIZE + 0x100;
        let mut encrypted = plaintext.clone();
        Aes128Ctr::new_from_slices(&key, &counter)
            .unwrap()
            .apply_keystream(&mut encrypted);
        let extra_key = derive_ctr_key(key_x(1).unwrap(), key_y).unwrap();
        let mut extra_encrypted = plaintext.clone();
        Aes128Ctr::new_from_slices(&extra_key, &counter)
            .unwrap()
            .apply_keystream(&mut extra_encrypted);
        encrypted[file_range.clone()].copy_from_slice(&extra_encrypted[file_range]);

        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("exefs.bin");
        let out_path = tmp.path().join("out.bin");
        std::fs::write(&in_path, encrypted).unwrap();
        let in_file = File::open(&in_path).await.unwrap();
        let mut reader = CiaReader::new(CiaReaderArgs {
            file: in_file,
            encrypted: false,
            path: in_path,
            key: [0; 16],
            cidx: 0,
            contentoff: 0,
            single_ncch: true,
            from_ncsd: false,
        });
        reader.seek(0).await.unwrap();

        let mut out = File::create(&out_path).await.unwrap();
        let mut content_hash = Sha256::new();
        let expected_hash = Sha256::digest(&plaintext);
        {
            let mut writer = BufWriter::new(&mut out);
            let mut hasher = Some(&mut content_hash);
            write_exefs_section(
                &mut reader,
                &mut writer,
                ExefsDecryptOptions {
                    size,
                    ctr: counter,
                    base_key: key,
                    uses_extra_crypto: 1,
                    fixed_crypto: 0,
                    use_seed_crypto: false,
                    key_y,
                },
                &mut hasher,
                &NoProgress,
            )
            .await
            .unwrap();
            writer.flush().await.unwrap();
        }

        let output = tokio::fs::read(out_path).await.unwrap();
        assert_eq!(output, plaintext);
        assert_eq!(content_hash.finalize(), expected_hash);
    }

    /// Title-key CBC decryption must remain continuous across ExeFS read chunks.
    #[tokio::test]
    async fn write_exefs_section_streams_titlekey_cbc_across_chunks() {
        for cidx in [3u16, 0x0301] {
            let cbc_key = [0x5A; 16];
            let base_key = [0x24; 16];
            let counter = [0x17; 16];
            let size = (2 * CHUNK_SIZE + 0x1000) as u32;

            let plaintext: Vec<u8> = (0..size)
                .map(|i| (i.wrapping_mul(31) % 251) as u8)
                .collect();

            // Encrypt the NCCH section first, then apply the outer CIA CBC layer.
            let mut inner = plaintext.clone();
            Aes128Ctr::new_from_slices(&base_key, &counter)
                .unwrap()
                .apply_keystream(&mut inner);
            let encrypted = cbc_encrypt(&cbc_key, &gen_iv(cidx), &inner);

            let tmp = tempfile::tempdir().unwrap();
            let in_path = tmp.path().join("exefs.bin");
            std::fs::write(&in_path, &encrypted).unwrap();
            let out_path = tmp.path().join("out.bin");

            let in_file = File::open(&in_path).await.unwrap();
            let mut reader = CiaReader::new(CiaReaderArgs {
                file: in_file,
                encrypted: true,
                path: in_path.clone(),
                key: cbc_key,
                cidx,
                contentoff: 0,
                single_ncch: false,
                from_ncsd: false,
            });
            reader.seek(0).await.unwrap();

            let mut out = File::create(&out_path).await.unwrap();
            {
                let mut writer = BufWriter::new(&mut out);
                let mut hasher: ContentHasher = None;
                write_exefs_section(
                    &mut reader,
                    &mut writer,
                    ExefsDecryptOptions {
                        size,
                        ctr: counter,
                        base_key,
                        uses_extra_crypto: 0,
                        fixed_crypto: 0,
                        use_seed_crypto: false,
                        key_y: 0,
                    },
                    &mut hasher,
                    &NoProgress,
                )
                .await
                .unwrap();
                writer.flush().await.unwrap();
            }

            let output = tokio::fs::read(out_path).await.unwrap();
            assert_eq!(
                output, plaintext,
                "ExeFS bytes must survive chunked CBC reads"
            );
        }
    }

    /// A header-claimed section offset outside the declared content size must
    /// be rejected up front, before it becomes a multi-gigabyte seek target
    /// or allocation.
    #[tokio::test]
    async fn parse_ncch_rejects_section_offset_past_declared_content_size() {
        use crate::nintendo::ctr::test_fixtures::make_ncch_header_bytes;

        let mut ncch = make_ncch_header_bytes(0x0004000000030000);
        ncch[0x1A0..0x1A4].copy_from_slice(&0x0040_0000u32.to_le_bytes()); // exefsoffset (media units) = 0x8000_0000 bytes
        ncch[0x1A4..0x1A8].copy_from_slice(&0x10u32.to_le_bytes()); // exefssize

        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("craft.ncch");
        std::fs::write(&in_path, &ncch).unwrap();
        let out_path = tmp.path().join("out.bin");
        let mut out = File::create(&out_path).await.unwrap();

        let result = parse_and_decrypt_ncch(
            &in_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await;
        assert!(
            result.is_err(),
            "section offset past the declared content size must be rejected"
        );
    }

    #[tokio::test]
    async fn parse_ncch_allows_stale_offsets_for_zero_size_sections() {
        use crate::nintendo::ctr::test_fixtures::make_ncch_header_bytes;

        let mut ncch = make_ncch_header_bytes(0x0004000000030000);
        ncch[0x1A0..0x1A4].copy_from_slice(&0x0040_0000u32.to_le_bytes());
        ncch[0x1A4..0x1A8].copy_from_slice(&0u32.to_le_bytes());
        ncch[0x1B0..0x1B4].copy_from_slice(&0x0040_0000u32.to_le_bytes());
        ncch[0x1B4..0x1B8].copy_from_slice(&0u32.to_le_bytes());

        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("stale-offset.ncch");
        std::fs::write(&in_path, &ncch).unwrap();
        let out_path = tmp.path().join("out.bin");
        let in_file = File::open(&in_path).await.unwrap();
        let mut reader = CiaReader::new(CiaReaderArgs {
            file: in_file,
            encrypted: false,
            path: in_path,
            key: [0u8; 16],
            cidx: 0,
            contentoff: 0,
            single_ncch: true,
            from_ncsd: false,
        });
        let mut out = File::create(&out_path).await.unwrap();

        parse_ncch(
            &mut reader,
            &mut out,
            NcchOutput {
                out_base: 0,
                offs: 0,
                title_id: [0u8; 8],
                content_size: 0x200,
            },
            None,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .expect("zero-size sections must not validate stale offsets");
    }

    #[tokio::test]
    async fn parse_ncch_bounds_section_size_within_declared_content() {
        use crate::nintendo::ctr::test_fixtures::make_ncch_header_bytes;

        let mut ncch = make_ncch_header_bytes(0x0004000000030000);
        ncch[0x1A0..0x1A4].copy_from_slice(&1u32.to_le_bytes());
        ncch[0x1A4..0x1A8].copy_from_slice(&1u32.to_le_bytes());
        ncch.resize(0x300, 0);

        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("overrun.ncch");
        std::fs::write(&in_path, &ncch).unwrap();
        let out_path = tmp.path().join("out.bin");
        let in_file = File::open(&in_path).await.unwrap();
        let mut reader = CiaReader::new(CiaReaderArgs {
            file: in_file,
            encrypted: false,
            path: in_path,
            key: [0u8; 16],
            cidx: 0,
            contentoff: 0,
            single_ncch: true,
            from_ncsd: false,
        });
        let mut out = File::create(&out_path).await.unwrap();

        let result = parse_ncch(
            &mut reader,
            &mut out,
            NcchOutput {
                out_base: 0,
                offs: 0,
                title_id: [0u8; 8],
                content_size: 0x300,
            },
            None,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await;
        assert!(
            result.unwrap_err().to_string().contains("ExeFS range"),
            "the declared section range must be rejected before reading"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_ncch_romfs_without_titlekey_cbc_preserves_ivfc_magic() {
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;

        let title_id = 0x0004000000030000;
        let (content, expected) = make_sectioned_ncch(title_id);
        let (_tmp, in_path) = synth_cia_with_content(
            title_id,
            vec![(1, 7, content.clone(), [0u8; 32])],
            content,
            false,
        );
        let out_path = in_path.with_extension("out.ncch");
        let mut out = File::create(&out_path).await.unwrap();

        parse_and_decrypt_cia(
            &in_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        out.flush().await.unwrap();
        let decrypted = tokio::fs::read(out_path).await.unwrap();
        assert_eq!(&decrypted[0x600..0x604], b"IVFC");
        assert_eq!(decrypted, expected);
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_titlekey_encrypted_multi_content_sections_round_trip() {
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;

        let title_id = 0x0004000000030000;
        let (plain0, expected0) = make_sectioned_ncch(title_id);
        let (plain3, expected3) = make_sectioned_ncch(title_id);
        let title_key = synthetic_title_key(title_id);
        let encrypted0 = cbc_encrypt(&title_key, &gen_iv(0), &plain0);
        let encrypted3 = cbc_encrypt(&title_key, &gen_iv(3), &plain3);
        let mut content_data = encrypted0.clone();
        content_data.extend_from_slice(&encrypted3);
        let (_tmp, in_path) = synth_cia_with_content(
            title_id,
            vec![(1, 0, encrypted0, [0u8; 32]), (2, 3, encrypted3, [0u8; 32])],
            content_data,
            true,
        );
        let out_path = in_path.with_extension("out.ncch");
        let mut out = File::create(&out_path).await.unwrap();

        parse_and_decrypt_cia(
            &in_path,
            &mut out,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        out.flush().await.unwrap();
        let decrypted = tokio::fs::read(out_path).await.unwrap();
        let mut expected = expected0;
        expected.extend_from_slice(&expected3);
        assert_eq!(decrypted, expected);
    }

    /// A gap the declared content size only makes plausible but the file
    /// cannot back must fail while streaming through the fixed chunk buffer;
    /// the pre-fix code allocated the whole gap (here about 4 GiB) first.
    #[tokio::test]
    async fn parse_ncch_fails_when_gap_reaches_past_end_of_file() {
        use crate::nintendo::ctr::test_fixtures::make_ncch_header_bytes;

        let mut ncch = make_ncch_header_bytes(0x0004000000030000);
        ncch[0x1A0..0x1A4].copy_from_slice(&0x007F_F000u32.to_le_bytes()); // exefsoffset (media units) = 0xFFE0_0000 bytes
        ncch[0x1A4..0x1A8].copy_from_slice(&0x10u32.to_le_bytes()); // exefssize

        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("short.ncch");
        std::fs::write(&in_path, &ncch).unwrap(); // only the 0x200 header
        let out_path = tmp.path().join("out.bin");

        let in_file = File::open(&in_path).await.unwrap();
        let mut reader = CiaReader::new(CiaReaderArgs {
            file: in_file,
            encrypted: false,
            path: in_path,
            key: [0u8; 16],
            cidx: 0,
            contentoff: 0,
            single_ncch: true,
            from_ncsd: false,
        });
        let mut out = File::create(&out_path).await.unwrap();

        let result = parse_ncch(
            &mut reader,
            &mut out,
            NcchOutput {
                out_base: 0,
                offs: 0,
                title_id: [0u8; 8],
                content_size: 0xFFFF_FFFF,
            },
            None,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await;
        assert!(result.is_err(), "gap past end of file must fail the read");
    }

    /// The pooled RomFS path must invert one continuous AES-CTR stream,
    /// regardless of how the section is split across worker chunks.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn write_romfs_section_matches_continuous_stream() {
        let key_y: u128 = 0x0123_4567_89AB_CDEF_0011_2233_4455_6677;
        let counter: [u8; 16] = [
            0xAA, 0xBB, 0xCC, 0xDD, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ];
        let size: u32 = 0x4000;

        let plaintext: Vec<u8> = (0..size)
            .map(|i| (i.wrapping_mul(31) % 251) as u8)
            .collect();
        let key = derive_ctr_key(key_x(0).unwrap(), key_y).unwrap();

        // Reference: encrypt the plaintext with one continuous keystream; the
        // decrypt must invert it back to the plaintext.
        let mut encrypted = plaintext.clone();
        Aes128Ctr::new_from_slices(&key, &counter)
            .unwrap()
            .apply_keystream(&mut encrypted);

        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("romfs.bin");
        std::fs::write(&in_path, &encrypted).unwrap();
        let out_path = tmp.path().join("out.bin");

        let in_file = File::open(&in_path).await.unwrap();
        let mut reader = CiaReader::new(CiaReaderArgs {
            file: in_file,
            encrypted: false,
            path: in_path.clone(),
            key: [0u8; 16],
            cidx: 0,
            contentoff: 0,
            single_ncch: true,
            from_ncsd: false,
        });
        reader.seek(0).await.unwrap();

        let mut out = File::create(&out_path).await.unwrap();
        {
            let mut writer = BufWriter::new(&mut out);
            let mut hasher: ContentHasher = None;
            write_romfs_section(
                &mut reader,
                &mut writer,
                size,
                RomfsCrypto {
                    ctr: &counter,
                    uses_extra_crypto: 0,
                    fixed_crypto: 0,
                    key_y,
                },
                &mut hasher,
                &NoProgress,
                &CancelToken::new(),
            )
            .await
            .unwrap();
            writer.flush().await.unwrap();
        }

        let mut decrypted = Vec::new();
        File::open(&out_path)
            .await
            .unwrap()
            .read_to_end(&mut decrypted)
            .await
            .unwrap();

        assert_eq!(
            decrypted, plaintext,
            "pooled RomFS decrypt must match plaintext"
        );
    }

    /// The outer CBC layer must decrypt continuously across RomFS read chunks.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn write_romfs_section_streams_titlekey_cbc_across_chunks() {
        let key_y: u128 = 0x0123_4567_89AB_CDEF_0011_2233_4455_6677;
        let counter: [u8; 16] = [
            0xAA, 0xBB, 0xCC, 0xDD, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ];
        let cidx: u16 = 0x0301;
        let size: u32 = (CHUNK_SIZE + 0x1000) as u32;

        let plaintext: Vec<u8> = (0..size)
            .map(|i| (i.wrapping_mul(31) % 251) as u8)
            .collect();
        let key = derive_ctr_key(key_x(0).unwrap(), key_y).unwrap();
        let mut inner_encrypted = plaintext.clone();
        Aes128Ctr::new_from_slices(&key, &counter)
            .unwrap()
            .apply_keystream(&mut inner_encrypted);
        let title_key = [0x5A; 16];
        let encrypted = cbc_encrypt(&title_key, &gen_iv(cidx), &inner_encrypted);

        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("romfs.bin");
        std::fs::write(&in_path, &encrypted).unwrap();
        let out_path = tmp.path().join("out.bin");

        let in_file = File::open(&in_path).await.unwrap();
        let mut reader = CiaReader::new(CiaReaderArgs {
            file: in_file,
            encrypted: true,
            path: in_path.clone(),
            key: title_key,
            cidx,
            contentoff: 0,
            single_ncch: false,
            from_ncsd: false,
        });
        reader.seek(0).await.unwrap();

        let mut out = File::create(&out_path).await.unwrap();
        {
            let mut writer = BufWriter::new(&mut out);
            let mut hasher: ContentHasher = None;
            write_romfs_section(
                &mut reader,
                &mut writer,
                size,
                RomfsCrypto {
                    ctr: &counter,
                    uses_extra_crypto: 0,
                    fixed_crypto: 0,
                    key_y,
                },
                &mut hasher,
                &NoProgress,
                &CancelToken::new(),
            )
            .await
            .unwrap();
            writer.flush().await.unwrap();
        }

        let mut decrypted = Vec::new();
        File::open(&out_path)
            .await
            .unwrap()
            .read_to_end(&mut decrypted)
            .await
            .unwrap();

        assert_eq!(decrypted, plaintext);
    }

    /// A TWL/DSiWare CIA (title id 0x00048...) must decrypt by stripping only
    /// the outer titlekey CBC layer: the content is a modcrypt SRL, not an NCCH,
    /// so the NCCH probe/gate and parse must be skipped. Drives the full assembly
    /// so the output is a real CIA with the TMD encrypted bit cleared.
    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_twl_dsiware_cia_strips_titlekey_layer() {
        use crate::nintendo::ctr::cia::decrypt_from_encrypted_cia;
        use crate::nintendo::ctr::constants::CTR_COMMON_KEYS_HEX;
        use crate::nintendo::ctr::models::cia::CiaFile;
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;
        use binrw::Endian;

        fn cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], plain: &[u8]) -> Vec<u8> {
            use block_padding::NoPadding;
            use cbc::cipher::{BlockModeEncrypt, KeyIvInit};
            let len = plain.len();
            let mut buf = plain.to_vec();
            buf.resize(len + 16, 0);
            cbc::Encryptor::<Aes128>::new_from_slices(key, iv)
                .unwrap()
                .encrypt_padded::<NoPadding>(&mut buf, len)
                .unwrap()
                .to_vec()
        }

        let title_id: u64 = 0x0004_8004_0000_0000;

        // Recover the plaintext title key the decrypt derives from the forged
        // ticket (0xFF stored key, common key index 1), then encrypt the fixture
        // content with it so the round-trip inverts back to plaintext.
        let mut tid = [0u8; 16];
        tid[..8].copy_from_slice(&title_id.to_be_bytes());
        let mut title_key = [0xFFu8; 16];
        cbc_decrypt(&CTR_COMMON_KEYS_HEX.unwrap()[1], &tid, &mut title_key).unwrap();

        let plaintexts: Vec<Vec<u8>> = (0..2u32)
            .map(|c| {
                (0..0x1000u32)
                    .map(|i| (i.wrapping_mul(31).wrapping_add(c * 7) % 251) as u8)
                    .collect()
            })
            .collect();

        let mut content_data = Vec::new();
        let mut records = Vec::new();
        for (cidx, plain) in plaintexts.iter().enumerate() {
            let ct = cbc_encrypt(&title_key, &gen_iv(cidx as u16), plain);
            records.push((cidx as u32, cidx as u16, ct.clone(), [0u8; 32]));
            content_data.extend_from_slice(&ct);
        }

        let (tmp, in_path) = synth_cia_with_content(title_id, records, content_data, true);
        let out_path = tmp.path().join("twl_dec.cia");

        let out = File::create(&out_path).await.unwrap();
        let mut writer = BufWriter::new(out);
        decrypt_from_encrypted_cia(
            &in_path,
            &mut writer,
            &SeedSource::default(),
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        writer.flush().await.unwrap();
        drop(writer);

        let out_bytes = std::fs::read(&out_path).unwrap();
        let parsed =
            CiaFile::read_options(&mut Cursor::new(&out_bytes), Endian::Little, ()).unwrap();

        assert_eq!(parsed.content_data, plaintexts.concat());

        for rec in &parsed.tmd.content_chunk_records {
            assert!(!rec.content_type.is_encrypted());
        }
    }

    #[test]
    fn extra_crypto_index_known_values() {
        assert_eq!(extra_crypto_index(0), 0);
        assert_eq!(extra_crypto_index(1), 1);
        assert_eq!(extra_crypto_index(10), 2);
        assert_eq!(extra_crypto_index(11), 3);
    }

    #[test]
    fn extra_crypto_index_unknown_defaults_to_zero() {
        assert_eq!(extra_crypto_index(2), 0);
        assert_eq!(extra_crypto_index(255), 0);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn scramblekey_deterministic() {
        let key_x: u128 = 0x1234_5678_9ABC_DEF0_1234_5678_9ABC_DEF0;
        let key_y: u128 = 0xFEDC_BA98_7654_3210_FEDC_BA98_7654_3210;
        let result1 = scramblekey(key_x, key_y).unwrap();
        let result2 = scramblekey(key_x, key_y).unwrap();
        assert_eq!(result1, result2);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn scramblekey_zero_inputs() {
        // ROL(ROL(0, 2) ^ 0 + C, 87) = ROL(C, 87)
        let result = scramblekey(0, 0).unwrap();
        let expected = key_scramble_c().unwrap().rotate_left(87);
        assert_eq!(result, expected);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn scramblekey_different_inputs_different_outputs() {
        let r1 = scramblekey(1, 0).unwrap();
        let r2 = scramblekey(0, 1).unwrap();
        assert_ne!(r1, r2);
    }

    /// The NCSD media id is stored little-endian, while the seed lookup keys
    /// titles by the big-endian id.
    #[tokio::test]
    async fn read_ncsd_title_id_returns_big_endian() {
        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("media-id.3ds");
        let mut image = vec![0u8; 0x200];
        image[0x108..0x110].copy_from_slice(&0x000400000C123456u64.to_le_bytes());
        std::fs::write(&in_path, &image).unwrap();
        let mut file = File::open(&in_path).await.unwrap();

        let title_id = read_ncsd_title_id(&mut file).await.unwrap();
        assert_eq!(title_id, 0x000400000C123456u64.to_be_bytes());
    }

    /// An encrypted seed fixture needs a seed, so the rewrite is checked on its
    /// own: fixed-key (0x01) and seed (0x20) go, NoCrypto is set, the rest stays.
    #[test]
    fn decrypted_flags7_clears_only_fixed_key_and_seed() {
        assert_eq!(decrypted_flags7(0x01 | 0x02 | 0x20 | 0x40), 0x46);
        assert_eq!(decrypted_flags7(0xFF), 0xDE);
        assert_eq!(decrypted_flags7(0x00), NCCH_FLAGS7_NOCRYPTO);
    }

    #[tokio::test]
    async fn copy_twl_content_rejects_truncated_content_larger_than_u32() {
        let tmp = tempfile::tempdir().unwrap();
        let in_path = tmp.path().join("short.srl");
        std::fs::write(&in_path, [0u8; 16]).unwrap();
        let mut reader = CiaReader::new(CiaReaderArgs {
            file: File::open(&in_path).await.unwrap(),
            encrypted: false,
            path: in_path,
            key: [0u8; 16],
            cidx: 0,
            contentoff: 0,
            single_ncch: false,
            from_ncsd: false,
        });
        let mut out = File::create(tmp.path().join("out.srl")).await.unwrap();
        let mut hasher = Sha256::new();

        let err = copy_twl_content(
            &mut reader,
            &mut out,
            0,
            0x1_0000_0000,
            &mut hasher,
            &NoProgress,
            &CancelToken::new(),
        )
        .await
        .unwrap_err();

        assert_eq!(
            err.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::UnexpectedEof,
        );
        assert_eq!(out.metadata().await.unwrap().len(), 0);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn derive_ctr_key_returns_16_bytes() {
        let key = derive_ctr_key(12345, 67890).unwrap();
        assert_eq!(key.len(), 16);
    }

    #[tokio::test]
    async fn seed_ncch_with_cancelled_token_stops_before_cdn_fetch() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_ncch_header_bytes};

        let tmp = tempfile::tempdir().unwrap();
        let mut ncch = make_ncch_header_bytes(SYNTH_CIA_TITLE_ID);
        ncch[NCCH_FLAGS_OFFSET + 7] = NCCH_FLAGS7_SEED_CRYPTO;
        let input = tmp.path().join("game.cxi");
        std::fs::write(&input, &ncch).unwrap();
        let empty_dir = tmp.path().join("empty");
        std::fs::create_dir(&empty_dir).unwrap();
        let seeds = SeedSource::new(&empty_dir, None).unwrap();
        let mut out = File::create(tmp.path().join("out.cxi")).await.unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();

        let err = parse_and_decrypt_ncch(&input, &mut out, &seeds, &NoProgress, &cancel)
            .await
            .expect_err("a pre-cancelled token must stop the seed path");

        assert!(
            Cancelled::in_chain(&err),
            "error chain must carry the cancelled variant"
        );
    }
}
