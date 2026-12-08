//! Format detection and top-level dispatch for the 3DS family: CDN-to-CIA
//! assembly, decryption, conversion between CIA and CCI, verification, and
//! the Z3DS compression pipeline.

use crate::nintendo::ctr::cia::{CiaWriteArgs, decrypt_from_encrypted_cia, write_cia};
use crate::nintendo::ctr::constants::{
    NCCH_MAGIC_OFFSET, TICKET_SIG_BODY_OFFSET, TICKET_TITLE_ID_OFFSET, TICKET_TITLE_KEY_OFFSET,
    TICKET_TITLE_VERSION_OFFSET,
};
use crate::nintendo::ctr::decrypt::cia::{parse_and_decrypt_ncch, parse_and_decrypt_ncsd};
use crate::nintendo::ctr::decrypt::util::{derive_title_key_from_ticket, gen_iv};
pub use crate::nintendo::ctr::encrypt::{derive_encrypted_path, encrypt_rom, encrypt_rom_batch};
use crate::nintendo::ctr::error::{NintendoCTRError, NintendoCTRResult};
use crate::nintendo::ctr::models::cia::CIA_HEADER_SIZE;
use crate::nintendo::ctr::models::ticket::Ticket;
use crate::nintendo::ctr::models::title_metadata::TitleMetadata;
use crate::nintendo::ctr::seed::SeedSource;
use crate::nintendo::ctr::title_key::error::TitleKeyError;
use crate::nintendo::ctr::title_key::generate_title_key;
use crate::nintendo::ctr::util::fs::{find_title_file, find_tmd_file};
use crate::nintendo::ctr::util::{check_cancel, hash_cbc_stream, mirrored_output, run_batch};
use crate::nintendo::ctr::verify::ticket_signed_by_retail_xs;
use crate::nintendo::ctr::z3ds::models::underlying_magic;
use crate::nintendo::ctr::z3ds::{compress_rom, derive_compressed_path};
use crate::util::{
    CancelToken, Cancelled, ConflictPolicy, ConflictResolution, ProgressReporter, resolve_conflict,
    scratch_output_file,
};
use anyhow::Result;
use binrw::BinRead;
use log::{debug, info, warn};
use std::io::{Cursor, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use tempfile::TempPath;
use tokio::fs;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufWriter};

/// Azahar bundle ROMs (`.bcia`/`.bcci`/`.bcxi`): plain tar files of CTR members.
pub mod bundle;
mod cia;
pub(crate) mod constants;
pub mod convert;
mod decrypt;
mod encrypt;
/// Error types for CTR (3DS) operations.
pub mod error;
pub mod exefs;
pub mod info;
/// Binary-format structs for CTR container and metadata layouts (CIA, NCCH,
/// NCSD, ticket, TMD, SMDH, certificates).
pub mod models;
pub mod seed;
#[cfg(test)]
pub(crate) mod test_fixtures;
/// Derives and encrypts 3DS title keys from a title ID.
pub mod title_key;
mod util;
pub mod verify;
/// Custom Z3DS compression container format and its (de)compression pipeline.
pub mod z3ds;

pub(crate) use util::fs::{
    check_metadata_size, is_ticket_file, pick_tmd_file, probe_cdn_title, read_tmd_title,
};

/// Options controlling a CDN-directory-to-CIA conversion.
#[derive(Debug, Clone)]
pub struct CdnToCiaOptions {
    pub cdn_dir: PathBuf,
    pub output: Option<PathBuf>,
    pub cleanup: bool,
    pub recursive: bool,
    pub ensure_ticket_exists: bool,
    pub decrypt: bool,
    pub compress: bool,
    pub output_dir: Option<PathBuf>,
    pub on_conflict: ConflictPolicy,
    /// Seeds for `decrypt`.
    pub seeds: SeedSource,
    /// TMD to use instead of searching `cdn_dir`. When set, `cdn_dir` is
    /// not searched for a ticket either: the ticket is `ticket_path`, or a
    /// forged one under `ensure_ticket_exists`.
    pub tmd_path: Option<PathBuf>,
    /// Ticket to use instead of searching `cdn_dir`.
    pub ticket_path: Option<PathBuf>,
    /// Forge a missing ticket into private scratch beside the output instead
    /// of writing `ticket.tik` into `cdn_dir`. Takes effect with
    /// `ensure_ticket_exists`.
    pub forge_ticket_in_scratch: bool,
}

/// Derives the output path for a decrypted ROM by inserting `.decrypted`
/// before the file extension.
pub fn derive_decrypted_path(input: &Path) -> PathBuf {
    crate::util::with_tag(input, "decrypted")
}

const DECRYPT_EXTS: &[&str] = &["cia", "3ds", "cci", "cxi"];

const FORGED_KEY_VERIFY_BUF: usize = 4 * 1024 * 1024;

/// Decrypt the CIA at `input` to `output`.
pub async fn decrypt_cia(
    input: &Path,
    output: &Path,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<()> {
    let (file, tmp) = scratch_output_file(output)?.into_parts();
    let out = File::from_std(file);
    let mut out = BufWriter::new(out);

    if let Err(err) = decrypt_from_encrypted_cia(input, &mut out, seeds, progress, &cancel).await {
        // A dropped tokio File keeps its handle open in the blocking task until
        // the in-flight write ends, and exFAT/FAT32 cannot delete an open file,
        // so wait for that write before the temp file is removed.
        let _ = out.get_mut().flush().await;
        return Err(err);
    }
    out.flush().await?;
    drop(out);
    crate::util::publish_temp(tmp, output, true)?;

    info!("Decrypted CIA file");

    Ok(())
}

/// Decrypt the NCSD or NCCH ROM at `input` to `output`.
pub async fn decrypt_rom(
    input: &Path,
    output: &Path,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<()> {
    let file_size = tokio::fs::metadata(input).await?.len();
    progress.start(file_size, "Decrypting");

    let mut file = File::open(input).await?;

    // Read magic at offset 0x100 (shared by NCSD and NCCH)
    let mut magic_buf = [0u8; 4];
    file.seek(SeekFrom::Start(NCCH_MAGIC_OFFSET as u64)).await?;
    file.read_exact(&mut magic_buf).await?;
    drop(file);

    if magic_buf == underlying_magic::NCSD {
        info!("Detected NCSD format (.3ds/.cci)");
        decrypt_ncsd(input, output, seeds, progress, &cancel).await?;
    } else if magic_buf == underlying_magic::NCCH {
        info!("Detected standalone NCCH format (.cxi)");
        decrypt_ncch(input, output, seeds, progress, &cancel).await?;
    } else {
        // Try CIA: check if the u32 at offset 0 matches CIA_HEADER_SIZE
        let mut file = File::open(input).await?;
        let mut header_check = [0u8; 4];
        file.read_exact(&mut header_check).await?;
        drop(file);

        let header_size = u32::from_le_bytes(header_check);
        if header_size == CIA_HEADER_SIZE {
            info!("Detected CIA format");
            decrypt_cia(input, output, seeds, progress, cancel).await?;
        } else {
            return Err(anyhow::anyhow!(
                "unrecognized format: no NCSD/NCCH magic at 0x100 and not a CIA file"
            ));
        }
    }

    progress.finish();

    Ok(())
}

async fn decrypt_ncsd(
    input: &Path,
    output: &Path,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    // The verbatim copy carries the NCSD header, inter-partition gaps, and any
    // plain partitions; parse_and_decrypt_ncsd overwrites each NCCH partition
    // region in place, so the decrypt streams straight into the final temp
    // without per-partition scratch files.
    let (input_path, output_path, token) =
        (input.to_path_buf(), output.to_path_buf(), cancel.clone());
    let (_staging, tmp, out) = tokio::task::spawn_blocking(move || {
        copy_to_private_scratch(&input_path, &output_path, &token)
    })
    .await??;
    let mut out = File::from_std(out);
    if let Err(err) = parse_and_decrypt_ncsd(input, &mut out, None, seeds, progress, cancel).await {
        let _ = out.flush().await;
        return Err(err);
    }
    out.flush().await?;
    drop(out);
    crate::util::publish_temp(tmp, output, true)?;

    info!("Decrypted NCSD file");
    Ok(())
}

async fn decrypt_ncch(
    input: &Path,
    output: &Path,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: &CancelToken,
) -> Result<()> {
    let (file, tmp) = scratch_output_file(output)?.into_parts();
    let mut out = File::from_std(file);
    if let Err(err) = parse_and_decrypt_ncch(input, &mut out, seeds, progress, cancel).await {
        let _ = out.flush().await;
        return Err(err);
    }
    out.flush().await?;
    drop(out);
    crate::util::publish_temp(tmp, output, true)?;

    info!("Decrypted NCCH file");
    Ok(())
}

/// Write a ticket for the CDN content in `cdn_dir` to `output`.
pub async fn generate_ticket_from_cdn(
    cdn_dir: &Path,
    output: &Path,
    cancel: &CancelToken,
) -> Result<()> {
    generate_ticket_from_cdn_with_publish(cdn_dir, output, cancel, true).await
}

pub(crate) async fn generate_ticket_from_cdn_with_publish(
    cdn_dir: &Path,
    output: &Path,
    cancel: &CancelToken,
    overwrite: bool,
) -> Result<()> {
    check_cancel(cancel)?;
    let tmd_path = find_tmd_file(cdn_dir).await?;
    debug!("Found TMD file at {}", tmd_path.display());
    forge_ticket(&tmd_path, output, cancel, overwrite).await
}

/// Writes a ticket for the title of the TMD at `tmd_path` to `output`.
async fn forge_ticket(
    tmd_path: &Path,
    output: &Path,
    cancel: &CancelToken,
    overwrite: bool,
) -> Result<()> {
    let mut ticket_metadata_data = Cursor::new(fs::read(tmd_path).await?);
    check_cancel(cancel)?;
    let title_metadata = TitleMetadata::read(&mut ticket_metadata_data)?;

    let title_id_str = format!("{:016X}", title_metadata.header.title_id);

    let title_key = generate_title_key(&title_id_str, None)?;

    const CETK_STRING_TEMPLATE: &str = "00010004d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0d15ea5e0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000526f6f742d434130303030303030332d585330303030303030630000000000000000000000000000000000000000000000000000000000000000000000000000feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface010000eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee00000000000000000000000000dddddddddddddddd00001111000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000010014000000ac000000140001001400000000000000280000000100000084000000840003000000000000ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000010004919ebe464ad0f552cd1b72e7884910cf55a9f02e50789641d896683dc005bd0aea87079d8ac284c675065f74c8bf37c88044409502a022980bb8ad48383f6d28a79de39626ccb2b22a0f19e41032f094b39ff0133146dec8f6c1a9d55cd28d9e1c47b3d11f4f5426c2c780135a2775d3ca679bc7e834f0e0fb58e68860a71330fc95791793c8fba935a7a6908f229dee2a0ca6b9b23b12d495a6fe19d0d72648216878605a66538dbf376899905d3445fc5c727a0e13e0e2c8971c9cfa6c60678875732a4e75523d2f562f12aabd1573bf06c94054aefa81a71417af9a4a066d0ffc5ad64bab28b1ff60661f4437d49e1e0d9412eb4bcacf4cfd6a3408847982000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000526f6f742d43413030303030303033000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000158533030303030303063000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000137a0894ad505bb6c67e2e5bdd6a3bec43d910c772e9cc290da58588b77dcc11680bb3e29f4eabbb26e98c2601985c041bb14378e689181aad770568e928a2b98167ee3e10d072beef1fa22fa2aa3e13f11e1836a92a4281ef70aaf4e462998221c6fbb9bdd017e6ac590494e9cea9859ceb2d2a4c1766f2c33912c58f14a803e36fccdcccdc13fd7ae77c7a78d997e6acc35557e0d3e9eb64b43c92f4c50d67a602deb391b06661cd32880bd64912af1cbcb7162a06f02565d3b0ece4fcecddae8a4934db8ee67f3017986221155d131c6c3f09ab1945c206ac70c942b36f49a1183bcd78b6e4b47c6c5cac0f8d62f897c6953dd12f28b70c5b7df751819a9834652625000100010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000010003704138efbbbda16a987dd901326d1c9459484c88a2861b91a312587ae70ef6237ec50e1032dc39dde89a96a8e859d76a98a6e7e36a0cfe352ca893058234ff833fcb3b03811e9f0dc0d9a52f8045b4b2f9411b67a51c44b5ef8ce77bd6d56ba75734a1856de6d4bed6d3a242c7c8791b3422375e5c779abf072f7695efa0f75bcb83789fc30e3fe4cc8392207840638949c7f688565f649b74d63d8d58ffadda571e9554426b1318fc468983d4c8a5628b06b6fc5d507c13e7a18ac1511eb6d62ea5448f83501447a9afb3ecc2903c9dd52f922ac9acdbef58c6021848d96e208732d3d1d9d9ea440d91621c7a99db8843c59c1f2e2c7d9b577d512c166d6f7e1aad4a774a37447e78fe2021e14a95d112a068ada019f463c7a55685aabb6888b9246483d18b9c806f474918331782344a4b8531334b26303263d9d2eb4f4bb99602b352f6ae4046c69a5e7e8e4a18ef9bc0a2ded61310417012fd824cc116cfb7c4c1f7ec7177a17446cbde96f3edd88fcd052f0b888a45fdaf2b631354f40d16e5fa9c2c4eda98e798d15e6046dc5363f3096b2c607a9d8dd55b1502a6ac7d3cc8d8c575998e7d796910c804c495235057e91ecd2637c9c1845151ac6b9a0490ae3ec6f47740a0db0ba36d075956cee7354ea3e9a4f2720b26550c7d394324bc0cb7e9317d8a8661f42191ff10b08256ce3fd25b745e5194906b4d61cb4c2e000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000526f6f7400000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001434130303030303030330000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000007be8ef6cb279c9e2eee121c6eaf44ff639f88f078b4b77ed9f9560b0358281b50e55ab721115a177703c7a30fe3ae9ef1c60bc1d974676b23a68cc04b198525bc968f11de2db50e4d9e7f071e562dae2092233e9d363f61dd7c19ff3a4a91e8f6553d471dd7b84b9f1b8ce7335f0f5540563a1eab83963e09be901011f99546361287020e9cc0dab487f140d6626a1836d27111f2068de4772149151cf69c61ba60ef9d949a0f71f5499f2d39ad28c7005348293c431ffbd33f6bca60dc7195ea2bcc56d200baf6d06d09c41db8de9c720154ca4832b69c08c69cd3b073a0063602f462d338061a5ea6c915cd5623579c3eb64ce44ef586d14baaa8834019b3eebeed3790001000100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

    let mut bytes = hex::decode(CETK_STRING_TEMPLATE)?;
    check_cancel(cancel)?;

    let title_key_bytes = hex::decode(&title_key)?;
    let title_key_offset = (TICKET_SIG_BODY_OFFSET + TICKET_TITLE_KEY_OFFSET) as usize;
    bytes[title_key_offset..title_key_offset + title_key_bytes.len()]
        .copy_from_slice(&title_key_bytes);

    let title_id_offset = (TICKET_SIG_BODY_OFFSET + TICKET_TITLE_ID_OFFSET) as usize;
    bytes[title_id_offset..title_id_offset + 8]
        .copy_from_slice(&title_metadata.header.title_id.to_be_bytes());

    let title_version_offset = (TICKET_SIG_BODY_OFFSET + TICKET_TITLE_VERSION_OFFSET) as usize;
    bytes[title_version_offset..title_version_offset + 2]
        .copy_from_slice(&title_metadata.header.title_version.to_be_bytes());

    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    check_cancel(cancel)?;
    crate::util::publish_temp(file.into_temp_path(), output, overwrite)?;

    info!("Created ticket at {}", output.display());

    Ok(())
}

/// Build a CIA from a CDN content directory, or from every content
/// directory below it when `opts.recursive` is set.
pub async fn convert_cdn_to_cia(
    opts: CdnToCiaOptions,
    progress: &dyn ProgressReporter,
    total_progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<()> {
    if opts.recursive {
        let mut count: u64 = 0;
        let mut dirs = tokio::fs::read_dir(&opts.cdn_dir).await?;
        while let Ok(Some(entry)) = dirs.next_entry().await {
            if entry.path().is_dir() {
                count += 1;
            }
        }

        total_progress.start(count, &format!("Processing {count} directories"));

        if let Some(dir) = opts.output_dir.as_deref() {
            fs::create_dir_all(dir).await?;
        }

        let mut directories = tokio::fs::read_dir(&opts.cdn_dir).await?;

        while let Ok(Some(entry)) = directories.next_entry().await {
            if cancel.is_cancelled() {
                total_progress.finish();
                return Err(Cancelled.into());
            }

            debug!("Processing directory: {}", entry.path().display());

            if entry.path().is_file() {
                continue;
            }

            let child_dir = entry.path();
            let mut opts_clone = opts.clone();
            opts_clone.output = opts.output_dir.as_deref().and_then(|dir| {
                child_dir.file_name().map(|name| {
                    let derived =
                        child_dir.with_file_name(format!("{}.cia", name.to_string_lossy()));
                    crate::util::place_in_dir(&derived, Some(dir))
                })
            });
            opts_clone.cdn_dir = child_dir;

            if let Err(err) = convert_cdn_to_cia_single(opts_clone, progress, cancel.clone()).await
            {
                if err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::InvalidInput)
                {
                    total_progress.finish();
                    return Err(err);
                }
                warn!(
                    "Failed to convert CDN directory {}: {}",
                    entry.path().display(),
                    err
                );
            }

            total_progress.inc(1);
        }

        total_progress.finish();
        Ok(())
    } else {
        convert_cdn_to_cia_single(opts, progress, cancel).await
    }
}

async fn convert_cdn_to_cia_single(
    opts: CdnToCiaOptions,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<()> {
    let output = match opts.output {
        Some(path) => path,
        None => {
            let name = opts
                .cdn_dir
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| format!("{name}.cia"))
                .ok_or_else(|| anyhow::anyhow!("CDN directory path has no name"))?;

            let parent = opts.cdn_dir.parent().unwrap_or_else(|| Path::new("."));
            parent.join(name)
        }
    };

    let final_path = if opts.compress {
        derive_compressed_path(&output)
    } else {
        output.clone()
    };
    let cdn_dir = &opts.cdn_dir;
    if opts.cleanup && path_is_within(&final_path, cdn_dir)? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "output {} is inside CDN directory {}; cleanup would delete it",
                final_path.display(),
                cdn_dir.display()
            ),
        )
        .into());
    }
    let final_output = match resolve_conflict(&final_path, opts.on_conflict)? {
        ConflictResolution::Skip => {
            info!("Skipped, output exists: {}", final_path.display());
            return Ok(());
        }
        ConflictResolution::Write(resolved) => resolved,
    };

    let staging = private_temp_dir(&final_output)?;
    let found_ticket = match (&opts.ticket_path, &opts.tmd_path) {
        (Some(path), _) => Ok(path.clone()),
        (None, Some(_)) => Err(NintendoCTRError::NoTitleFileFound(cdn_dir.clone())),
        (None, None) => find_title_file(cdn_dir).await,
    };
    let (ticket_path, forged) = match found_ticket {
        Ok(path) => (path, false),
        Err(err) => {
            if !opts.ensure_ticket_exists {
                return Err(err.into());
            }
            check_cancel(&cancel)?;
            let path = if opts.forge_ticket_in_scratch {
                let path = staging.path().join("ticket.tik");
                let tmd_path = cdn_tmd_path(opts.tmd_path.as_deref(), cdn_dir).await?;
                forge_ticket(&tmd_path, &path, &cancel, true).await?;
                path
            } else {
                let desired = cdn_dir.join("ticket.tik");
                match resolve_conflict(&desired, opts.on_conflict)? {
                    ConflictResolution::Skip => desired,
                    ConflictResolution::Write(path) => {
                        forge_ticket(
                            &cdn_tmd_path(opts.tmd_path.as_deref(), cdn_dir).await?,
                            &path,
                            &cancel,
                            opts.on_conflict == ConflictPolicy::Overwrite,
                        )
                        .await?;
                        path
                    }
                }
            };
            debug!("Path for ticket file: {}", path.display());
            debug!("CDN Directory: {}", cdn_dir.display());
            (path, true)
        }
    };
    debug!("Found Ticket file at {}", ticket_path.display());

    let title_metadata_path = cdn_tmd_path(opts.tmd_path.as_deref(), cdn_dir).await?;
    debug!("Found TMD file at {}", title_metadata_path.display());

    let mut ticket_metadata_data = Cursor::new(fs::read(&title_metadata_path).await?);
    let title_metadata = TitleMetadata::read(&mut ticket_metadata_data)?;
    let title_id = title_metadata.header.title_id;

    let ticket_bytes = fs::read(&ticket_path).await?;
    let ticket = Ticket::read(&mut Cursor::new(&ticket_bytes))?;

    // A ticket left on disk by an earlier `generate-cdn-ticket` run carries the
    // same derived key as one forged here, so key it off the key itself rather
    // than off who wrote the file. Only a ticket forged this run is ours to delete.
    // A keyless build cannot derive the forged key, so it skips that check and
    // packs the ticket it was given, warning when Nintendo did not sign it.
    let derived_title_key = match generate_title_key(&format!("{title_id:016X}"), None) {
        Ok(key) => Some(hex::decode(key)?),
        Err(TitleKeyError::NoEmbeddedKeys(_)) => {
            if !ticket_signed_by_retail_xs(&ticket) {
                warn!(
                    "ticket is not signed by Nintendo and this build cannot check a forged title key"
                );
            }
            None
        }
        Err(e) => return Err(e.into()),
    };
    if derived_title_key.is_some_and(|key| ticket.ticket_data.title_key == key)
        && let Err(err) =
            verify_forged_title_key(cdn_dir, &title_metadata, &ticket_bytes, &cancel).await
    {
        if forged && let Err(remove_err) = fs::remove_file(&ticket_path).await {
            warn!(
                "Failed to remove forged ticket {}: {remove_err}",
                ticket_path.display()
            );
        }
        return Err(err);
    }

    debug!("Processing CIA conversion");

    let ticket_title_id = ticket.ticket_data.title_id;

    if ticket_title_id != title_id {
        warn!(
            "TICKET and TMD Title IDs do not match: TICKET=0x{ticket_title_id:016X}, TMD=0x{title_id:016X}"
        );
    }

    let (file, encrypted) = private_temp_file(staging.path(), ".cia")?.into_parts();
    let out = File::from_std(file);
    let mut out_buffered = BufWriter::new(out);
    if let Err(err) = write_cia(
        &mut out_buffered,
        CiaWriteArgs {
            path: cdn_dir,
            tmd_path: &title_metadata_path,
            tmd: title_metadata,
            tik_path: &ticket_path,
            tik: ticket,
            progress,
            cancel: &cancel,
        },
    )
    .await
    {
        drop(out_buffered);
        return Err(err);
    }
    out_buffered.flush().await?;
    drop(out_buffered);
    let decrypted = if opts.decrypt {
        let (file, decrypted) = private_temp_file(staging.path(), ".cia")?.into_parts();
        let mut out = BufWriter::new(File::from_std(file));
        decrypt_from_encrypted_cia(&encrypted, &mut out, &opts.seeds, progress, &cancel).await?;
        out.flush().await?;
        drop(out);
        Some(decrypted)
    } else {
        None
    };

    if opts.compress {
        let output = decrypted.as_deref().unwrap_or(&encrypted);
        let compressed = private_temp_file(staging.path(), ".zcia")?.into_temp_path();
        compress_rom(output, &compressed, None, false, progress, cancel).await?;
        publish_temp_path(compressed, &final_output, opts.on_conflict)?;
    } else {
        publish_temp_path(
            decrypted.unwrap_or(encrypted),
            &final_output,
            opts.on_conflict,
        )?;
        info!("Created CIA file {}", final_output.display());
    }

    if opts.cleanup {
        fs::remove_dir_all(cdn_dir).await?;

        debug!("Deleted CDN directory: {}", cdn_dir.display());
    }

    Ok(())
}

async fn cdn_tmd_path(explicit: Option<&Path>, cdn_dir: &Path) -> NintendoCTRResult<PathBuf> {
    match explicit {
        Some(path) => Ok(path.to_path_buf()),
        None => find_tmd_file(cdn_dir).await,
    }
}

/// A forged ticket carries a title key derived from the title id, which only
/// matches titles Nintendo keyed the same way. Left unchecked, a wrong
/// derivation yields a CIA that installs and then fails to decrypt on-console,
/// so decrypt the cheapest encrypted content and hash it against the TMD.
async fn verify_forged_title_key(
    cdn_dir: &Path,
    tmd: &TitleMetadata,
    ticket_bytes: &[u8],
    cancel: &CancelToken,
) -> Result<()> {
    let Some(record) = tmd
        .content_chunk_records
        .iter()
        .filter(|record| {
            record.content_type.is_encrypted()
                && record.content_size >= 16
                && record.content_size % 16 == 0
                && cdn_dir.join(format!("{:08x}", record.content_id)).is_file()
        })
        .min_by_key(|record| record.content_size)
    else {
        warn!(
            "no encrypted content to verify the forged title key against for 0x{:016X}",
            tmd.header.title_id
        );
        return Ok(());
    };

    let content_path = cdn_dir.join(format!("{:08x}", record.content_id));
    let actual_size = fs::metadata(&content_path).await?.len();
    if actual_size != record.content_size {
        anyhow::bail!(
            "content file {} size mismatch: TMD declares {} bytes but file is {} bytes",
            content_path.display(),
            record.content_size,
            actual_size,
        );
    }

    let title_key = derive_title_key_from_ticket(&mut Cursor::new(ticket_bytes), 0)?;
    let mut file = File::open(&content_path).await?;
    let mut buf = vec![0u8; FORGED_KEY_VERIFY_BUF.min(record.content_size as usize)];
    let hash = hash_cbc_stream(
        &mut file,
        Some(&title_key),
        gen_iv(record.content_index),
        record.content_size,
        &mut buf,
        cancel,
    )
    .await?;

    if hash.as_slice() != record.hash.as_slice() {
        return Err(NintendoCTRError::ForgedTicketKeyMismatch(tmd.header.title_id).into());
    }

    Ok(())
}

/// Decrypts the ROM at `input` and compresses it to the Z3DS file `output`.
/// Only an input whose probe reads as encrypted is decrypted; anything else
/// goes straight to `compress_rom`, which refuses or warns on its own (a
/// decrypted DSiWare CIA has no NCCH to probe, so it is not decrypted again).
/// The decrypted ROM goes through a temp file in a private
/// staging dir next to `output`, because CIA decrypt rewrites its header from
/// hashes of all decrypted content and NCSD decrypt overwrites partitions in
/// place, so its output cannot be streamed into the compressor's first frame.
/// With `allow_encrypted`, an input that fails to decrypt (no keys, or a
/// decrypt error other than a cancel) is compressed as it is with a warning
/// naming `unit`, the path the user sees, which differs from `input` when
/// that is a staged copy.
#[allow(clippy::too_many_arguments)]
pub async fn decrypt_and_compress_rom(
    input: &Path,
    unit: &Path,
    output: &Path,
    level: Option<i32>,
    allow_encrypted: bool,
    seeds: &SeedSource,
    progress: &dyn ProgressReporter,
    cancel: CancelToken,
) -> Result<()> {
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let encrypted = DECRYPT_EXTS.contains(&ext.as_str()) && {
        let mut probe = Vec::new();
        let read = async {
            File::open(input)
                .await?
                .take(z3ds::ENCRYPTION_PROBE_SIZE as u64)
                .read_to_end(&mut probe)
                .await
        }
        .await;
        read.is_ok()
            && matches!(
                z3ds::check_not_encrypted(&probe, &ext),
                Err(z3ds::error::Z3dsError::InputNotDecrypted)
            )
    };
    if !encrypted {
        return Ok(compress_rom(input, output, level, allow_encrypted, progress, cancel).await?);
    }

    let staging = private_temp_dir(output)?;
    // The input's own name keeps "Compressing <file>" in progress meaningful.
    let decrypted = staging.path().join(input.file_name().unwrap_or_default());
    if let Err(err) = decrypt_rom(input, &decrypted, seeds, progress, cancel.clone()).await {
        if !allow_encrypted || cancel.is_cancelled() || Cancelled::in_chain(&err) {
            return Err(err);
        }
        drop(staging);
        progress.warn(&format!(
            "{}: not decrypted, compressing it as it is: {err:#}",
            unit.display()
        ));
        return Ok(compress_rom(input, output, level, allow_encrypted, progress, cancel).await?);
    }
    check_cancel(&cancel)?;
    compress_rom(&decrypted, output, level, allow_encrypted, progress, cancel).await?;
    Ok(())
}

// Intermediates re-opened by path are staged in a private directory in the
// output's parent (same filesystem, so publishing stays a rename): 0700 on
// unix keeps other local users out where the volume enforces ownership (macOS
// mounts user volumes `noowners`, and Windows grants no equivalent), and the
// directory is removed when the guard drops, including on error.
pub(crate) fn private_temp_dir(output: &Path) -> std::io::Result<tempfile::TempDir> {
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut builder = tempfile::Builder::new();
    builder.prefix(".rom-converto-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(parent)
}

fn private_temp_file(dir: &Path, suffix: &str) -> std::io::Result<tempfile::NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".rom-converto-").suffix(suffix);
    // Published into the output's parent by rename, so the file must keep
    // the process's normal create mode (0666 & !umask), not a private 0600.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    builder.tempfile_in(dir)
}

/// Copies `input` into a private scratch next to `output` and opens it for
/// in-place rewriting. A reflink (APFS clonefile, Btrfs/XFS FICLONE, ReFS)
/// makes the copy instant where the filesystem supports it; anywhere else a
/// chunked copy observes `cancel` every 4 MiB, since a whole-ROM `fs::copy`
/// cannot be interrupted. The scratch is opened and chmodded without following
/// a symlink, so a link planted at the scratch name cannot redirect the
/// rewrite. The mode is derived from the input's, so
/// both copy paths end the same: owner read and write for the rewrite open
/// (a read-only input works), group and world at most read, no exec or
/// set-id bits. The guard removes the directory on drop, so publish the
/// returned path first.
pub(super) fn copy_to_private_scratch(
    input: &Path,
    output: &Path,
    cancel: &CancelToken,
) -> std::io::Result<(tempfile::TempDir, TempPath, std::fs::File)> {
    if cancel.is_cancelled() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            Cancelled,
        ));
    }
    let dir = private_temp_dir(output)?;
    let path = dir.path().join("rom.tmp");
    if reflink_copy::reflink(input, &path).is_err() {
        copy_cancellable(input, &path, cancel)?;
    }
    let mut permissions = std::fs::metadata(input)?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode((permissions.mode() & 0o644) | 0o600);
        // fchmod through a read-only fd: a read-only input's copy cannot be
        // opened for writing until its mode allows it.
        no_follow(std::fs::OpenOptions::new().read(true))
            .open(&path)?
            .set_permissions(permissions)?;
    }
    // Off unix this only clears the read-only attribute; the lint's concern
    // (a world-writable mode) is unix-only and handled above.
    #[cfg(not(unix))]
    {
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&path, permissions)?;
    }
    let file = no_follow(std::fs::OpenOptions::new().read(true).write(true)).open(&path)?;
    Ok((dir, TempPath::try_from_path(path)?, file))
}

fn no_follow(options: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    options
}

// `std::io::copy` takes copy_file_range on Linux (in-kernel, server-side on
// NFS) and goes through the BufWriter's buffer elsewhere, so memory stays at
// one chunk while cancel is checked between chunks.
fn copy_cancellable(input: &Path, dest: &Path, cancel: &CancelToken) -> std::io::Result<()> {
    const CHUNK: u64 = 4 * 1024 * 1024;
    let input = std::fs::File::open(input)?;
    let mut options = std::fs::OpenOptions::new();
    // Truncate, not create_new: a failed reflink's cleanup of `dest` is
    // best-effort. no_follow keeps a planted symlink from redirecting the write.
    no_follow(options.write(true).create(true).truncate(true));
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut dest = std::io::BufWriter::with_capacity(CHUNK as usize, options.open(dest)?);
    loop {
        if cancel.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                Cancelled,
            ));
        }
        if std::io::copy(&mut std::io::Read::take(&input, CHUNK), &mut dest)? == 0 {
            break;
        }
    }
    dest.flush()
}

fn publish_temp_path(path: TempPath, output: &Path, policy: ConflictPolicy) -> std::io::Result<()> {
    crate::util::publish_temp(path, output, policy == ConflictPolicy::Overwrite)
}

fn path_is_within(path: &Path, directory: &Path) -> std::io::Result<bool> {
    let directory = directory.canonicalize()?;
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut ancestor = absolute.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "output path has no parent",
        )
    })?;
    let mut tail = vec![
        absolute
            .file_name()
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "output path has no file name",
                )
            })?
            .to_os_string(),
    ];
    while !ancestor.exists() {
        if let Some(name) = ancestor.file_name() {
            tail.push(name.to_os_string());
        }
        ancestor = ancestor.parent().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "output path has no parent",
            )
        })?;
    }
    let mut path = ancestor.canonicalize()?;
    for component in tail.into_iter().rev() {
        if component == ".." {
            path.pop();
        } else if component != "." {
            path.push(component);
        }
    }
    Ok(path.starts_with(directory))
}

/// Decrypt every CIA, 3DS, CCI and CXI under `input_dir`.
pub async fn decrypt_rom_batch(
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
        DECRYPT_EXTS,
        false,
        ("Decrypting", "decrypt"),
        max_depth,
        total_progress,
        &cancel,
        async |path| {
            let output =
                mirrored_output(&derive_decrypted_path(path), input_dir, output_dir).await?;
            debug!("Decrypting {} -> {}", path.display(), output.display());
            decrypt_rom(path, &output, seeds, progress, cancel.clone()).await
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::ctr::models::cia::CiaFile;
    use crate::nintendo::ctr::test_fixtures::{
        append_be, make_cert, make_ticket, make_tmd, write_cdn_title,
    };
    use crate::util::NoProgress;
    use binrw::Endian;
    use sha2::{Digest, Sha256};
    use std::sync::Mutex;

    fn recursive_opts(root: PathBuf, on_conflict: ConflictPolicy) -> CdnToCiaOptions {
        CdnToCiaOptions {
            cdn_dir: root,
            output: None,
            cleanup: false,
            recursive: true,
            ensure_ticket_exists: false,
            decrypt: false,
            compress: false,
            output_dir: None,
            on_conflict,
            seeds: SeedSource::default(),
            tmd_path: None,
            ticket_path: None,
            forge_ticket_in_scratch: false,
        }
    }

    fn single_opts(cdn_dir: PathBuf, output: PathBuf) -> CdnToCiaOptions {
        CdnToCiaOptions {
            cdn_dir,
            output: Some(output),
            cleanup: false,
            recursive: false,
            ensure_ticket_exists: false,
            decrypt: false,
            compress: false,
            output_dir: None,
            on_conflict: ConflictPolicy::Error,
            seeds: SeedSource::default(),
            tmd_path: None,
            ticket_path: None,
            forge_ticket_in_scratch: false,
        }
    }

    /// The plaintext title key a forged ticket for `title_id` carries, i.e. what
    /// `derive_title_key_from_ticket` recovers from the generated ticket.
    #[cfg(feature = "embedded-keys")]
    fn derived_plain_title_key(title_id: u64) -> [u8; 16] {
        let key = crate::nintendo::ctr::title_key::generate_key(
            &format!("{title_id:016X}"),
            crate::nintendo::ctr::constants::CTR_DEFAULT_TITLE_KEY_PASSWORD.unwrap(),
        )
        .unwrap();
        hex::decode(key).unwrap().try_into().unwrap()
    }

    #[cfg(feature = "embedded-keys")]
    fn cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], plain: &[u8]) -> Vec<u8> {
        use aes::Aes128;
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

    fn parses_as_cia(path: &Path) -> bool {
        let bytes = std::fs::read(path).unwrap();
        CiaFile::read_options(&mut Cursor::new(&bytes), Endian::Little, ()).is_ok()
    }

    #[tokio::test]
    async fn cancelled_ticket_generation_preserves_existing_output() {
        let tmp = tempfile::tempdir().unwrap();
        let output = tmp.path().join("ticket.tik");
        std::fs::write(&output, b"existing").unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();

        let err = generate_ticket_from_cdn(tmp.path(), &output, &cancel)
            .await
            .unwrap_err();

        assert!(Cancelled::in_chain(&err));
        assert_eq!(std::fs::read(output).unwrap(), b"existing");
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn generated_ticket_preserves_title_key_containing_version_placeholder() {
        let title_id = 0x0004008C001A6B00u64;

        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path();
        let mut tmd = make_tmd(title_id, vec![], false);
        tmd.header.title_version = 0;
        let mut tmd_buf = Vec::new();
        append_be(&mut tmd_buf, &tmd);
        std::fs::write(cdn_dir.join("tmd"), &tmd_buf).unwrap();

        let output = cdn_dir.join("ticket.tik");
        generate_ticket_from_cdn(cdn_dir, &output, &CancelToken::new())
            .await
            .unwrap();
        let bytes = std::fs::read(&output).unwrap();

        let title_id_str = format!("{title_id:016X}");
        let expected_key = generate_title_key(&title_id_str, None).unwrap();
        let expected_key_bytes = hex::decode(&expected_key).unwrap();

        assert_eq!(&bytes[0x1BF..0x1CF], expected_key_bytes.as_slice());
        assert_eq!(&bytes[0x1DC..0x1E4], &title_id.to_be_bytes());
        assert_eq!(&bytes[0x1E6..0x1E8], &0u16.to_be_bytes());
    }

    #[tokio::test]
    async fn cdn_to_cia_recursive_converts_each_subfolder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let base = 0x0004000000030000u64;
        for (i, name) in ["title_a", "title_b", "title_c"].iter().enumerate() {
            write_cdn_title(&root.join(name), base + i as u64);
        }

        let opts = recursive_opts(root.to_path_buf(), ConflictPolicy::Error);
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        for name in ["title_a.cia", "title_b.cia", "title_c.cia"] {
            let out = root.join(name);
            assert!(out.exists(), "missing {}", out.display());
            assert!(parses_as_cia(&out), "{} is not a valid CIA", out.display());
        }
    }

    #[tokio::test]
    async fn cdn_to_cia_recursive_default_error_does_not_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_cdn_title(&root.join("title_a"), 0x0004000000030000);
        let existing = root.join("title_a.cia");
        std::fs::write(&existing, b"PREEXISTING").unwrap();

        let opts = recursive_opts(root.to_path_buf(), ConflictPolicy::Error);
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert_eq!(std::fs::read(&existing).unwrap(), b"PREEXISTING");
    }

    #[tokio::test]
    async fn cdn_to_cia_recursive_skip_keeps_existing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_cdn_title(&root.join("title_a"), 0x0004000000030000);
        let existing = root.join("title_a.cia");
        std::fs::write(&existing, b"PREEXISTING").unwrap();

        let opts = recursive_opts(root.to_path_buf(), ConflictPolicy::Skip);
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert_eq!(std::fs::read(&existing).unwrap(), b"PREEXISTING");
    }

    #[tokio::test]
    async fn cdn_to_cia_recursive_overwrite_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_cdn_title(&root.join("title_a"), 0x0004000000030000);
        let existing = root.join("title_a.cia");
        std::fs::write(&existing, b"PREEXISTING").unwrap();

        let opts = recursive_opts(root.to_path_buf(), ConflictPolicy::Overwrite);
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert_ne!(std::fs::read(&existing).unwrap(), b"PREEXISTING");
        assert!(parses_as_cia(&existing));
    }

    #[tokio::test]
    async fn cdn_to_cia_recursive_rename_writes_numbered_sibling() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_cdn_title(&root.join("title_a"), 0x0004000000030000);
        let existing = root.join("title_a.cia");
        std::fs::write(&existing, b"PREEXISTING").unwrap();

        let opts = recursive_opts(root.to_path_buf(), ConflictPolicy::Rename);
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert_eq!(std::fs::read(&existing).unwrap(), b"PREEXISTING");
        let renamed = root.join("title_a (1).cia");
        assert!(renamed.exists(), "missing {}", renamed.display());
        assert!(parses_as_cia(&renamed));
    }

    #[tokio::test]
    async fn cdn_to_cia_recursive_skips_non_cdn_subfolder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_cdn_title(&root.join("title_a"), 0x0004000000030000);
        write_cdn_title(&root.join("title_b"), 0x0004000000030001);
        let junk = root.join("not_cdn");
        std::fs::create_dir_all(&junk).unwrap();
        std::fs::write(junk.join("readme.txt"), b"x").unwrap();

        let opts = recursive_opts(root.to_path_buf(), ConflictPolicy::Error);
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert!(root.join("title_a.cia").exists());
        assert!(root.join("title_b.cia").exists());
        assert!(!root.join("not_cdn.cia").exists());
    }

    #[tokio::test]
    async fn cdn_to_cia_recursive_community_layout_variant() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("title_a");
        std::fs::create_dir_all(&dir).unwrap();

        let content: Vec<u8> = (0..0x400u32).map(|i| i as u8).collect();
        let mut hasher = Sha256::new();
        hasher.update(&content);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&hasher.finalize());
        std::fs::write(dir.join("00000000"), &content).unwrap();

        let tmd = make_tmd(
            0x0004000000030000,
            vec![(0, 0, content.clone(), hash)],
            false,
        );
        let mut tmd_buf = Vec::new();
        append_be(&mut tmd_buf, &tmd);
        append_be(&mut tmd_buf, &make_cert(b"CP0000000b", 0xBB));
        append_be(&mut tmd_buf, &make_cert(b"CA00000003", 0xAA));
        std::fs::write(dir.join("tmd.1029"), &tmd_buf).unwrap();

        let ticket = make_ticket(0x0004000000030000);
        let mut tik_buf = Vec::new();
        append_be(&mut tik_buf, &ticket);
        append_be(&mut tik_buf, &make_cert(b"XS0000000c", 0xCC));
        std::fs::write(dir.join("title.tik"), &tik_buf).unwrap();

        let opts = recursive_opts(root.to_path_buf(), ConflictPolicy::Error);
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        let out = root.join("title_a.cia");
        assert!(out.exists(), "missing {}", out.display());
        assert!(parses_as_cia(&out));
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_dsiware_with_ticket_flag_forges_ticket() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("dsiware");
        std::fs::create_dir_all(&cdn_dir).unwrap();

        let make_content = |seed: u8| -> (Vec<u8>, [u8; 32]) {
            let data: Vec<u8> = (0..0x400u32)
                .map(|i| (i as u8).wrapping_add(seed))
                .collect();
            let mut hasher = Sha256::new();
            hasher.update(&data);
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&hasher.finalize());
            (data, hash)
        };
        let (c0, h0) = make_content(0);
        let (c2, h2) = make_content(2);
        std::fs::write(cdn_dir.join("00000000"), &c0).unwrap();
        std::fs::write(cdn_dir.join("00000002"), &c2).unwrap();

        let title_id = 0x0004800400000000u64;
        let tmd = make_tmd(title_id, vec![(0, 0, c0, h0), (2, 1, c2, h2)], false);
        let mut tmd_buf = Vec::new();
        append_be(&mut tmd_buf, &tmd);
        append_be(&mut tmd_buf, &make_cert(b"CP0000000b", 0xBB));
        append_be(&mut tmd_buf, &make_cert(b"CA00000003", 0xAA));
        std::fs::write(cdn_dir.join("tmd.0"), &tmd_buf).unwrap();

        let output = tmp.path().join("dsiware.cia");
        let mut opts = single_opts(cdn_dir, output.clone());
        opts.ensure_ticket_exists = true;
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert!(output.exists(), "missing {}", output.display());
        assert!(parses_as_cia(&output));
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_forged_ticket_rejects_undecryptable_content() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("dsiware");
        std::fs::create_dir_all(&cdn_dir).unwrap();

        let content: Vec<u8> = (0..0x400u32).map(|i| i as u8).collect();
        let mut hasher = Sha256::new();
        hasher.update(&content);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&hasher.finalize());
        std::fs::write(cdn_dir.join("00000000"), &content).unwrap();

        let title_id = 0x0004800400000000u64;
        let tmd = make_tmd(title_id, vec![(0, 0, content, hash)], true);
        let mut tmd_buf = Vec::new();
        append_be(&mut tmd_buf, &tmd);
        append_be(&mut tmd_buf, &make_cert(b"CP0000000b", 0xBB));
        append_be(&mut tmd_buf, &make_cert(b"CA00000003", 0xAA));
        std::fs::write(cdn_dir.join("tmd"), &tmd_buf).unwrap();

        let output = tmp.path().join("dsiware.cia");
        let mut opts = single_opts(cdn_dir.clone(), output.clone());
        opts.ensure_ticket_exists = true;
        let err = convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .expect_err("derived title key does not decrypt the content");

        assert!(matches!(
            err.downcast_ref::<NintendoCTRError>(),
            Some(NintendoCTRError::ForgedTicketKeyMismatch(id)) if *id == title_id
        ));
        assert!(!output.exists(), "must not publish {}", output.display());
        assert!(
            !cdn_dir.join("ticket.tik").exists(),
            "forged ticket must be removed after verification failure"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_forged_ticket_accepts_content_encrypted_with_derived_key() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("dsiware");
        std::fs::create_dir_all(&cdn_dir).unwrap();

        let title_id = 0x0004800400000000u64;
        // Over one verify buffer, so the CBC chaining crosses a chunk boundary.
        let plain: Vec<u8> = (0..FORGED_KEY_VERIFY_BUF + 32)
            .map(|i| (i as u8).wrapping_mul(37))
            .collect();
        let mut hasher = Sha256::new();
        hasher.update(&plain);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&hasher.finalize());

        let encrypted = cbc_encrypt(&derived_plain_title_key(title_id), &gen_iv(0), &plain);
        std::fs::write(cdn_dir.join("00000000"), &encrypted).unwrap();

        let tmd = make_tmd(title_id, vec![(0, 0, plain, hash)], true);
        let mut tmd_buf = Vec::new();
        append_be(&mut tmd_buf, &tmd);
        append_be(&mut tmd_buf, &make_cert(b"CP0000000b", 0xBB));
        append_be(&mut tmd_buf, &make_cert(b"CA00000003", 0xAA));
        std::fs::write(cdn_dir.join("tmd"), &tmd_buf).unwrap();

        let output = tmp.path().join("dsiware.cia");
        let mut opts = single_opts(cdn_dir, output.clone());
        opts.ensure_ticket_exists = true;
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert!(output.exists(), "missing {}", output.display());
        assert!(parses_as_cia(&output));
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_preexisting_forged_ticket_is_verified_and_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("dsiware");
        std::fs::create_dir_all(&cdn_dir).unwrap();

        let content: Vec<u8> = (0..0x400u32).map(|i| i as u8).collect();
        let mut hasher = Sha256::new();
        hasher.update(&content);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&hasher.finalize());
        std::fs::write(cdn_dir.join("00000000"), &content).unwrap();

        let title_id = 0x0004800400000000u64;
        let tmd = make_tmd(title_id, vec![(0, 0, content, hash)], true);
        let mut tmd_buf = Vec::new();
        append_be(&mut tmd_buf, &tmd);
        append_be(&mut tmd_buf, &make_cert(b"CP0000000b", 0xBB));
        append_be(&mut tmd_buf, &make_cert(b"CA00000003", 0xAA));
        std::fs::write(cdn_dir.join("tmd"), &tmd_buf).unwrap();

        let ticket_path = cdn_dir.join("ticket.tik");
        generate_ticket_from_cdn(&cdn_dir, &ticket_path, &CancelToken::new())
            .await
            .unwrap();

        let output = tmp.path().join("dsiware.cia");
        let opts = single_opts(cdn_dir, output.clone());
        let err = convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .expect_err("a ticket left by generate-cdn-ticket must still be verified");

        assert!(matches!(
            err.downcast_ref::<NintendoCTRError>(),
            Some(NintendoCTRError::ForgedTicketKeyMismatch(id)) if *id == title_id
        ));
        assert!(!output.exists(), "must not publish {}", output.display());
        assert!(
            ticket_path.exists(),
            "a ticket this run did not forge must be left in place"
        );
    }

    #[tokio::test]
    async fn cdn_to_cia_without_ticket_or_flag_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("title");
        std::fs::create_dir_all(&cdn_dir).unwrap();

        let content: Vec<u8> = (0..0x400u32).map(|i| i as u8).collect();
        let mut hasher = Sha256::new();
        hasher.update(&content);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&hasher.finalize());
        std::fs::write(cdn_dir.join("00000000"), &content).unwrap();

        let tmd = make_tmd(0x0004000000030000, vec![(0, 0, content, hash)], false);
        let mut tmd_buf = Vec::new();
        append_be(&mut tmd_buf, &tmd);
        std::fs::write(cdn_dir.join("tmd"), &tmd_buf).unwrap();

        let output = tmp.path().join("title.cia");
        let opts = single_opts(cdn_dir, output);
        let err = convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .expect_err("non-DSiWare without a ticket must not forge one");

        assert!(matches!(
            err.downcast_ref::<NintendoCTRError>(),
            Some(NintendoCTRError::NoTitleFileFound(_))
        ));
    }

    #[tokio::test]
    async fn cdn_to_cia_with_explicit_tmd_does_not_search_subfolders_for_a_ticket() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("title");
        write_cdn_title(&cdn_dir, 0x0004000000030000);
        write_cdn_title(&cdn_dir.join("Update"), 0x0004000E00030000);
        std::fs::remove_file(cdn_dir.join("cetk")).unwrap();
        let title = probe_cdn_title(&cdn_dir).unwrap().expect("a CDN title");

        let output = tmp.path().join("title.cia");
        let mut opts = single_opts(cdn_dir.clone(), output.clone());
        opts.tmd_path = Some(title.tmd_path);
        opts.ticket_path = title.ticket_path;
        let err = convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .expect_err("the update's ticket must not be picked up");
        assert!(matches!(
            err.downcast_ref::<NintendoCTRError>(),
            Some(NintendoCTRError::NoTitleFileFound(_))
        ));

        let mut opts = single_opts(cdn_dir.clone(), output.clone());
        opts.tmd_path = Some(cdn_dir.join("tmd"));
        opts.ticket_path = Some(cdn_dir.join("Update").join("cetk"));
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert!(parses_as_cia(&output));
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn cdn_to_cia_forges_a_missing_ticket_in_scratch_and_leaves_the_folder_alone() {
        use crate::nintendo::ctr::test_fixtures::write_encrypted_cdn_title;

        fn snapshot(dir: &Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
            let mut files: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    (entry.file_name(), std::fs::read(entry.path()).unwrap())
                })
                .collect();
            files.sort();
            files
        }

        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("Game");
        let title_id = 0x0004000000030000u64;
        write_encrypted_cdn_title(&cdn_dir, title_id, 0x0400, false);
        let before = snapshot(&cdn_dir);
        let title = probe_cdn_title(&cdn_dir).unwrap().expect("a CDN title");
        assert_eq!(title.ticket_path, None);

        let out_dir = tmp.path().join("out");
        std::fs::create_dir(&out_dir).unwrap();
        let output = out_dir.join("Game.cia");
        let mut opts = single_opts(cdn_dir.clone(), output.clone());
        opts.ensure_ticket_exists = true;
        opts.decrypt = true;
        opts.compress = true;
        opts.tmd_path = Some(title.tmd_path);
        opts.forge_ticket_in_scratch = true;
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert_eq!(snapshot(&cdn_dir), before);
        let produced: Vec<_> = std::fs::read_dir(&out_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(produced, ["Game.zcia"]);
    }

    #[tokio::test]
    async fn compressed_cdn_failure_preserves_existing_outputs() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("title");
        write_cdn_title(&cdn_dir, 0x0004000000030000);
        let cia = tmp.path().join("title.cia");
        let zcia = tmp.path().join("title.zcia");
        std::fs::write(&cia, b"PREEXISTING CIA").unwrap();
        std::fs::write(&zcia, b"PREEXISTING ZCIA").unwrap();

        let mut opts = single_opts(cdn_dir, cia.clone());
        opts.compress = true;
        opts.on_conflict = ConflictPolicy::Overwrite;
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .expect_err("fixture content has no decryptable NCCH");

        assert_eq!(std::fs::read(cia).unwrap(), b"PREEXISTING CIA");
        assert_eq!(std::fs::read(zcia).unwrap(), b"PREEXISTING ZCIA");
    }

    #[tokio::test]
    async fn decrypted_cdn_failure_preserves_existing_output() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("title");
        write_cdn_title(&cdn_dir, 0x0004000000030000);
        let output = tmp.path().join("title.cia");
        std::fs::write(&output, b"PREEXISTING CIA").unwrap();

        let mut opts = single_opts(cdn_dir, output.clone());
        opts.decrypt = true;
        opts.on_conflict = ConflictPolicy::Overwrite;
        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .expect_err("fixture content has no decryptable NCCH");

        assert_eq!(std::fs::read(output).unwrap(), b"PREEXISTING CIA");
    }

    #[tokio::test]
    async fn decrypted_cdn_cancel_preserves_existing_output() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("title");
        write_cdn_title(&cdn_dir, 0x0004000000030000);
        let output = tmp.path().join("title.cia");
        std::fs::write(&output, b"PREEXISTING CIA").unwrap();
        let mut opts = single_opts(cdn_dir, output.clone());
        opts.decrypt = true;
        opts.on_conflict = ConflictPolicy::Overwrite;
        let cancel = CancelToken::new();
        cancel.cancel();

        convert_cdn_to_cia(opts, &NoProgress, &NoProgress, cancel)
            .await
            .expect_err("a pre-cancelled conversion must abort");

        assert_eq!(std::fs::read(output).unwrap(), b"PREEXISTING CIA");
    }

    #[test]
    fn final_publish_only_clobbers_for_overwrite_policy() {
        let tmp = tempfile::tempdir().unwrap();
        for policy in [
            ConflictPolicy::Error,
            ConflictPolicy::Skip,
            ConflictPolicy::Rename,
            ConflictPolicy::OverwriteInvalid,
        ] {
            let output = tmp.path().join(format!("{policy:?}.cia"));
            let staging = private_temp_dir(&output).unwrap();
            let (mut file, staged) = private_temp_file(staging.path(), ".cia")
                .unwrap()
                .into_parts();
            file.write_all(b"NEW").unwrap();
            drop(file);
            std::fs::write(&output, b"RACER").unwrap();

            let err = publish_temp_path(staged, &output, policy).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(output).unwrap(), b"RACER");
        }

        let output = tmp.path().join("overwrite.cia");
        let staging = private_temp_dir(&output).unwrap();
        let (mut file, staged) = private_temp_file(staging.path(), ".cia")
            .unwrap()
            .into_parts();
        file.write_all(b"NEW").unwrap();
        drop(file);
        std::fs::write(&output, b"OLD").unwrap();
        publish_temp_path(staged, &output, ConflictPolicy::Overwrite).unwrap();
        assert_eq!(std::fs::read(output).unwrap(), b"NEW");
    }

    #[tokio::test]
    async fn cleanup_rejects_nested_output_before_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("title");
        write_cdn_title(&cdn_dir, 0x0004000000030000);
        let output = cdn_dir.join("nested").join("out.cia");
        let mut opts = single_opts(cdn_dir.clone(), output.clone());
        opts.cleanup = true;

        let err = convert_cdn_to_cia(opts, &NoProgress, &NoProgress, CancelToken::new())
            .await
            .expect_err("cleanup must reject an output inside the source");

        assert!(err.chain().any(|cause| {
            cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(|err| err.kind() == std::io::ErrorKind::InvalidInput)
        }));
        assert!(cdn_dir.exists());
        assert!(!output.exists());
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_containment_does_not_follow_final_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let cdn_dir = tmp.path().join("title");
        let outside = tmp.path().join("outside.cia");
        std::fs::create_dir(&cdn_dir).unwrap();
        std::fs::write(&outside, b"OUTSIDE").unwrap();
        let output = cdn_dir.join("output.cia");
        std::os::unix::fs::symlink(&outside, &output).unwrap();

        assert!(path_is_within(&output, &cdn_dir).unwrap());
    }

    #[cfg(feature = "embedded-keys")]
    struct CancelAfter {
        token: CancelToken,
        remaining: std::sync::atomic::AtomicUsize,
    }

    #[cfg(feature = "embedded-keys")]
    impl CancelAfter {
        fn new(token: CancelToken, after: usize) -> Self {
            Self {
                token,
                remaining: std::sync::atomic::AtomicUsize::new(after),
            }
        }
    }

    #[cfg(feature = "embedded-keys")]
    impl ProgressReporter for CancelAfter {
        fn start(&self, _: u64, _: &str) {}
        fn inc(&self, _: u64) {
            use std::sync::atomic::Ordering;
            if self.remaining.fetch_sub(1, Ordering::SeqCst) == 1 {
                self.token.cancel();
            }
        }
        fn finish(&self) {}
    }

    #[cfg(feature = "embedded-keys")]
    fn ncch_scratch_present(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("ncch"))
    }

    fn rom_converto_staging_present(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".rom-converto-")
            })
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_cancel_before_start_leaves_no_output() {
        use crate::nintendo::ctr::test_fixtures::synth_encrypted_cia_multi_content;

        let (tmp, input, _) = synth_encrypted_cia_multi_content(&[0x0000_0000u32, 0x0000_0001u32]);
        let output = tmp.path().join("decrypted.cia");

        let token = CancelToken::new();
        token.cancel();
        let result = decrypt_rom(&input, &output, &SeedSource::default(), &NoProgress, token).await;

        let err = result.expect_err("a pre-cancelled token must abort the decrypt");
        assert!(
            Cancelled::in_chain(&err),
            "error chain must carry the cancelled variant"
        );
        assert!(!output.exists(), "no partial output");
        assert!(
            !rom_converto_staging_present(tmp.path()),
            "no .rom-converto-* staging left behind"
        );
        assert!(
            !ncch_scratch_present(tmp.path()),
            "no leftover .ncch scratch"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_leaves_only_final_output_no_scratch() {
        use crate::nintendo::ctr::test_fixtures::synth_encrypted_cia_multi_content;

        let dir = tempfile::tempdir().unwrap();
        let (src_tmp, input, _) =
            synth_encrypted_cia_multi_content(&[0x0000_0000u32, 0x0000_ABCDu32]);
        let input2 = dir.path().join("game.cia");
        std::fs::copy(&input, &input2).unwrap();
        drop(src_tmp);

        let output = dir.path().join("game.decrypted.cia");
        decrypt_rom(
            &input2,
            &output,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        assert!(output.exists(), "final output must exist");
        assert!(parses_as_cia(&output), "final output is a valid CIA");
        assert!(
            !ncch_scratch_present(dir.path()),
            "no .ncch scratch left behind"
        );

        let leftover_tmp = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"));
        assert!(!leftover_tmp, "no .tmp scratch left behind");

        let entries: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            entries.len(),
            2,
            "only the input and the final output remain: {entries:?}"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_cancel_after_completion_succeeds() {
        use crate::nintendo::ctr::test_fixtures::synth_encrypted_cia_multi_content;

        let (tmp, input, _) = synth_encrypted_cia_multi_content(&[0x0000_0000u32, 0x0000_0001u32]);
        let output = tmp.path().join("decrypted.cia");

        let token = CancelToken::new();
        decrypt_rom(
            &input,
            &output,
            &SeedSource::default(),
            &NoProgress,
            token.clone(),
        )
        .await
        .expect("decrypt must succeed with an uncancelled token");
        token.cancel();

        assert!(output.exists(), "output survives a post-completion cancel");
        assert!(parses_as_cia(&output), "decrypted output is a valid CIA");
        assert!(
            !rom_converto_staging_present(tmp.path()),
            "no .rom-converto-* staging left behind"
        );
        assert!(
            !ncch_scratch_present(tmp.path()),
            "no leftover .ncch scratch"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_force_overwrite_preexisting_survives_cancel() {
        use crate::nintendo::ctr::test_fixtures::synth_encrypted_cia_multi_content;

        let (tmp, input, _) = synth_encrypted_cia_multi_content(&[0x0000_0000u32, 0x0000_0001u32]);
        let output = tmp.path().join("decrypted.cia");
        let original = b"do not destroy me".to_vec();
        std::fs::write(&output, &original).unwrap();

        let token = CancelToken::new();
        token.cancel();
        let result = decrypt_rom(&input, &output, &SeedSource::default(), &NoProgress, token).await;

        let err = result.expect_err("a pre-cancelled token must abort the decrypt");
        assert!(Cancelled::in_chain(&err));
        assert_eq!(std::fs::read(&output).unwrap(), original);
        assert!(
            !rom_converto_staging_present(tmp.path()),
            "no .rom-converto-* staging left behind"
        );
    }

    #[tokio::test]
    async fn decrypt_batch_cancel_before_start_leaves_no_output() {
        use crate::nintendo::ctr::test_fixtures::synth_encrypted_cia_multi_content;

        let dir = tempfile::tempdir().unwrap();
        let (a_tmp, a_in, _) = synth_encrypted_cia_multi_content(&[0x0000_0000u32]);
        let (b_tmp, b_in, _) = synth_encrypted_cia_multi_content(&[0x0000_0001u32]);
        std::fs::copy(&a_in, dir.path().join("a.cia")).unwrap();
        std::fs::copy(&b_in, dir.path().join("b.cia")).unwrap();
        drop(a_tmp);
        drop(b_tmp);

        let token = CancelToken::new();
        token.cancel();
        let result = decrypt_rom_batch(
            dir.path(),
            None,
            &SeedSource::default(),
            &NoProgress,
            &NoProgress,
            None,
            token,
        )
        .await;

        let err = result.expect_err("a pre-cancelled token must abort the batch");
        assert!(
            Cancelled::in_chain(&err),
            "error chain must carry the cancelled variant"
        );
        assert!(!dir.path().join("a.decrypted.cia").exists());
        assert!(!dir.path().join("b.decrypted.cia").exists());
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_batch_cancel_mid_stops_remaining() {
        use crate::nintendo::ctr::test_fixtures::synth_encrypted_cia_multi_content;

        let dir = tempfile::tempdir().unwrap();
        let (a_tmp, a_in, _) = synth_encrypted_cia_multi_content(&[0x0000_0000u32]);
        let (b_tmp, b_in, _) = synth_encrypted_cia_multi_content(&[0x0000_0001u32]);
        std::fs::copy(&a_in, dir.path().join("a.cia")).unwrap();
        std::fs::copy(&b_in, dir.path().join("b.cia")).unwrap();
        drop(a_tmp);
        drop(b_tmp);

        let token = CancelToken::new();
        let cancel_after_first = CancelAfter::new(token.clone(), 1);
        let result = decrypt_rom_batch(
            dir.path(),
            None,
            &SeedSource::default(),
            &NoProgress,
            &cancel_after_first,
            None,
            token,
        )
        .await;

        let err = result.expect_err("cancelling mid-batch must abort the run");
        assert!(Cancelled::in_chain(&err));
        let produced = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".decrypted.cia"))
            .count();
        assert_eq!(produced, 1, "only the first file completes before cancel");
    }

    #[test]
    fn decrypt_path_cia() {
        assert_eq!(
            derive_decrypted_path(Path::new("game.cia")),
            PathBuf::from("game.decrypted.cia"),
        );
    }

    #[test]
    fn decrypt_path_3ds() {
        assert_eq!(
            derive_decrypted_path(Path::new("game.3ds")),
            PathBuf::from("game.decrypted.3ds"),
        );
    }

    #[test]
    fn decrypt_path_cci() {
        assert_eq!(
            derive_decrypted_path(Path::new("game.cci")),
            PathBuf::from("game.decrypted.cci"),
        );
    }

    #[test]
    fn decrypt_path_cxi() {
        assert_eq!(
            derive_decrypted_path(Path::new("game.cxi")),
            PathBuf::from("game.decrypted.cxi"),
        );
    }

    #[test]
    fn decrypt_path_preserves_directory() {
        assert_eq!(
            derive_decrypted_path(Path::new("/roms/game.cia")),
            PathBuf::from("/roms/game.decrypted.cia"),
        );
    }

    #[test]
    fn decrypt_path_no_extension() {
        assert_eq!(
            derive_decrypted_path(Path::new("game")),
            PathBuf::from("game.decrypted"),
        );
    }

    #[test]
    fn copy_to_private_scratch_cancelled_leaves_no_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("game.3ds");
        std::fs::write(&input, b"rom").unwrap();
        let output = tmp.path().join("game.zcci");
        let cancel = CancelToken::new();
        cancel.cancel();

        let Err(err) = copy_to_private_scratch(&input, &output, &cancel) else {
            panic!("a pre-cancelled token must abort the staging copy");
        };
        assert!(
            Cancelled::in_chain(&anyhow::Error::from(err)),
            "error chain must carry the cancelled variant"
        );
        assert!(
            !rom_converto_staging_present(tmp.path()),
            "no .rom-converto-* staging left behind"
        );
    }

    #[test]
    fn copy_cancellable_cancelled_is_a_cancellation() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("game.3ds");
        std::fs::write(&input, b"rom").unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();

        let err = copy_cancellable(&input, &tmp.path().join("copy.3ds"), &cancel).unwrap_err();

        assert!(Cancelled::in_chain(&anyhow::Error::from(err)));
    }

    #[cfg(unix)]
    #[test]
    fn copy_cancellable_refuses_a_planted_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("game.3ds");
        let victim = tmp.path().join("victim");
        let dest = tmp.path().join("rom.tmp");
        std::fs::write(&input, b"rom").unwrap();
        std::fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, &dest).unwrap();

        copy_cancellable(&input, &dest, &CancelToken::new())
            .expect_err("a symlink at the scratch name must not be written through");

        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
    }

    #[test]
    fn copy_cancellable_overwrites_a_longer_dest_with_exact_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("game.3ds");
        let dest = tmp.path().join("copy.3ds");
        // Spans more than one 4 MiB chunk, so the copy crosses a chunk boundary.
        let original: Vec<u8> = (0..(5 << 20) + 7).map(|i| i as u8).collect();
        std::fs::write(&input, &original).unwrap();
        std::fs::write(&dest, vec![0xEE; original.len() * 2]).unwrap();

        copy_cancellable(&input, &dest, &CancelToken::new()).unwrap();

        assert!(
            std::fs::read(&dest).unwrap() == original,
            "copy must match the input byte for byte"
        );
    }

    #[cfg(unix)]
    #[test]
    fn private_temp_dir_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let staging = private_temp_dir(&tmp.path().join("game.zcia")).unwrap();

        let mode = staging.path().metadata().unwrap().permissions().mode();
        assert_eq!(
            mode & 0o077,
            0,
            "staging dir must grant no group or other access"
        );
    }

    /// Encrypts a decrypted synthetic CIA through the encrypt path, so the TMD
    /// marks its one NCCH content encrypted.
    #[cfg(feature = "embedded-keys")]
    async fn encrypted_cia_fixture() -> (tempfile::TempDir, PathBuf) {
        use crate::nintendo::ctr::test_fixtures::{
            SYNTH_CIA_TITLE_ID, make_ncch_header_bytes, synth_cia_with_content,
        };

        let content = make_ncch_header_bytes(SYNTH_CIA_TITLE_ID);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&Sha256::digest(&content));
        let (_plain_tmp, plain) = synth_cia_with_content(
            SYNTH_CIA_TITLE_ID,
            vec![(0, 0, content.clone(), hash)],
            content,
            false,
        );

        let tmp = tempfile::tempdir().unwrap();
        let encrypted = tmp.path().join("game.cia");
        encrypt_rom(
            &plain,
            &encrypted,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        (tmp, encrypted)
    }

    /// Encrypts a synthetic NCSD (.3ds) through the encrypt path, so its boot
    /// partition NCCH is encrypted.
    #[cfg(feature = "embedded-keys")]
    async fn encrypted_ncsd_fixture() -> (tempfile::TempDir, PathBuf) {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_fake_ncsd};

        let tmp = tempfile::tempdir().unwrap();
        let plain = tmp.path().join("plain.3ds");
        std::fs::write(&plain, make_fake_ncsd(SYNTH_CIA_TITLE_ID)).unwrap();
        let input = tmp.path().join("game.3ds");
        encrypt_rom(
            &plain,
            &input,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        (tmp, input)
    }

    /// Runs `decrypt_and_compress_rom` on `input`, then checks that the Z3DS
    /// output decompresses to exactly the bytes `decrypt_rom` writes for `input`.
    #[cfg(feature = "embedded-keys")]
    async fn assert_decrypt_and_compress_matches_decrypt(input: &Path, output: &Path) {
        use crate::nintendo::ctr::z3ds::decompress_rom;

        let dir = input.parent().unwrap();
        let seeds = SeedSource::new(dir, None).unwrap();
        decrypt_and_compress_rom(
            input,
            input,
            output,
            None,
            false,
            &seeds,
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let reference = dir.join("reference.decrypted");
        decrypt_rom(input, &reference, &seeds, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        let restored = dir.join("restored.decrypted");
        decompress_rom(output, &restored, &NoProgress, CancelToken::new())
            .await
            .unwrap();

        assert_eq!(
            std::fs::read(&restored).unwrap(),
            std::fs::read(&reference).unwrap()
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_encrypted_cia_matches_decrypt() {
        let (tmp, input) = encrypted_cia_fixture().await;

        assert_decrypt_and_compress_matches_decrypt(&input, &tmp.path().join("game.zcia")).await;
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_encrypted_ncsd_matches_decrypt() {
        let (tmp, input) = encrypted_ncsd_fixture().await;

        assert_decrypt_and_compress_matches_decrypt(&input, &tmp.path().join("game.zcci")).await;
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_encrypted_cxi_matches_decrypt() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, make_ncch_header_bytes};

        let tmp = tempfile::tempdir().unwrap();
        let plain = tmp.path().join("plain.cxi");
        std::fs::write(&plain, make_ncch_header_bytes(SYNTH_CIA_TITLE_ID)).unwrap();
        let input = tmp.path().join("game.cxi");
        encrypt_rom(
            &plain,
            &input,
            &SeedSource::default(),
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        assert_decrypt_and_compress_matches_decrypt(&input, &tmp.path().join("game.zcxi")).await;
    }

    #[tokio::test]
    async fn decrypt_and_compress_decrypted_input_leaves_no_staging() {
        use crate::nintendo::ctr::test_fixtures::{
            SYNTH_CIA_TITLE_ID, make_ncch_header_bytes, synth_cia_with_content,
        };
        use crate::nintendo::ctr::z3ds::decompress_rom;

        let content = make_ncch_header_bytes(SYNTH_CIA_TITLE_ID);
        let mut hash = [0u8; 32];
        hash.copy_from_slice(&Sha256::digest(&content));
        let (tmp, input) = synth_cia_with_content(
            SYNTH_CIA_TITLE_ID,
            vec![(0, 0, content.clone(), hash)],
            content,
            false,
        );
        let output = tmp.path().join("game.zcia");
        let seeds = SeedSource::new(tmp.path(), None).unwrap();

        let progress = StartRecorder::default();
        decrypt_and_compress_rom(
            &input,
            &input,
            &output,
            None,
            false,
            &seeds,
            &progress,
            CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(
            !progress.started("Decrypting"),
            "a decrypted input must skip the decrypt stage"
        );

        let restored = tmp.path().join("restored.cia");
        decompress_rom(&output, &restored, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(&restored).unwrap(),
            std::fs::read(&input).unwrap()
        );
        assert!(
            !rom_converto_staging_present(tmp.path()),
            "no .rom-converto-* staging left behind"
        );
    }

    #[tokio::test]
    async fn decrypt_and_compress_3dsx_is_compressed_without_decrypt() {
        use crate::nintendo::ctr::z3ds::decompress_rom;

        let tmp = tempfile::tempdir().unwrap();
        let input = tmp.path().join("game.3dsx");
        let mut original = b"3DSX".to_vec();
        original.resize(16 * 1024, 0xA5);
        std::fs::write(&input, &original).unwrap();
        let output = tmp.path().join("game.z3dsx");
        let seeds = SeedSource::new(tmp.path(), None).unwrap();
        let progress = StartRecorder::default();

        decrypt_and_compress_rom(
            &input,
            &input,
            &output,
            None,
            false,
            &seeds,
            &progress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        assert!(
            !progress.started("Decrypting"),
            "a .3dsx input must skip the decrypt stage"
        );
        let restored = tmp.path().join("restored.3dsx");
        decompress_rom(&output, &restored, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&restored).unwrap(), original);
    }

    /// Records every `start` and `warn` message and counts `finish` calls.
    /// `cancelling` also cancels the token when a message begins with the given
    /// prefix, so a test can cancel inside one stage.
    #[derive(Default)]
    struct StartRecorder {
        starts: Mutex<Vec<String>>,
        warnings: Mutex<Vec<String>>,
        finishes: std::sync::atomic::AtomicUsize,
        cancel_on: Option<(&'static str, CancelToken)>,
    }

    impl StartRecorder {
        #[cfg(feature = "embedded-keys")]
        fn cancelling(prefix: &'static str, token: CancelToken) -> Self {
            Self {
                cancel_on: Some((prefix, token)),
                ..Self::default()
            }
        }

        fn started(&self, prefix: &str) -> bool {
            self.starts
                .lock()
                .unwrap()
                .iter()
                .any(|msg| msg.starts_with(prefix))
        }

        fn finished(&self) -> usize {
            self.finishes.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl ProgressReporter for StartRecorder {
        fn start(&self, _: u64, message: &str) {
            self.starts.lock().unwrap().push(message.to_owned());
            if let Some((prefix, token)) = &self.cancel_on
                && message.starts_with(*prefix)
            {
                token.cancel();
            }
        }
        fn inc(&self, _: u64) {}
        fn finish(&self) {
            self.finishes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        fn warn(&self, message: &str) {
            self.warnings.lock().unwrap().push(message.to_owned());
        }
    }

    /// Runs `decrypt_and_compress_rom` with the cancel armed on the start of
    /// `stage`. Checks the run aborts as cancelled and leaves no output, staging,
    /// or scratch file behind. Returns the recorder to check which stages ran.
    #[cfg(feature = "embedded-keys")]
    async fn assert_cancelled_at_stage(
        input: &Path,
        output: &Path,
        stage: &'static str,
    ) -> StartRecorder {
        let dir = input.parent().unwrap();
        let token = CancelToken::new();
        let progress = StartRecorder::cancelling(stage, token.clone());
        let seeds = SeedSource::new(dir, None).unwrap();

        let err =
            decrypt_and_compress_rom(input, input, output, None, false, &seeds, &progress, token)
                .await
                .expect_err("a cancel during a stage must abort the run");

        assert!(
            Cancelled::in_chain(&err),
            "error chain must carry the cancelled variant"
        );
        assert!(!output.exists(), "no partial output");
        assert!(
            !rom_converto_staging_present(dir),
            "no .rom-converto-* staging left behind"
        );
        assert!(
            !crate::util::scratch_output_exists(output).unwrap(),
            "no scratch output left behind"
        );
        progress
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_cancel_in_decrypt_leaves_no_output() {
        let (tmp, input) = encrypted_cia_fixture().await;
        let output = tmp.path().join("game.zcia");

        let progress = assert_cancelled_at_stage(&input, &output, "Decrypting").await;

        // decrypt_rom reports finish only after a full decrypt, so this proves
        // decrypt itself stopped, not just the check between the stages.
        assert_eq!(progress.finished(), 0, "decrypt must stop on the cancel");
        assert!(
            !progress.started("Compressing"),
            "compress must not start after a cancel during decrypt"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_cancel_in_compress_leaves_no_output() {
        let (tmp, input) = encrypted_cia_fixture().await;
        let output = tmp.path().join("game.zcia");

        let progress = assert_cancelled_at_stage(&input, &output, "Compressing").await;

        assert!(
            progress.started("Decrypting"),
            "decrypt must run before compress"
        );
        assert!(
            progress.started("Compressing"),
            "compress must start before the cancel"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_ncsd_cancel_in_decrypt_leaves_no_output() {
        let (tmp, input) = encrypted_ncsd_fixture().await;
        let output = tmp.path().join("game.zcci");

        let progress = assert_cancelled_at_stage(&input, &output, "Decrypting").await;

        assert_eq!(progress.finished(), 0, "decrypt must stop on the cancel");
        assert!(
            !progress.started("Compressing"),
            "compress must not start after a cancel during decrypt"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_ncsd_cancel_in_compress_leaves_no_output() {
        let (tmp, input) = encrypted_ncsd_fixture().await;
        let output = tmp.path().join("game.zcci");

        let progress = assert_cancelled_at_stage(&input, &output, "Compressing").await;

        assert!(
            progress.started("Decrypting"),
            "decrypt must run before compress"
        );
        assert!(
            progress.started("Compressing"),
            "compress must start before the cancel"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_undecryptable_cia_falls_back_under_allow_encrypted() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, write_undecryptable_cia};
        use crate::nintendo::ctr::z3ds::decompress_rom;

        let tmp = tempfile::tempdir().unwrap();
        let input = write_undecryptable_cia(tmp.path(), "game.cia", SYNTH_CIA_TITLE_ID);
        let output = tmp.path().join("game.zcia");
        let seeds = SeedSource::new(tmp.path(), None).unwrap();
        let progress = StartRecorder::default();

        decrypt_and_compress_rom(
            &input,
            &input,
            &output,
            None,
            true,
            &seeds,
            &progress,
            CancelToken::new(),
        )
        .await
        .unwrap();

        let restored = tmp.path().join("restored.cia");
        decompress_rom(&output, &restored, &NoProgress, CancelToken::new())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(&restored).unwrap(),
            std::fs::read(&input).unwrap()
        );
        let warnings = progress.warnings.lock().unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            !rom_converto_staging_present(tmp.path()),
            "no .rom-converto-* staging left behind"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_undecryptable_cia_fails_without_allow_encrypted() {
        use crate::nintendo::ctr::test_fixtures::{SYNTH_CIA_TITLE_ID, write_undecryptable_cia};

        let tmp = tempfile::tempdir().unwrap();
        let input = write_undecryptable_cia(tmp.path(), "game.cia", SYNTH_CIA_TITLE_ID);
        let output = tmp.path().join("game.zcia");
        let seeds = SeedSource::new(tmp.path(), None).unwrap();

        decrypt_and_compress_rom(
            &input,
            &input,
            &output,
            None,
            false,
            &seeds,
            &NoProgress,
            CancelToken::new(),
        )
        .await
        .expect_err("a decrypt error must propagate without allow_encrypted");

        assert!(!output.exists(), "no partial output");
        assert!(
            !rom_converto_staging_present(tmp.path()),
            "no .rom-converto-* staging left behind"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[tokio::test]
    async fn decrypt_and_compress_cancel_in_decrypt_skips_the_fallback() {
        let (tmp, input) = encrypted_cia_fixture().await;
        let output = tmp.path().join("game.zcia");
        let token = CancelToken::new();
        let progress = StartRecorder::cancelling("Decrypting", token.clone());
        let seeds = SeedSource::new(tmp.path(), None).unwrap();

        let err = decrypt_and_compress_rom(
            &input, &input, &output, None, true, &seeds, &progress, token,
        )
        .await
        .expect_err("a cancel during decrypt must abort the run");

        assert!(
            Cancelled::in_chain(&err),
            "error chain must carry the cancelled variant"
        );
        assert!(!output.exists(), "no partial output");
        assert!(
            !rom_converto_staging_present(tmp.path()),
            "no .rom-converto-* staging left behind"
        );
        assert!(
            !progress.started("Compressing"),
            "compress must not start after a cancel during decrypt"
        );
        assert!(
            progress.warnings.lock().unwrap().is_empty(),
            "a cancel must not fall back to compressing the input as it is"
        );
    }
}
