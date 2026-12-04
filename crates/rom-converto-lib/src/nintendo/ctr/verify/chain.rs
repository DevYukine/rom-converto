use crate::nintendo::ctr::constants::{
    CTR_MEDIA_UNIT_SIZE, CTR_NCSD_PARTITIONS, NCCH_MAGIC_OFFSET, NCSD_PARTITION_COUNT,
    NCSD_PARTITION_ENTRY_SIZE, NCSD_PARTITION_TABLE_OFFSET, NCSD_TITLE_ID_OFFSET,
};
use crate::nintendo::ctr::convert::retail_cert_chain;
use crate::nintendo::ctr::decrypt::util::{derive_title_key, gen_iv};
use crate::nintendo::ctr::error::NintendoCTRError;
use crate::nintendo::ctr::models::certificate::{Certificate, PublicKey};
use crate::nintendo::ctr::models::cia::{CIA_HEADER_SIZE, CiaFileWithoutContent, CiaHeader};
use crate::nintendo::ctr::models::ncch_header::NcchHeader;
use crate::nintendo::ctr::models::ticket::Ticket;
use crate::nintendo::ctr::util::{check_cancel, hash_cbc_stream, run_batch};
use crate::nintendo::ctr::verify::root_key::{ROOT_CA_EXPONENT, ROOT_CA_MODULUS};
use crate::nintendo::ctr::z3ds::models::Z3dsHeader;
use crate::util::{CancelToken, Cancelled, ProgressReporter};
use anyhow::{Context, Result};
use binrw::{BinRead, BinResult, BinWrite, Endian};
use rsa::BoxedUint;
use rsa::pkcs1v15::VerifyingKey;
use rsa::signature::Verifier;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read, SeekFrom};
use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

/// Options controlling a CIA or CCI/3DS verification run.
#[derive(Debug, Clone, Default)]
pub struct CtrVerifyOptions {
    pub verify_content_hashes: bool,
}

/// Alias kept for CIA-specific call sites; identical to [`CtrVerifyOptions`].
pub type CiaVerifyOptions = CtrVerifyOptions;

/// Result of verifying a CIA's certificate chain, signatures, and (if
/// requested) content hashes.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct CiaVerifyResult {
    pub legitimacy: CiaLegitimacy,
    pub ca_cert_valid: bool,
    pub tmd_signer_cert_valid: bool,
    pub ticket_signer_cert_valid: bool,
    pub tmd_signature_valid: bool,
    pub ticket_signature_valid: bool,
    pub content_hashes_valid: Option<bool>,
    pub title_id: String,
    pub console_id: u32,
    pub title_version: u16,
    pub details: Vec<String>,
    #[serde(default)]
    pub compressed: bool,
}

/// Classification of a CIA's ticket/TMD signer, derived from which
/// certificates and signatures validate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub enum CiaLegitimacy {
    Legit(CiaLegitimacySubType),
    Piratelegit,
    Standard(StandardSubType),
}

/// Distinguishes a Legit CIA signed by the eShop CA (`Global`) from one
/// signed by a personalized ticket (`Personalized`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub enum CiaLegitimacySubType {
    Global,
    Personalized,
}

/// Distinguishes a plain Standard CIA from one that is Standard only
/// because its content was decrypted (which necessarily rewrites the
/// per-chunk hashes, the info-record hashes, and the
/// content_info_records_hash in the header, invalidating Nintendo's
/// signature). Detected by the Encrypted flag being clear on every
/// content chunk record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub enum StandardSubType {
    Encrypted,
    Decrypted,
}

impl std::fmt::Display for CiaLegitimacy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CiaLegitimacy::Legit(CiaLegitimacySubType::Global) => write!(f, "Legit (Global)"),
            CiaLegitimacy::Legit(CiaLegitimacySubType::Personalized) => {
                write!(f, "Legit (Personalized)")
            }
            CiaLegitimacy::Piratelegit => write!(f, "Piratelegit"),
            CiaLegitimacy::Standard(StandardSubType::Encrypted) => write!(f, "Standard"),
            CiaLegitimacy::Standard(StandardSubType::Decrypted) => {
                write!(f, "Standard (Decrypted)")
            }
        }
    }
}

/// Verification result for one NCCH partition within an NCSD image.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct NcchPartitionResult {
    pub index: usize,
    pub name: String,
    pub title_id: String,
    pub product_code: String,
    pub encrypted: bool,
    pub ncch_magic_valid: bool,
    pub exheader_hash_valid: Option<bool>,
    pub logo_hash_valid: Option<bool>,
    pub exefs_hash_valid: Option<bool>,
    pub romfs_hash_valid: Option<bool>,
    pub details: Vec<String>,
}

/// Verification result for an NCSD (CCI/`.3ds`) cartridge image, covering
/// every partition.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub struct NcsdVerifyResult {
    pub ncsd_magic_valid: bool,
    pub title_id: String,
    pub partition_count: usize,
    pub partitions: Vec<NcchPartitionResult>,
    pub details: Vec<String>,
    #[serde(default)]
    pub compressed: bool,
}

/// Verification result for a CIA or CCI/3DS input, tagged by detected format.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "format")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "runner.ts"))]
pub enum CtrVerifyResult {
    Cia(CiaVerifyResult),
    Ncsd(NcsdVerifyResult),
}

impl CtrVerifyResult {
    /// Returns whether verification found no content-hash mismatch (CIA) or
    /// every NCCH magic and the NCSD magic are valid (CCI/3DS).
    pub fn ok(&self) -> bool {
        match self {
            // Legitimacy classification is informational; only an actual
            // content-hash mismatch counts as a verification failure.
            CtrVerifyResult::Cia(cia) => cia.content_hashes_valid != Some(false),
            CtrVerifyResult::Ncsd(ncsd) => {
                ncsd.ncsd_magic_valid && ncsd.partitions.iter().all(|p| p.ncch_magic_valid)
            }
        }
    }
}

/// Verify the CTR container at `input`, dispatching on its magic to
/// the CIA or NCSD check.
///
/// # Errors
/// Fails when the input cannot be read or parsed, the run is cancelled, or
/// content hashing needs the title key and the build embeds no keys
/// ([`NoEmbeddedKeys`](crate::util::embedded_keys::NoEmbeddedKeys)).
pub async fn verify_ctr(
    input: &Path,
    options: &CtrVerifyOptions,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<CtrVerifyResult> {
    check_cancel(cancel)?;
    let mut file = tokio::fs::File::open(input).await?;
    let file_size = file.metadata().await?.len();

    let mut probe = [0u8; 0x104];
    let probe_len = std::cmp::min(file_size, probe.len() as u64) as usize;
    file.read_exact(&mut probe[..probe_len]).await?;
    file.seek(SeekFrom::Start(0)).await?;

    if probe_len >= 4 && &probe[0..4] == b"Z3DS" {
        return verify_compressed(input, options, progress, cancel).await;
    }

    if probe_len >= 0x104 {
        let magic = &probe[0x100..0x104];
        if magic == b"NCSD" {
            let result = verify_ncsd_file(input, progress, cancel).await?;
            return Ok(CtrVerifyResult::Ncsd(result));
        }
        if magic == b"NCCH" {
            // Standalone NCCH gets reported as a single-partition NCSD result.
            let result = verify_standalone_ncch_file(input, progress, cancel).await?;
            return Ok(CtrVerifyResult::Ncsd(result));
        }
    }

    if probe_len >= 4 {
        let header_size = u32::from_le_bytes(probe[0..4].try_into()?);
        if header_size == CIA_HEADER_SIZE {
            let result = verify_cia(input, options, progress, cancel).await?;
            return Ok(CtrVerifyResult::Cia(result));
        }
    }

    Err(anyhow::anyhow!(
        "Unrecognized format: not a CIA, NCSD, NCCH, or Z3DS file"
    ))
}

async fn verify_compressed(
    input: &Path,
    options: &CtrVerifyOptions,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<CtrVerifyResult> {
    check_cancel(cancel)?;
    let mut file = tokio::fs::File::open(input).await?;

    let mut header_buf = vec![0u8; 0x20];
    file.read_exact(&mut header_buf).await?;
    let mut cursor = Cursor::new(&header_buf);
    let header = Z3dsHeader::read(&mut cursor).context("failed to parse Z3DS header")?;

    let payload_offset = header.header_size as u64 + header.metadata_size as u64;
    let compressed_size = header.compressed_size;
    drop(file);

    progress.start(header.uncompressed_size, "Decompressing for verification");

    // Stream the compressed payload from disk through the zstd decoder into
    // a temp file. Peak heap is BufReader (4 MB) + BufWriter (4 MB) + libzstd
    // working state, regardless of file size.
    //
    // The seek-table footer is a zstd skippable frame, which libzstd skips on
    // its own (covered by `zstd_streaming_skips_skippable_frame_natively`).
    let temp_dir = tempfile::tempdir()?;
    let ext = match &header.underlying_magic {
        b"CIA\0" => "cia",
        b"NCSD" => "3ds",
        b"NCCH" => "cxi",
        _ => "bin",
    };
    let temp_path = temp_dir.path().join(format!("verify_temp.{ext}"));
    let temp_path_for_blocking = temp_path.clone();
    let input_path = input.to_path_buf();
    let cancel_bg = cancel.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<()> {
        use std::io::{BufReader, BufWriter, Read as _, Seek as _};
        let mut in_file = std::fs::File::open(&input_path)?;
        in_file.seek(SeekFrom::Start(payload_offset))?;
        // Cap the read at the declared compressed payload size to avoid
        // feeding trailing garbage or another concatenated section into the
        // decoder.
        let limited = CancelReader {
            inner: in_file.take(compressed_size),
            cancel: cancel_bg,
        };
        let mut reader = BufReader::with_capacity(4 * 1024 * 1024, limited);
        let mut writer = BufWriter::with_capacity(
            4 * 1024 * 1024,
            std::fs::File::create(&temp_path_for_blocking)?,
        );
        zstd::stream::copy_decode(&mut reader, &mut writer)?;
        writer
            .into_inner()
            .map_err(|e| anyhow::anyhow!("failed to flush decompressed output: {e}"))?
            .sync_all()?;
        Ok(())
    })
    .await?;
    if cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    result?;
    progress.inc(header.uncompressed_size / 4);

    progress.finish();

    // temp_dir's Drop removes the file after this function returns.
    let mut result = Box::pin(verify_ctr(&temp_path, options, progress, cancel)).await?;
    match &mut result {
        CtrVerifyResult::Cia(c) => c.compressed = true,
        CtrVerifyResult::Ncsd(n) => n.compressed = true,
    }
    Ok(result)
}

/// Verify the signatures and content hashes of the CIA at `input`.
///
/// # Errors
/// Fails when the input cannot be read or parsed, the run is cancelled, or
/// the CIA has encrypted content to hash and the build embeds no keys
/// ([`NoEmbeddedKeys`](crate::util::embedded_keys::NoEmbeddedKeys)).
pub async fn verify_cia(
    input: &Path,
    options: &CtrVerifyOptions,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<CiaVerifyResult> {
    check_cancel(cancel)?;
    let mut file = tokio::fs::File::open(input).await?;
    let file_size = file.metadata().await?.len();
    progress.start(file_size, "Verifying CIA signatures");

    let (cia_without_content, content_start) = read_cia_preamble(&mut file, file_size).await?;
    check_cancel(cancel)?;

    let mut details = Vec::new();

    let title_id = format!("{:016X}", cia_without_content.tmd.header.title_id);
    let console_id = cia_without_content.ticket.ticket_data.console_id;
    let title_version = cia_without_content.tmd.header.title_version;

    details.push(format!("Title ID: {title_id}"));
    details.push(format!("Title Version: {title_version}"));
    details.push(format!(
        "Console ID: {console_id:#010X}{}",
        if console_id == 0 {
            " (global)"
        } else {
            " (personalized)"
        }
    ));
    details.push(format!(
        "Content Count: {}",
        cia_without_content.tmd.header.content_count
    ));

    progress.inc(file_size / 4);
    check_cancel(cancel)?;

    let SignatureChecks {
        ca_cert_valid,
        tmd_signer_cert_valid,
        ticket_signer_cert_valid,
        tmd_signature_valid,
        ticket_signature_valid,
    } = verify_signature_chain(
        &cia_without_content,
        &mut details,
        progress,
        file_size,
        cancel,
    )?;

    let content_hashes_valid = if options.verify_content_hashes {
        // A ticket this crate cannot key off leaves the contents unverifiable
        // rather than aborting: the hash check reports them as failures. A
        // keyless build cannot hash encrypted content at all, so that fails
        // the run instead of reporting a verdict nobody computed.
        let title_key_opt = match derive_title_key(&cia_without_content.ticket) {
            Ok(k) => Some(k),
            Err(NintendoCTRError::NoEmbeddedKeys(e))
                if cia_without_content
                    .tmd
                    .content_chunk_records
                    .iter()
                    .any(|r| r.content_type.is_encrypted()) =>
            {
                return Err(e.into());
            }
            Err(_) => None,
        };
        match verify_content_hashes_streaming(
            &mut file,
            content_start,
            file_size,
            &cia_without_content,
            title_key_opt.as_ref(),
            &mut details,
            cancel,
        )
        .await
        {
            Ok(valid) => Some(valid),
            Err(e) if cancel.is_cancelled() => return Err(e),
            Err(e) => {
                details.push(format!("Content hash verification failed: {e}"));
                Some(false)
            }
        }
    } else {
        None
    };

    progress.inc(file_size - (file_size / 4) * 3);
    progress.finish();

    // A CIA counts as "Decrypted" iff every content chunk has its
    // Encrypted flag cleared. That's how this crate's own decrypt path
    // (and other tools) marks the post-decrypt output.
    let is_decrypted = !cia_without_content.tmd.content_chunk_records.is_empty()
        && cia_without_content
            .tmd
            .content_chunk_records
            .iter()
            .all(|r| !r.content_type.is_encrypted());

    let legitimacy = classify(
        tmd_signature_valid,
        ticket_signature_valid,
        content_hashes_valid,
        console_id,
        is_decrypted,
    );

    details.push(format!("Classification: {legitimacy}"));

    Ok(CiaVerifyResult {
        legitimacy,
        ca_cert_valid,
        tmd_signer_cert_valid,
        ticket_signer_cert_valid,
        tmd_signature_valid,
        ticket_signature_valid,
        content_hashes_valid,
        title_id,
        console_id,
        title_version,
        details,
        compressed: false,
    })
}

async fn verify_ncsd_file(
    input: &Path,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<NcsdVerifyResult> {
    check_cancel(cancel)?;
    let mut file = tokio::fs::File::open(input).await?;
    let file_size = file.metadata().await?.len();
    progress.start(file_size, "Verifying NCSD integrity");

    let mut details = Vec::new();

    let mut magic_buf = [0u8; 4];
    file.seek(SeekFrom::Start(NCCH_MAGIC_OFFSET as u64)).await?;
    file.read_exact(&mut magic_buf).await?;
    let ncsd_magic_valid = magic_buf == *b"NCSD";
    details.push(format!(
        "NCSD magic: {}",
        if ncsd_magic_valid { "VALID" } else { "INVALID" }
    ));

    // NCSD title ID is stored little-endian.
    file.seek(SeekFrom::Start(NCSD_TITLE_ID_OFFSET)).await?;
    let mut tid_buf = [0u8; 8];
    file.read_exact(&mut tid_buf).await?;
    let title_id = format!("{:016X}", u64::from_le_bytes(tid_buf));
    details.push(format!("Title ID: {title_id}"));

    file.seek(SeekFrom::Start(NCSD_PARTITION_TABLE_OFFSET as u64))
        .await?;
    let mut table_buf = [0u8; NCSD_PARTITION_COUNT * NCSD_PARTITION_ENTRY_SIZE];
    file.read_exact(&mut table_buf).await?;

    let mut partitions = Vec::new();
    let mut partition_count = 0usize;

    for i in 0..NCSD_PARTITION_COUNT {
        check_cancel(cancel)?;
        let entry_offset = i * NCSD_PARTITION_ENTRY_SIZE;
        let offset_mu = u32::from_le_bytes(table_buf[entry_offset..entry_offset + 4].try_into()?);
        let size_mu = u32::from_le_bytes(table_buf[entry_offset + 4..entry_offset + 8].try_into()?);

        if offset_mu == 0 && size_mu == 0 {
            continue;
        }

        partition_count += 1;
        let part_offset = offset_mu as u64 * CTR_MEDIA_UNIT_SIZE as u64;
        let part_size = size_mu as u64 * CTR_MEDIA_UNIT_SIZE as u64;
        let name = CTR_NCSD_PARTITIONS.get(i).unwrap_or(&"Unknown").to_string();

        details.push(format!(
            "Partition {i} ({name}): offset=0x{part_offset:X}, size=0x{part_size:X}"
        ));

        let result = verify_ncch_partition_from_file(
            &mut file,
            part_offset,
            part_size,
            i,
            &name,
            file_size,
            cancel,
        )
        .await?;
        partitions.push(result);

        progress.inc(part_size);
    }

    progress.finish();

    details.push(format!("Partitions found: {partition_count}"));

    Ok(NcsdVerifyResult {
        ncsd_magic_valid,
        title_id,
        partition_count,
        partitions,
        details,
        compressed: false,
    })
}

async fn verify_standalone_ncch_file(
    input: &Path,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<NcsdVerifyResult> {
    check_cancel(cancel)?;
    let mut file = tokio::fs::File::open(input).await?;
    let file_size = file.metadata().await?.len();
    progress.start(file_size, "Verifying NCCH integrity");

    let result =
        verify_ncch_partition_from_file(&mut file, 0, file_size, 0, "Main", file_size, cancel)
            .await?;

    let title_id = result.title_id.clone();

    progress.finish();

    Ok(NcsdVerifyResult {
        ncsd_magic_valid: true,
        title_id,
        partition_count: 1,
        partitions: vec![result],
        details: vec!["Standalone NCCH file".to_string()],
        compressed: false,
    })
}

async fn verify_ncch_partition_from_file(
    file: &mut tokio::fs::File,
    offset: u64,
    _size: u64,
    index: usize,
    name: &str,
    file_size: u64,
    cancel: &CancelToken,
) -> Result<NcchPartitionResult> {
    check_cancel(cancel)?;
    let mut details = Vec::new();

    if offset + 512 > file_size {
        return Ok(NcchPartitionResult {
            index,
            name: name.to_string(),
            title_id: String::new(),
            product_code: String::new(),
            encrypted: false,
            ncch_magic_valid: false,
            exheader_hash_valid: None,
            logo_hash_valid: None,
            exefs_hash_valid: None,
            romfs_hash_valid: None,
            details: vec!["Partition data truncated".to_string()],
        });
    }

    file.seek(SeekFrom::Start(offset)).await?;
    let mut header_buf = [0u8; 512];
    file.read_exact(&mut header_buf).await?;
    let header = NcchHeader::read(&mut Cursor::new(&header_buf))?;

    let ncch_magic_valid = header.magic == *b"NCCH";
    details.push(format!(
        "NCCH magic: {}",
        if ncch_magic_valid { "VALID" } else { "INVALID" }
    ));

    let mut tid_bytes = header.titleid;
    tid_bytes.reverse();
    let title_id = hex::encode(tid_bytes);
    let product_code = String::from_utf8_lossy(&header.productcode)
        .trim_end_matches('\0')
        .to_string();
    let encrypted = header.is_encrypted();

    details.push(format!("Title ID: {title_id}"));
    details.push(format!("Product Code: {product_code}"));
    details.push(format!(
        "Encryption: {}",
        if encrypted { "Encrypted" } else { "Decrypted" }
    ));

    if encrypted {
        details.push("Hash verification skipped (content is encrypted)".to_string());
        return Ok(NcchPartitionResult {
            index,
            name: name.to_string(),
            title_id,
            product_code,
            encrypted,
            ncch_magic_valid,
            exheader_hash_valid: None,
            logo_hash_valid: None,
            exefs_hash_valid: None,
            romfs_hash_valid: None,
            details,
        });
    }

    let mu = CTR_MEDIA_UNIT_SIZE as u64;

    // ExHeader hash covers `exhdrsize` bytes starting at NCCH offset 0x200.
    let exheader_hash_valid = if header.exhdrsize > 0 {
        let exhdr_offset = offset + 0x200;
        let exhdr_size = header.exhdrsize as u64;
        match read_and_hash(file, exhdr_offset, exhdr_size, file_size, cancel).await? {
            Some(hash) => {
                let valid = hash == header.exhdrhash;
                details.push(format!(
                    "ExHeader hash: {}",
                    if valid { "OK" } else { "FAIL" }
                ));
                Some(valid)
            }
            None => {
                details.push("ExHeader hash: data truncated".to_string());
                Some(false)
            }
        }
    } else {
        None
    };

    let logo_hash_valid = if header.logosize > 0 {
        let logo_offset = offset + header.logooffset as u64 * mu;
        let logo_size = header.logosize as u64 * mu;
        match read_and_hash(file, logo_offset, logo_size, file_size, cancel).await? {
            Some(hash) => {
                let valid = hash == header.logohash;
                details.push(format!("Logo hash: {}", if valid { "OK" } else { "FAIL" }));
                Some(valid)
            }
            None => {
                details.push("Logo hash: data truncated".to_string());
                Some(false)
            }
        }
    } else {
        None
    };

    // ExeFS hash: first exefshashsize * mu bytes
    let exefs_hash_valid = if header.exefssize > 0 && header.exefshashsize > 0 {
        let exefs_offset = offset + header.exefsoffset as u64 * mu;
        let hash_size = header.exefshashsize as u64 * mu;
        match read_and_hash(file, exefs_offset, hash_size, file_size, cancel).await? {
            Some(hash) => {
                let valid = hash == header.exefshash;
                details.push(format!("ExeFS hash: {}", if valid { "OK" } else { "FAIL" }));
                Some(valid)
            }
            None => {
                details.push("ExeFS hash: data truncated".to_string());
                Some(false)
            }
        }
    } else {
        None
    };

    // RomFS hash: first romfshashsize * mu bytes
    let romfs_hash_valid = if header.romfssize > 0 && header.romfshashsize > 0 {
        let romfs_offset = offset + header.romfsoffset as u64 * mu;
        let hash_size = header.romfshashsize as u64 * mu;
        match read_and_hash(file, romfs_offset, hash_size, file_size, cancel).await? {
            Some(hash) => {
                let valid = hash == header.romfshash;
                details.push(format!("RomFS hash: {}", if valid { "OK" } else { "FAIL" }));
                Some(valid)
            }
            None => {
                details.push("RomFS hash: data truncated".to_string());
                Some(false)
            }
        }
    } else {
        None
    };

    Ok(NcchPartitionResult {
        index,
        name: name.to_string(),
        title_id,
        product_code,
        encrypted,
        ncch_magic_valid,
        exheader_hash_valid,
        logo_hash_valid,
        exefs_hash_valid,
        romfs_hash_valid,
        details,
    })
}

/// Read a section from file and compute SHA-256. Returns None if out of bounds.
async fn read_and_hash(
    file: &mut tokio::fs::File,
    offset: u64,
    size: u64,
    file_size: u64,
    cancel: &CancelToken,
) -> Result<Option<[u8; 32]>> {
    check_cancel(cancel)?;
    if offset + size > file_size || size == 0 {
        return Ok(None);
    }

    if file.seek(SeekFrom::Start(offset)).await.is_err() {
        return Ok(None);
    }

    // Read in chunks to avoid allocating huge buffers
    const CHUNK_SIZE: usize = 4 * 1024 * 1024;
    let mut hasher = Sha256::new();
    let mut remaining = size as usize;
    let mut buf = vec![0u8; remaining.min(CHUNK_SIZE)];

    while remaining > 0 {
        check_cancel(cancel)?;
        let to_read = remaining.min(CHUNK_SIZE);
        if file.read_exact(&mut buf[..to_read]).await.is_err() {
            return Ok(None);
        }
        hasher.update(&buf[..to_read]);
        remaining -= to_read;
    }

    let hash = hasher.finalize();
    Ok(Some(hash.into()))
}

fn classify(
    tmd_valid: bool,
    ticket_valid: bool,
    content_hashes: Option<bool>,
    console_id: u32,
    is_decrypted: bool,
) -> CiaLegitimacy {
    let standard_sub = if is_decrypted {
        StandardSubType::Decrypted
    } else {
        StandardSubType::Encrypted
    };
    if tmd_valid && ticket_valid {
        let sub = if console_id == 0 {
            CiaLegitimacySubType::Global
        } else {
            CiaLegitimacySubType::Personalized
        };
        CiaLegitimacy::Legit(sub)
    } else if tmd_valid && !ticket_valid {
        match content_hashes {
            Some(true) | None => CiaLegitimacy::Piratelegit,
            Some(false) => CiaLegitimacy::Standard(standard_sub),
        }
    } else {
        CiaLegitimacy::Standard(standard_sub)
    }
}

fn find_cert_by_name_prefix<'a>(certs: &'a [Certificate], prefix: &str) -> Option<&'a Certificate> {
    certs.iter().find(|c| {
        let name = String::from_utf8_lossy(&c.name);
        let name = name.trim_end_matches('\0');
        name.starts_with(prefix)
    })
}

fn extract_rsa_key(key: &PublicKey) -> Option<(&[u8], u32)> {
    match key {
        PublicKey::Rsa4096 {
            modulus,
            public_exponent,
            ..
        } => Some((modulus, *public_exponent)),
        PublicKey::Rsa2048 {
            modulus,
            public_exponent,
            ..
        } => Some((modulus, *public_exponent)),
        PublicKey::EllipticCurve { .. } => None,
    }
}

fn verify_rsa_signature(modulus: &[u8], exponent: u32, signature: &[u8], data: &[u8]) -> bool {
    let n = BoxedUint::from_be_slice_vartime(modulus);
    let e = BoxedUint::from(exponent);

    let public_key = match rsa::PublicKey::new(n, e) {
        Ok(k) => k,
        Err(_) => return false,
    };

    let verifying_key = VerifyingKey::<rsa::sha2::Sha256>::new(public_key);

    match rsa::pkcs1v15::Signature::try_from(signature) {
        Ok(sig) => verifying_key.verify(data, &sig).is_ok(),
        Err(_) => false,
    }
}

/// Reads and parses everything before the content section: the header, the
/// certificate chain, the ticket, and the TMD. Only [0..content_start] (a few
/// MB at most) is buffered; content bytes are streamed later. Returns the
/// parsed preamble and the content section's offset.
async fn read_cia_preamble(
    file: &mut tokio::fs::File,
    file_size: u64,
) -> Result<(CiaFileWithoutContent, u64)> {
    let mut header_buf = vec![0u8; CIA_HEADER_SIZE as usize];
    file.read_exact(&mut header_buf).await?;
    let cia_header =
        CiaHeader::read_le(&mut Cursor::new(&header_buf)).context("failed to parse CIA header")?;

    let content_start = cia_header.layout().content_start;
    if content_start > file_size {
        anyhow::bail!("CIA preamble exceeds file size (corrupt header)");
    }

    let mut preamble = vec![0u8; content_start as usize];
    preamble[..CIA_HEADER_SIZE as usize].copy_from_slice(&header_buf);
    file.seek(SeekFrom::Start(CIA_HEADER_SIZE as u64)).await?;
    file.read_exact(&mut preamble[CIA_HEADER_SIZE as usize..])
        .await?;

    let cia = CiaFileWithoutContent::read_options(&mut Cursor::new(&preamble), Endian::Little, ())
        .context("failed to parse CIA file")?;
    Ok((cia, content_start))
}

/// Results of the certificate-chain and signature checks, each already
/// folded together with the checks it depends on.
struct SignatureChecks {
    ca_cert_valid: bool,
    tmd_signer_cert_valid: bool,
    ticket_signer_cert_valid: bool,
    tmd_signature_valid: bool,
    ticket_signature_valid: bool,
}

/// Walks Root -> CA -> CP/XS and then checks the TMD and ticket signatures
/// against their signer certificates, appending a line per check to `details`.
fn verify_signature_chain(
    cia: &CiaFileWithoutContent,
    details: &mut Vec<String>,
    progress: &dyn ProgressReporter,
    file_size: u64,
    cancel: &CancelToken,
) -> Result<SignatureChecks> {
    let ca_cert = find_cert_by_name_prefix(&cia.cert_chain, "CA");
    let cp_cert = find_cert_by_name_prefix(&cia.cert_chain, "CP");
    let xs_cert = find_cert_by_name_prefix(&cia.cert_chain, "XS");

    let ca_cert_valid = if let Some(ca) = &ca_cert {
        let body = serialize_cert_body(ca)?;
        let valid = verify_rsa_signature(&ROOT_CA_MODULUS, ROOT_CA_EXPONENT, &ca.signature, &body);
        details.push(format!(
            "CA certificate (Root -> CA): {}",
            if valid { "VALID" } else { "INVALID" }
        ));
        valid
    } else {
        details.push("CA certificate: NOT FOUND".to_string());
        false
    };

    let tmd_signer_cert_valid = if let (Some(ca), Some(cp)) = (&ca_cert, &cp_cert) {
        if let Some((modulus, exponent)) = extract_rsa_key(&ca.public_key) {
            let body = serialize_cert_body(cp)?;
            let valid = verify_rsa_signature(modulus, exponent, &cp.signature, &body);
            details.push(format!(
                "TMD signer cert (CA -> CP): {}",
                if valid { "VALID" } else { "INVALID" }
            ));
            ca_cert_valid && valid
        } else {
            details.push("TMD signer cert: CA has unsupported key type".to_string());
            false
        }
    } else {
        details.push("TMD signer cert (CP): NOT FOUND".to_string());
        false
    };

    let ticket_signer_cert_valid = if let (Some(ca), Some(xs)) = (&ca_cert, &xs_cert) {
        if let Some((modulus, exponent)) = extract_rsa_key(&ca.public_key) {
            let body = serialize_cert_body(xs)?;
            let valid = verify_rsa_signature(modulus, exponent, &xs.signature, &body);
            details.push(format!(
                "Ticket signer cert (CA -> XS): {}",
                if valid { "VALID" } else { "INVALID" }
            ));
            ca_cert_valid && valid
        } else {
            details.push("Ticket signer cert: CA has unsupported key type".to_string());
            false
        }
    } else {
        details.push("Ticket signer cert (XS): NOT FOUND".to_string());
        false
    };

    progress.inc(file_size / 4);
    check_cancel(cancel)?;

    let tmd_signature_valid = if let Some(cp) = &cp_cert {
        if let Some((modulus, exponent)) = extract_rsa_key(&cp.public_key) {
            let body = serialize_tmd_body(&cia.tmd)?;
            let valid =
                verify_rsa_signature(modulus, exponent, &cia.tmd.signature_data.signature, &body);
            details.push(format!(
                "TMD signature: {}",
                if valid { "VALID" } else { "INVALID" }
            ));
            tmd_signer_cert_valid && valid
        } else {
            details.push("TMD signature: CP has unsupported key type".to_string());
            false
        }
    } else {
        details.push("TMD signature: CP cert not found".to_string());
        false
    };

    let ticket_signature_valid = if let Some(xs) = &xs_cert {
        if let Some((modulus, exponent)) = extract_rsa_key(&xs.public_key) {
            let body = serialize_ticket_body(&cia.ticket)?;
            let valid = verify_rsa_signature(
                modulus,
                exponent,
                &cia.ticket.signature_data.signature,
                &body,
            );
            details.push(format!(
                "Ticket signature: {}",
                if valid { "VALID" } else { "INVALID" }
            ));
            ticket_signer_cert_valid && valid
        } else {
            details.push("Ticket signature: XS has unsupported key type".to_string());
            false
        }
    } else {
        details.push("Ticket signature: XS cert not found".to_string());
        false
    };

    progress.inc(file_size / 4);
    check_cancel(cancel)?;

    Ok(SignatureChecks {
        ca_cert_valid,
        tmd_signer_cert_valid,
        ticket_signer_cert_valid,
        tmd_signature_valid,
        ticket_signature_valid,
    })
}

fn serialize_cert_body(cert: &Certificate) -> BinResult<Vec<u8>> {
    let mut buf = Vec::new();
    let mut cursor = Cursor::new(&mut buf);
    cert.issuer.write_options(&mut cursor, Endian::Big, ())?;
    cert.key_type.write_options(&mut cursor, Endian::Big, ())?;
    cert.name.write_options(&mut cursor, Endian::Big, ())?;
    cert.expiration_time
        .write_options(&mut cursor, Endian::Big, ())?;
    cert.public_key
        .write_options(&mut cursor, Endian::Big, ())?;
    Ok(buf)
}

fn serialize_tmd_body(
    tmd: &crate::nintendo::ctr::models::title_metadata::TitleMetadata,
) -> BinResult<Vec<u8>> {
    // The TMD signature only covers the header (through
    // content_info_records_hash). Info records are validated through
    // the header's content_info_records_hash, and chunk records are
    // validated through each info record's hash, a Merkle-style chain.
    let mut buf = Vec::new();
    let mut cursor = Cursor::new(&mut buf);
    tmd.header.write_options(&mut cursor, Endian::Big, ())?;
    Ok(buf)
}

fn serialize_ticket_body(ticket: &Ticket) -> BinResult<Vec<u8>> {
    let mut buf = Vec::new();
    let mut cursor = Cursor::new(&mut buf);
    ticket
        .ticket_data
        .write_options(&mut cursor, Endian::Big, ())?;
    Ok(buf)
}

/// Whether `ticket` carries a signature from the built-in retail XS
/// certificate. Certs shipped inside the ticket's own file are never used,
/// since a forger can append one.
pub(crate) fn ticket_signed_by_retail_xs(ticket: &Ticket) -> bool {
    let chain = retail_cert_chain();
    let Some((modulus, exponent)) = find_cert_by_name_prefix(&chain, "XS0000000c")
        .and_then(|xs| extract_rsa_key(&xs.public_key))
    else {
        return false;
    };
    serialize_ticket_body(ticket).is_ok_and(|body| {
        verify_rsa_signature(modulus, exponent, &ticket.signature_data.signature, &body)
    })
}

/// Streaming content hash verify: seeks the file to each content chunk's offset
/// and computes SHA-256 incrementally with a reusable 4 MB buffer instead of
/// loading the entire CIA into memory. For encrypted contents the bytes are
/// AES-CBC decrypted in-place before hashing, because the TMD stores hashes
/// over the decrypted data.
async fn verify_content_hashes_streaming(
    file: &mut tokio::fs::File,
    content_start: u64,
    file_size: u64,
    cia: &CiaFileWithoutContent,
    title_key: Option<&[u8; 16]>,
    details: &mut Vec<String>,
    cancel: &CancelToken,
) -> Result<bool> {
    const CHUNK_BUF: usize = 4 * 1024 * 1024;
    let mut buf = vec![0u8; CHUNK_BUF];
    let mut all_valid = true;
    let mut offset = content_start;
    let header = &cia.header;
    let tmd = &cia.tmd;

    // Contents whose TMD record carries the optional flag may be omitted
    // from the CIA; the header's content_index bitfield marks which ones
    // are actually present. Older CIAs from this tool never set any bits,
    // so an all-zero bitfield falls back to "every record is present".
    let any_bit_set = header.content_index.iter().any(|&b| b != 0);

    for record in &tmd.content_chunk_records {
        check_cancel(cancel)?;
        if any_bit_set && !header.has_content_index(record.content_index as usize) {
            details.push(format!(
                "Content {}: skipped (absent from CIA)",
                record.content_id
            ));
            continue;
        }
        let size = record.content_size;
        if offset + size > file_size {
            details.push(format!(
                "Content {}: data truncated (need {} bytes at {:#x}, file is {})",
                record.content_id, size, offset, file_size
            ));
            all_valid = false;
            break;
        }

        let encrypted = record.content_type.is_encrypted();
        if encrypted && title_key.is_none() {
            details.push(format!(
                "Content {}: skipped (encrypted content but title key unavailable)",
                record.content_id
            ));
            all_valid = false;
            offset += size;
            continue;
        }
        if encrypted && size % 16 != 0 {
            details.push(format!(
                "Content {}: encrypted size {} is not a multiple of 16",
                record.content_id, size
            ));
            all_valid = false;
            offset += size;
            continue;
        }

        file.seek(SeekFrom::Start(offset)).await?;
        let key = encrypted.then(|| title_key.expect("title_key checked above"));
        let hash = hash_cbc_stream(
            file,
            key,
            gen_iv(record.content_index),
            size,
            &mut buf,
            cancel,
        )
        .await?;

        if hash.as_slice() == record.hash.as_slice() {
            details.push(format!("Content {}: hash OK", record.content_id));
        } else {
            details.push(format!("Content {}: hash FAIL", record.content_id));
            all_valid = false;
        }

        offset += size;
    }

    // Verify content info records hash chain (operates on TMD, no file I/O).
    let mut info_buf = Vec::new();
    let mut info_cursor = Cursor::new(&mut info_buf);
    for record in &tmd.content_info_records {
        record.write_options(&mut info_cursor, Endian::Big, ())?;
    }
    let info_hash = Sha256::digest(&info_buf);

    if info_hash.as_slice() == tmd.header.content_info_records_hash.as_slice() {
        details.push("Content info records hash: OK".to_string());
    } else {
        details.push("Content info records hash: FAIL".to_string());
        all_valid = false;
    }

    Ok(all_valid)
}

/// Aggregate pass/fail counts from a batch verify run.
#[derive(Debug, Clone, Default)]
pub struct BatchVerifySummary {
    pub total: usize,
    pub ok: usize,
    pub failed: usize,
}

/// Extensions the CTR batch verify opens (`.cia`, `.3ds`, `.cci`, `.cxi`,
/// and their zstd-compressed twins).
pub const VERIFY_EXTS: &[&str] = &["cia", "3ds", "cci", "cxi", "zcia", "zcci", "zcxi"];

/// Verify every CTR container under `input_dir` and tally the results.
pub async fn verify_ctr_batch(
    input_dir: &Path,
    options: &CtrVerifyOptions,
    progress: &dyn ProgressReporter,
    total_progress: &dyn ProgressReporter,
    max_depth: Option<usize>,
    cancel: &CancelToken,
) -> Result<BatchVerifySummary> {
    let mut summary = BatchVerifySummary::default();

    run_batch(
        input_dir,
        VERIFY_EXTS,
        true,
        ("Verifying", "verify"),
        max_depth,
        total_progress,
        cancel,
        async |path| {
            summary.total += 1;
            let display_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("<unnamed>");
            let walked = path.to_path_buf();
            let token = cancel.clone();
            let resolved = match tokio::task::spawn_blocking(move || {
                crate::util::resolve_input(&walked, VERIFY_EXTS, &token)
            })
            .await
            {
                Ok(Ok(resolved)) => resolved,
                Ok(Err(err)) => {
                    if cancel.is_cancelled() {
                        return Err(err);
                    }
                    summary.failed += 1;
                    log::warn!("[FAIL] {display_name} - {err:#}");
                    return Ok(());
                }
                Err(err) => return Err(err.into()),
            };

            match verify_ctr(resolved.path(), options, progress, cancel).await {
                Ok(result) => {
                    let tag = if result.ok() { "[OK]" } else { "[FAIL]" };
                    if result.ok() {
                        summary.ok += 1;
                    } else {
                        summary.failed += 1;
                    }
                    match &result {
                        CtrVerifyResult::Cia(cia) => {
                            log::info!("{tag} {display_name} - CIA / {}", cia.legitimacy);
                        }
                        CtrVerifyResult::Ncsd(ncsd) => {
                            log::info!(
                                "{tag} {display_name} - NCSD / {} partitions / Title ID {}",
                                ncsd.partition_count,
                                ncsd.title_id
                            );
                        }
                    }
                    Ok(())
                }
                Err(err) => {
                    if cancel.is_cancelled() {
                        return Err(err);
                    }
                    summary.failed += 1;
                    log::warn!("[FAIL] {display_name} - {err}");
                    Ok(())
                }
            }
        },
    )
    .await?;

    Ok(summary)
}

struct CancelReader<R> {
    inner: R,
    cancel: CancelToken,
}

impl<R: Read> Read for CancelReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                Cancelled,
            ));
        }
        self.inner.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, TestProgress, synth_cia};
    use std::io::Write as _;

    #[test]
    fn ticket_signed_by_retail_xs_rejects_an_unsigned_ticket() {
        let ticket = crate::nintendo::ctr::test_fixtures::make_ticket(SYNTH_CIA_TITLE_ID);
        assert!(!ticket_signed_by_retail_xs(&ticket));
    }

    #[test]
    fn verify_rsa_signature_accepts_the_retail_chain_and_rejects_a_tampered_body() {
        let chain = retail_cert_chain();
        let ca = find_cert_by_name_prefix(&chain, "CA").unwrap();
        let ca_body = serialize_cert_body(ca).unwrap();
        assert!(verify_rsa_signature(
            &ROOT_CA_MODULUS,
            ROOT_CA_EXPONENT,
            &ca.signature,
            &ca_body
        ));

        let (modulus, exponent) = extract_rsa_key(&ca.public_key).unwrap();
        for prefix in ["XS", "CP"] {
            let cert = find_cert_by_name_prefix(&chain, prefix).unwrap();
            let mut body = serialize_cert_body(cert).unwrap();
            assert!(verify_rsa_signature(
                modulus,
                exponent,
                &cert.signature,
                &body
            ));
            body[0] ^= 1;
            assert!(!verify_rsa_signature(
                modulus,
                exponent,
                &cert.signature,
                &body
            ));
        }
    }

    #[test]
    fn verify_rsa_signature_rejects_malformed_keys_and_signatures() {
        let chain = retail_cert_chain();
        let ca = find_cert_by_name_prefix(&chain, "CA").unwrap();
        let xs = find_cert_by_name_prefix(&chain, "XS").unwrap();
        let (modulus, exponent) = extract_rsa_key(&ca.public_key).unwrap();
        let body = serialize_cert_body(xs).unwrap();
        let sig = xs.signature.as_slice();
        assert!(verify_rsa_signature(modulus, exponent, sig, &body));

        let long_sig = [sig, sig].concat();
        let all_ff_sig = vec![0xFF; sig.len()];
        let mut top_byte_zero = modulus.to_vec();
        top_byte_zero[0] = 0;
        let zero_modulus = vec![0; modulus.len()];
        let mut even_modulus = modulus.to_vec();
        *even_modulus.last_mut().unwrap() &= !1;

        let cases: [(&str, &[u8], u32, &[u8]); 10] = [
            ("empty signature", modulus, exponent, &[]),
            ("short signature", modulus, exponent, &sig[..0x3C]),
            ("long signature", modulus, exponent, &long_sig),
            (
                "signature above the modulus",
                modulus,
                exponent,
                &all_ff_sig,
            ),
            ("signature equal to the modulus", modulus, exponent, modulus),
            (
                "modulus with a zero top byte",
                &top_byte_zero,
                exponent,
                sig,
            ),
            ("all-zero modulus", &zero_modulus, exponent, sig),
            ("even modulus", &even_modulus, exponent, sig),
            ("exponent 0", modulus, 0, sig),
            ("exponent 1", modulus, 1, sig),
        ];
        for (case, modulus, exponent, signature) in cases {
            assert!(
                !verify_rsa_signature(modulus, exponent, signature, &body),
                "{case}"
            );
        }
    }

    #[test]
    fn verify_rsa_signature_accepts_a_valid_pkcs1v15_sha256_signature() {
        use rsa::signature::{SignatureEncoding, Signer};
        use rsa::traits::PublicKeyParts;

        // Synthetic 1024-bit test key.
        let p = BoxedUint::from_str_radix_vartime(
            "e9965a8402739f8b422b135dc03f3027871c38917a53ab54a2a67196148be4124ed4cd17ecb9ad026ce0c3fb1ceb751c945b06ca8f9a9e747911724c1d447e29",
            16,
        )
        .unwrap();
        let q = BoxedUint::from_str_radix_vartime(
            "c62f10b10cf96233d81ee949d1ff16bfea8aece3dbcc549418999087f9e0933e713b7d025cd225bc61dca8730dfa07d9bf7ae8eef3b277646e65fe120311db95",
            16,
        )
        .unwrap();
        let key = rsa::PrivateKey::from_p_q(p, q, BoxedUint::from(65537u32)).unwrap();
        let modulus = key.n_bytes();
        let data = b"signed certificate body";
        let signature = rsa::pkcs1v15::SigningKey::<rsa::sha2::Sha256>::new(key)
            .sign(data)
            .to_vec();

        assert!(verify_rsa_signature(&modulus, 65537, &signature, data));
        assert!(!verify_rsa_signature(
            &modulus,
            65537,
            &signature,
            b"tampered certificate body"
        ));
    }

    #[tokio::test]
    async fn verify_cia_streaming_parses_header_and_tmd() {
        let (_tmp, path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x2000);
        let progress = TestProgress::default();
        let result = verify_cia(
            &path,
            &CtrVerifyOptions {
                verify_content_hashes: false,
            },
            &progress,
            &CancelToken::new(),
        )
        .await
        .expect("verify should parse the synthetic CIA");

        assert_eq!(result.title_id, "0004000000030000");
        assert_eq!(result.title_version, 0x0100);
        assert_eq!(result.console_id, 0);
        // Content hash check wasn't requested.
        assert_eq!(result.content_hashes_valid, None);
        // Signatures are forged, all false, classification Standard.
        assert!(!result.tmd_signature_valid);
        assert!(!result.ticket_signature_valid);
        assert!(
            !result.compressed,
            "non-compressed verify must leave compressed = false"
        );
    }

    #[tokio::test]
    async fn verify_cia_streaming_validates_content_hash() {
        let (_tmp, path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x4000);
        let progress = TestProgress::default();
        let result = verify_cia(
            &path,
            &CtrVerifyOptions {
                verify_content_hashes: true,
            },
            &progress,
            &CancelToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(result.content_hashes_valid, Some(true));
    }

    #[tokio::test]
    async fn verify_compressed_streams_into_temp_without_full_buffer() {
        use crate::nintendo::ctr::z3ds::{compress_rom, decompress_rom};

        let (_tmp, cia_path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x3000);

        let zcia_path = cia_path.with_extension("zcia");
        let prog = crate::util::NoProgress;
        // The synthetic CIA's content is not a real NCCH, so the encryption
        // guard cannot read its crypto state; allow it through, this test only
        // exercises the streaming verify path.
        compress_rom(&cia_path, &zcia_path, None, true, &prog, CancelToken::new())
            .await
            .unwrap();

        // Sanity: round-trip the compressed file back and compare to original.
        let decompressed_path = cia_path.with_extension("roundtrip.cia");
        decompress_rom(&zcia_path, &decompressed_path, &prog, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(&cia_path).unwrap(),
            std::fs::read(&decompressed_path).unwrap(),
            "decompress of compressed synthetic CIA must round-trip"
        );

        // Verify the compressed path through the streaming temp-file pipeline.
        let result = verify_ctr(
            &zcia_path,
            &CtrVerifyOptions {
                verify_content_hashes: true,
            },
            &prog,
            &CancelToken::new(),
        )
        .await
        .unwrap();

        match result {
            CtrVerifyResult::Cia(cia) => {
                assert_eq!(cia.title_id, "0004000000030000");
                assert_eq!(cia.content_hashes_valid, Some(true));
                assert!(
                    cia.compressed,
                    "verify_compressed must set compressed = true"
                );
            }
            CtrVerifyResult::Ncsd(_) => panic!("expected Cia result"),
        }
    }

    #[tokio::test]
    async fn verify_content_hashes_streaming_skips_absent_content_with_cleared_bit() {
        use crate::nintendo::ctr::models::cia::CiaFile;
        use crate::nintendo::ctr::test_fixtures::{
            SYNTH_CIA_TITLE_ID, make_cert, make_ticket, make_tmd,
        };

        let content_of = |seed: u8| -> Vec<u8> {
            (0..0x200usize)
                .map(|i| seed.wrapping_add(i as u8))
                .collect()
        };
        let hash_of = |data: &[u8]| -> [u8; 32] {
            let mut h = Sha256::new();
            h.update(data);
            h.finalize().into()
        };
        let c0 = content_of(1);
        let c1 = content_of(2);
        let c2 = content_of(3);
        let (h0, h1, h2) = (hash_of(&c0), hash_of(&c1), hash_of(&c2));

        // Content index 1's TMD record is present, but its bytes are
        // omitted from the file (optional content, CDN didn't include it).
        let tmd = make_tmd(
            SYNTH_CIA_TITLE_ID,
            vec![
                (0, 0, c0.clone(), h0),
                (1, 1, c1.clone(), h1),
                (2, 2, c2.clone(), h2),
            ],
            false,
        );

        let cert_chain = vec![
            make_cert(b"CA00000003", 0xAA),
            make_cert(b"CP0000000b", 0xBB),
            make_cert(b"XS0000000c", 0xCC),
        ];
        let ticket = make_ticket(SYNTH_CIA_TITLE_ID);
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

        let mut content_data = Vec::new();
        content_data.extend_from_slice(&c0);
        content_data.extend_from_slice(&c2);

        let mut header = CiaHeader {
            header_size: CIA_HEADER_SIZE,
            cia_type: 0,
            version: 0,
            cert_chain_size: 0x0A00,
            ticket_size,
            tmd_size,
            meta_size: 0,
            content_size: content_data.len() as u64,
            content_index: vec![0x00; 0x2000],
        };
        header.set_content_index(0);
        header.set_content_index(2);
        // Content index 1 is intentionally left unset.

        let cia = CiaFile {
            header,
            cert_chain,
            ticket,
            tmd,
            content_data,
            meta_data: None,
        };

        let mut buf = Vec::new();
        cia.write_options(&mut Cursor::new(&mut buf), Endian::Little, ())
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("partial.cia");
        std::fs::write(&path, &buf).unwrap();

        let progress = TestProgress::default();
        let result = verify_cia(
            &path,
            &CtrVerifyOptions {
                verify_content_hashes: true,
            },
            &progress,
            &CancelToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(result.content_hashes_valid, Some(true));
        assert!(
            result
                .details
                .iter()
                .any(|s| s.contains("Content 1") && s.contains("skipped")),
            "expected a skipped-content detail for content 1, got: {:?}",
            result.details
        );
    }

    #[tokio::test]
    async fn verify_cia_streaming_detects_content_hash_mismatch() {
        let (_tmp, path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x4000);

        // This fixture puts the content at the tail of the file, so a byte near
        // the end is inside the content region.
        let len = std::fs::metadata(&path).unwrap().len();
        let corrupt_offset = len - 0x100; // inside the content region
        {
            use std::io::{Seek as _, SeekFrom};
            let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            f.seek(SeekFrom::Start(corrupt_offset)).unwrap();
            f.write_all(&[0xFFu8; 1]).unwrap();
        }

        let progress = TestProgress::default();
        let result = verify_cia(
            &path,
            &CtrVerifyOptions {
                verify_content_hashes: true,
            },
            &progress,
            &CancelToken::new(),
        )
        .await
        .unwrap();

        assert_eq!(result.content_hashes_valid, Some(false));
        assert!(
            result.details.iter().any(|s| s.contains("FAIL")),
            "details should report FAIL, got: {:?}",
            result.details
        );
    }

    #[cfg(not(feature = "embedded-keys"))]
    #[tokio::test]
    async fn keyless_content_hashes_of_encrypted_content_fail_with_no_embedded_keys() {
        use crate::nintendo::ctr::test_fixtures::synth_cia_with_content;
        use crate::util::embedded_keys::NoEmbeddedKeys;

        let content = vec![0x5Au8; 0x200];
        let hash: [u8; 32] = Sha256::digest(&content).into();
        let (_tmp, path) = synth_cia_with_content(
            SYNTH_CIA_TITLE_ID,
            vec![(0, 0, content.clone(), hash)],
            content,
            true,
        );

        let err = verify_ctr(
            &path,
            &CtrVerifyOptions {
                verify_content_hashes: true,
            },
            &TestProgress::default(),
            &CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert!(
            err.downcast_ref::<NoEmbeddedKeys>().is_some(),
            "error was {err:#}"
        );
    }

    #[cfg(not(feature = "embedded-keys"))]
    #[tokio::test]
    async fn keyless_content_hashes_of_unencrypted_content_still_verify() {
        let (_tmp, path, _) = synth_cia(SYNTH_CIA_TITLE_ID, 0x4000);

        let result = verify_cia(
            &path,
            &CtrVerifyOptions {
                verify_content_hashes: true,
            },
            &TestProgress::default(),
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(result.content_hashes_valid, Some(true));
    }

    #[test]
    fn classify_both_signatures_valid_console_zero_is_legit_global() {
        assert_eq!(
            classify(true, true, None, 0, false),
            CiaLegitimacy::Legit(CiaLegitimacySubType::Global)
        );
    }

    #[test]
    fn classify_both_signatures_valid_console_nonzero_is_legit_personalized() {
        assert_eq!(
            classify(true, true, None, 0x1234, false),
            CiaLegitimacy::Legit(CiaLegitimacySubType::Personalized)
        );
    }

    #[test]
    fn classify_tmd_valid_ticket_forged_with_content_ok_is_piratelegit() {
        assert_eq!(
            classify(true, false, Some(true), 0, false),
            CiaLegitimacy::Piratelegit
        );
    }

    #[test]
    fn classify_tmd_valid_ticket_forged_with_content_unchecked_is_piratelegit() {
        assert_eq!(
            classify(true, false, None, 0, false),
            CiaLegitimacy::Piratelegit
        );
    }

    #[test]
    fn classify_tmd_valid_ticket_forged_with_content_bad_falls_to_standard() {
        assert_eq!(
            classify(true, false, Some(false), 0, false),
            CiaLegitimacy::Standard(StandardSubType::Encrypted)
        );
    }

    #[test]
    fn classify_no_signatures_decrypted_is_standard_decrypted() {
        assert_eq!(
            classify(false, false, None, 0, true),
            CiaLegitimacy::Standard(StandardSubType::Decrypted)
        );
    }

    fn ncch_partition(ncch_magic_valid: bool) -> NcchPartitionResult {
        NcchPartitionResult {
            index: 0,
            name: "Main".to_string(),
            title_id: String::new(),
            product_code: String::new(),
            encrypted: false,
            ncch_magic_valid,
            exheader_hash_valid: None,
            logo_hash_valid: None,
            exefs_hash_valid: None,
            romfs_hash_valid: None,
            details: Vec::new(),
        }
    }

    fn ncsd_result(ncsd_magic_valid: bool, partition_magic: &[bool]) -> CtrVerifyResult {
        CtrVerifyResult::Ncsd(NcsdVerifyResult {
            ncsd_magic_valid,
            title_id: String::new(),
            partition_count: partition_magic.len(),
            partitions: partition_magic.iter().map(|m| ncch_partition(*m)).collect(),
            details: Vec::new(),
            compressed: false,
        })
    }

    fn cia_result(content_hashes_valid: Option<bool>) -> CtrVerifyResult {
        CtrVerifyResult::Cia(CiaVerifyResult {
            legitimacy: CiaLegitimacy::Standard(StandardSubType::Encrypted),
            ca_cert_valid: false,
            tmd_signer_cert_valid: false,
            ticket_signer_cert_valid: false,
            tmd_signature_valid: false,
            ticket_signature_valid: false,
            content_hashes_valid,
            title_id: String::new(),
            console_id: 0,
            title_version: 0,
            details: Vec::new(),
            compressed: false,
        })
    }

    #[test]
    fn ok_ncsd_good_magic_and_partitions_passes() {
        assert!(ncsd_result(true, &[true, true]).ok());
    }

    #[test]
    fn ok_ncsd_bad_magic_fails() {
        assert!(!ncsd_result(false, &[true]).ok());
    }

    #[test]
    fn ok_ncsd_bad_partition_magic_fails() {
        assert!(!ncsd_result(true, &[true, false]).ok());
    }

    #[test]
    fn ok_cia_content_hashes_bad_fails() {
        assert!(!cia_result(Some(false)).ok());
    }

    #[test]
    fn ok_cia_content_hashes_good_passes() {
        assert!(cia_result(Some(true)).ok());
    }

    #[test]
    fn ok_cia_content_hashes_unchecked_passes() {
        assert!(cia_result(None).ok());
    }
}
