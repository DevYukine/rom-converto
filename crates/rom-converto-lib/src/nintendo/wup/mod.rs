//! Wii U (WUP) support: Cemu `.wua` archive creation.
//!
//! `.wua` is the file extension Cemu uses for its Wii U archives.
//! The container is a ZArchive with a directory naming convention on
//! top: each title lives under `<16-hex titleId>_v<decimal version>/`
//! and contains a `meta/code/content` tree of decrypted files. One
//! archive can bundle a base title plus its update and DLC.
//!
//! The container itself is written and read through
//! [`crate::zar`], which the Xbox 360 pipeline shares; [`models`] holds
//! the Nintendo-specific ticket and TMD structures. The codename `wup`
//! matches the other Nintendo module folders (`ctr`, `rvl`, `rvz`,
//! `dol`).

pub mod app_xml;
pub mod common_keys;
pub mod compress;
pub mod crypto;
pub mod disc;
pub mod error;
pub mod info;
pub mod loadiine;
pub mod meta_image;
pub mod meta_source;
pub mod meta_xml;
pub mod models;
pub mod nus;
#[cfg(test)]
pub(crate) mod test_fixtures;
pub mod ticket_synth;
pub mod title_key_derive;
pub mod verify;
pub mod wua;

pub use compress::{
    TitleInput, TitleInputFormat, WupCompressOptions, compress_title, compress_title_async,
    compress_titles, compress_titles_async, derive_wua_path, detect_title_format,
};
pub use disc::{wud_to_wux, wux_to_wud};
pub use error::{WupError, WupResult};
pub use loadiine::{LoadiineTitle, detect_loadiine_title, walk_loadiine_files};
pub use nus::decrypt::{decrypt_nus_title, decrypt_nus_title_async};
pub use verify::{TitleVerdict, WupVerifyResult, verify_wup, verify_wup_async};
