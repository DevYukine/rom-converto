//! Default-output filename helpers shared by CLI and GUI.

use std::path::{Path, PathBuf};

/// Derives the compressed output path for `input`: an `.xci`
/// extension (case-insensitive) maps to lowercase `.xcz`, everything
/// else maps to `.nsz`.
pub fn derive_compressed_path(input: &Path) -> PathBuf {
    let new_ext = match input.extension().and_then(|s| s.to_str()) {
        Some(e) if e.eq_ignore_ascii_case("xci") => "xcz",
        _ => "nsz",
    };
    input.with_extension(new_ext)
}

/// Derives the decompressed output path for `input`: an `.xcz`
/// extension (case-insensitive) maps to lowercase `.xci`, everything
/// else maps to `.nsp`.
pub fn derive_decompressed_path(input: &Path) -> PathBuf {
    let new_ext = match input.extension().and_then(|s| s.to_str()) {
        Some(e) if e.eq_ignore_ascii_case("xcz") => "xci",
        _ => "nsp",
    };
    input.with_extension(new_ext)
}

/// Derives the NxEmu decrypted output path for `input`: an `.xci`
/// extension (case-insensitive) maps to `.dxci`, everything else to
/// `.dnsp`; NxEmu only scans those two extensions.
pub fn derive_decrypted_path(input: &Path) -> PathBuf {
    let new_ext = match input.extension().and_then(|s| s.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("xci") => "dxci",
        _ => "dnsp",
    };
    input.with_extension(new_ext)
}

/// Derives the NxEmu firmware output path for the dump folder or zip at
/// `input`: a `.zip` extension (case-insensitive) becomes `.dnsp`, and a
/// folder name gets `.dnsp` appended, so `Firmware 23.0.1` keeps its
/// dots.
pub fn derive_firmware_path(input: &Path) -> PathBuf {
    // `.` and `..` name no folder; `absolute` resolves a trailing `.`
    // but keeps a trailing `..`, which only canonicalizing names.
    let input = if input.file_name().is_some() {
        input.to_path_buf()
    } else {
        std::path::absolute(input)
            .ok()
            .filter(|path| path.file_name().is_some())
            .or_else(|| input.canonicalize().ok())
            .unwrap_or_else(|| input.to_path_buf())
    };
    if crate::util::fs::has_ext(&input, "zip") {
        return input.with_extension("dnsp");
    }
    let mut name = input.file_name().unwrap_or_default().to_os_string();
    name.push(".dnsp");
    input.with_file_name(name)
}

/// Derives the default merge output for `first_input`: its stem plus
/// ` (Merged)` and the requested container extension, beside the input.
pub fn derive_merged_path(first_input: &Path, ext: &str) -> PathBuf {
    let stem = crate::util::derive_output_stem(first_input.file_name().unwrap_or_default());
    let stem = stem.to_string_lossy();
    first_input.with_file_name(format!("{stem} (Merged).{ext}"))
}

/// Derives the default split output directory for `input`: its stem plus
/// `_split`, beside the input. Archive wrappers are stripped the way every
/// default output is, so `game.tar.gz` and `game.nsp.zip` yield `game_split`.
pub fn derive_split_dir(input: &Path) -> PathBuf {
    let stem = crate::util::derive_output_stem(input.file_name().unwrap_or_default());
    let mut name = stem.to_os_string();
    name.push("_split");
    input.with_file_name(name)
}

/// Derives the default extract output directory for `first_input`: its
/// stem, beside it, with archive wrappers stripped the way every default
/// output is, so `/roms/Game [0100][v0].nsp` yields `/roms/Game [0100][v0]`.
pub fn derive_extract_dir(first_input: &Path) -> PathBuf {
    first_input.with_file_name(crate::util::derive_output_stem(
        first_input.file_name().unwrap_or_default(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nsp_to_nsz() {
        assert_eq!(
            derive_compressed_path(Path::new("/games/Foo.nsp")),
            PathBuf::from("/games/Foo.nsz")
        );
    }

    #[test]
    fn xci_to_xcz() {
        assert_eq!(
            derive_compressed_path(Path::new("Foo.xci")),
            PathBuf::from("Foo.xcz")
        );
    }

    #[test]
    fn nsz_to_nsp() {
        assert_eq!(
            derive_decompressed_path(Path::new("Foo.nsz")),
            PathBuf::from("Foo.nsp")
        );
    }

    #[test]
    fn xcz_to_xci() {
        assert_eq!(
            derive_decompressed_path(Path::new("Foo.xcz")),
            PathBuf::from("Foo.xci")
        );
    }

    #[test]
    fn uppercase_xci_extension_compresses_to_xcz() {
        assert_eq!(
            derive_compressed_path(Path::new("Foo.XCI")),
            PathBuf::from("Foo.xcz")
        );
    }

    #[test]
    fn uppercase_xcz_extension_decompresses_to_xci() {
        assert_eq!(
            derive_decompressed_path(Path::new("Foo.XCZ")),
            PathBuf::from("Foo.xci")
        );
    }

    #[test]
    fn merged_and_split_defaults_drop_the_input_extension() {
        assert_eq!(
            derive_merged_path(Path::new("/games/Foo.nsp"), "xci"),
            PathBuf::from("/games/Foo (Merged).xci")
        );
        assert_eq!(
            derive_split_dir(Path::new("/games/Foo.nsp")),
            PathBuf::from("/games/Foo_split")
        );
    }

    #[test]
    fn no_extension_defaults_to_nsz_or_nsp() {
        assert_eq!(
            derive_compressed_path(Path::new("noext")),
            PathBuf::from("noext.nsz")
        );
        assert_eq!(
            derive_decompressed_path(Path::new("noext")),
            PathBuf::from("noext.nsp")
        );
    }

    #[test]
    fn decrypted_defaults_to_nxemu_extensions() {
        assert_eq!(
            derive_decrypted_path(Path::new("/roms/game.nsp")),
            PathBuf::from("/roms/game.dnsp")
        );
        assert_eq!(
            derive_decrypted_path(Path::new("/roms/game.XCI")),
            PathBuf::from("/roms/game.dxci")
        );
    }

    #[test]
    fn split_dir_strips_a_tar_stem() {
        assert_eq!(
            derive_split_dir(Path::new("/roms/game.tar.gz")),
            PathBuf::from("/roms/game_split")
        );
        assert_eq!(
            derive_split_dir(Path::new("/roms/GAME.TAR.GZ")),
            PathBuf::from("/roms/GAME_split")
        );
    }

    #[test]
    fn split_and_merged_defaults_strip_archive_wrappers() {
        assert_eq!(
            derive_split_dir(Path::new("/roms/game.nsp.zip")),
            PathBuf::from("/roms/game_split")
        );
        assert_eq!(
            derive_split_dir(Path::new("/roms/x.tar.nsp")),
            PathBuf::from("/roms/x.tar_split")
        );
        assert_eq!(
            derive_merged_path(Path::new("/roms/game.tar.gz"), "nsp"),
            PathBuf::from("/roms/game (Merged).nsp")
        );
        assert_eq!(
            derive_merged_path(Path::new("/roms/game.iso.zip"), "xci"),
            PathBuf::from("/roms/game (Merged).xci")
        );
    }

    #[test]
    fn extract_dir_is_the_first_input_stem() {
        assert_eq!(
            derive_extract_dir(Path::new("/roms/Game [0100][v0].nsp")),
            PathBuf::from("/roms/Game [0100][v0]")
        );
        assert_eq!(
            derive_extract_dir(Path::new("/roms/Game.XCZ")),
            PathBuf::from("/roms/Game")
        );
        assert_eq!(
            derive_extract_dir(Path::new("/roms/Game.nsp.zip")),
            PathBuf::from("/roms/Game")
        );
    }
}
