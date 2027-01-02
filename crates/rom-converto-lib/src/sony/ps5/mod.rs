//! PS5 games: `.pkg` packages, a `\x7FCNT` container, bare or wrapped in a
//! `\x7FFIH`/`\x7FLIH` image, with its metadata in `param.json`, and
//! [`to_zar`], which packs an unpacked game folder into the ZArchive an
//! emulator mounts. [`extract_zar`] writes the folder back.

mod error;
pub(crate) mod folder;
pub mod pkg;

pub use error::{Ps5Error, Ps5Result};
pub use folder::{
    extract_zar, find_game_folders, is_game_folder, is_game_zar, read_folder_info, to_zar,
    verify_zar,
};
pub use pkg::{Ps5PkgImage, Ps5PkgInfo, Ps5Source};
