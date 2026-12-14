//! Nintendo Switch (NX) support: NSP/XCI to NSZ/XCZ compression,
//! NSP/XCI to NxEmu DNSP/DXCI decryption, RomFS/ExeFS extraction, and
//! packing decrypted Switch and Switch 2 dumps to `.nup` and `.nx`.
//!
//! Switch is a current-generation console, so no keys are baked into
//! this crate. Every operation (compress, decompress, verify) requires
//! a `prod.keys` file: the explicit `--keys` path, else the first `prod.keys`
//! in the [`crate::keys::search`] folders, then `$HOME/.switch/prod.keys` or
//! `%USERPROFILE%/.switch/prod.keys` (see [`find_keys_file`]).
//! Packing RAW dumps, `.nup` and `.nx` reads decrypted content and needs
//! no keys; packing NSP, NSZ, XCI and XCZ files does.

pub mod compress;
pub mod constants;
pub mod container;
/// NCA header and section-data encryption/decryption (AES-XTS, AES-CTR).
pub mod crypto;
pub mod decompress;
pub mod decrypt;
pub mod derive_paths;
/// Error type shared by every NX (Switch) operation.
pub mod error;
pub mod extract;
pub mod firmware;
pub mod info;
pub mod keys;
pub mod merge;
pub(crate) mod meta;
/// Parsed on-disk structures: PFS0, HFS0, NCA headers, tickets.
pub mod models;
pub mod ncz;
pub mod pack;
pub mod romfs;
pub mod split;
/// Small I/O helpers shared across the NX modules (e.g. positional reads).
pub mod util;
pub mod verify;
pub mod walker;

#[cfg(test)]
pub mod test_fixtures;

pub use compress::{NxCompressOptions, compress_container_async};
pub use container::{ContainerKind, detect_container};
pub use decompress::decompress_container_async;
pub use decrypt::{decrypt_container, decrypt_container_async};
pub use derive_paths::{
    derive_compressed_path, derive_decompressed_path, derive_decrypted_path, derive_extract_dir,
    derive_firmware_path, derive_merged_path, derive_split_dir,
};
pub use error::{NxError, NxResult};
pub use extract::{
    NxExtractPart, NxExtractParts, NxExtractPlan, NxExtractTarget, extract_planned_async,
    plan_extract,
};
pub use firmware::{
    NxFirmwareInfo, decrypt_firmware_async, is_firmware_dir, is_firmware_nca, is_firmware_zip,
    nested_firmware_dir, read_firmware_info,
};
pub use keys::{KeyAreaKind, KeySet, find_keys_file, keys_dirs, load_keyset, switch_keys};
pub use merge::{NxMergeFormat, merge_containers, merge_containers_async};
pub use models::npdm::Platform;
pub use models::{Hfs0, NcaHeader, Pfs0};
pub use ncz::NczMode;
pub use pack::{
    PackFormat, PackInputKind, PackPlan, RebuildPlan, UnpackPlan, pack_async, plan_pack,
    plan_rebuild, plan_unpack, rebuild_async, unpack_async,
};
pub(crate) use split::plan_split;
pub use split::{split_container, split_container_async};
pub use verify::{NcaVerdict, NxVerifyResult, verify_container, verify_container_async};
pub use walker::{NcaSection, NcaWalker};
