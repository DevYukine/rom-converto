//! `.m3u` playlist `info`: every listed entry read through
//! [`crate::info::read_info`], with its result or the reason it failed.

use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::info::{InfoOptions, InfoResult};
use crate::util::fs::has_ext;
use crate::util::{CancelToken, Cancelled, is_safe_relative_path};

/// Entries read from one playlist; the rest are counted as cut off.
pub const MAX_PLAYLIST_ENTRIES: usize = 32;

/// One playlist entry and what reading it gave.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct PlaylistEntry {
    /// The entry as listed, relative to the playlist's folder unless absolute.
    pub path: String,
    /// `None` when the entry could not be read; [`PlaylistEntry::error`]
    /// says why.
    pub info: Option<Box<InfoResult>>,
    pub error: Option<String>,
}

/// The entries of an `.m3u` playlist, in order.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export_to = "info.ts"))]
pub struct PlaylistInfo {
    pub entries: Vec<PlaylistEntry>,
    /// True when the playlist lists more than [`MAX_PLAYLIST_ENTRIES`].
    pub truncated: bool,
}

/// Reads the playlist at `path` and each of its first
/// [`MAX_PLAYLIST_ENTRIES`] entries with `opts`, keys looked up beside each
/// entry. An entry outside the playlist's folder (absolute or climbing with
/// `..`) and a nested playlist are listed but not read.
///
/// # Errors
/// Fails when the playlist cannot be read or lists nothing, or with
/// [`Cancelled`] once `cancel` fires. An entry that fails to read only
/// records its error.
pub fn read_info(path: &Path, opts: &InfoOptions, cancel: &CancelToken) -> Result<PlaylistInfo> {
    let listed = crate::sony::psx::pbp::read_playlist_head(path, MAX_PLAYLIST_ENTRIES + 1)?;
    let folder = path.parent().unwrap_or(Path::new("."));
    // Each entry is its own basis, so a disc in a subfolder finds the key
    // file beside it.
    let opts = InfoOptions {
        basis: None,
        ..opts.clone()
    };
    let mut entries = Vec::with_capacity(listed.len().min(MAX_PLAYLIST_ENTRIES));
    for entry in listed.iter().take(MAX_PLAYLIST_ENTRIES) {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        // An untrusted playlist must not open an arbitrary local path or a
        // network share, so only entries inside its folder are read.
        let inside = entry
            .strip_prefix(folder)
            .ok()
            .and_then(Path::to_str)
            .is_some_and(is_safe_relative_path);
        let read = if !inside {
            Err("an entry outside the playlist's folder is not read".to_string())
        } else if has_ext(entry, "m3u") {
            Err("a playlist inside a playlist is not read".to_string())
        } else {
            crate::info::read_info(entry, &opts).map_err(|err| format!("{err:#}"))
        };
        let (info, error) = match read {
            Ok(info) => (Some(Box::new(info)), None),
            Err(err) => (None, Some(err)),
        };
        entries.push(PlaylistEntry {
            path: entry
                .strip_prefix(folder)
                .unwrap_or(entry)
                .to_string_lossy()
                .into_owned(),
            info,
            error,
        });
    }
    Ok(PlaylistInfo {
        entries,
        truncated: listed.len() > MAX_PLAYLIST_ENTRIES,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sony::psx::pbp::test_fixtures::{ps1_data_track, write_disc};

    #[test]
    fn reads_each_disc_and_records_what_fails() {
        let dir = tempfile::tempdir().unwrap();
        write_disc(
            dir.path(),
            "game (Disc 1)",
            &ps1_data_track("SLUS_999.98", 40),
        );
        write_disc(
            dir.path(),
            "game (Disc 2)",
            &ps1_data_track("SLUS_999.97", 40),
        );
        let m3u = dir.path().join("game.m3u");
        std::fs::write(
            &m3u,
            "#EXTM3U\ngame (Disc 1).cue\ngame (Disc 2).cue\nmissing.cue\nother.m3u\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("other.m3u"), "game (Disc 1).cue\n").unwrap();

        let info = read_info(&m3u, &InfoOptions::default(), &CancelToken::new()).unwrap();
        assert!(!info.truncated);
        let paths: Vec<&str> = info.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "game (Disc 1).cue",
                "game (Disc 2).cue",
                "missing.cue",
                "other.m3u"
            ]
        );
        for (entry, want) in info.entries.iter().zip(["SLUS-99998", "SLUS-99997"]) {
            match entry.info.as_deref() {
                Some(InfoResult::Psx(psx)) => assert_eq!(psx.title_id.as_deref(), Some(want)),
                other => panic!("expected a PS1 disc, got {other:?}"),
            }
            assert!(entry.error.is_none());
        }
        for entry in &info.entries[2..] {
            assert!(entry.info.is_none());
            assert!(entry.error.is_some());
        }
    }

    #[test]
    fn entries_outside_the_playlist_folder_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let games = dir.path().join("games");
        std::fs::create_dir(&games).unwrap();
        write_disc(dir.path(), "outside", &ps1_data_track("SLUS_999.96", 40));
        write_disc(&games, "inside", &ps1_data_track("SLUS_999.95", 40));
        let m3u = games.join("game.m3u");
        let absolute = dir.path().join("outside.cue");
        std::fs::write(
            &m3u,
            format!(
                "inside.cue
../outside.cue
{}
",
                absolute.display()
            ),
        )
        .unwrap();

        let info = read_info(&m3u, &InfoOptions::default(), &CancelToken::new()).unwrap();
        assert!(matches!(
            info.entries[0].info.as_deref(),
            Some(InfoResult::Psx(_))
        ));
        for entry in &info.entries[1..] {
            assert!(entry.info.is_none(), "{}", entry.path);
            assert_eq!(
                entry.error.as_deref(),
                Some("an entry outside the playlist's folder is not read")
            );
        }
    }

    #[test]
    fn reads_only_the_first_entries_of_a_long_playlist() {
        let dir = tempfile::tempdir().unwrap();
        let m3u = dir.path().join("long.m3u");
        let lines: String = (0..MAX_PLAYLIST_ENTRIES + 5)
            .map(|n| format!("disc{n}.cue\n"))
            .collect();
        std::fs::write(&m3u, lines).unwrap();

        let info = read_info(&m3u, &InfoOptions::default(), &CancelToken::new()).unwrap();
        assert!(info.truncated);
        assert_eq!(info.entries.len(), MAX_PLAYLIST_ENTRIES);
    }

    #[test]
    fn a_cancelled_read_stops_before_the_entries() {
        let dir = tempfile::tempdir().unwrap();
        let m3u = dir.path().join("game.m3u");
        std::fs::write(&m3u, "disc.cue\n").unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();

        let err = read_info(&m3u, &InfoOptions::default(), &cancel).unwrap_err();
        assert!(err.is::<Cancelled>());
    }

    #[test]
    fn an_entry_in_a_subfolder_finds_the_disc_key_beside_it() {
        use crate::sony::ps3::SECTOR_SIZE;
        use crate::sony::ps3::fs::tests::{EBOOT_LBA, LIC_LBA, build_ps3_game_iso};

        // Plaintext behind the file magics, so a found key proves it decrypted.
        let mut image = build_ps3_game_iso(None);
        for (lba, magic_len) in [(LIC_LBA, 8), (EBOOT_LBA, 4)] {
            let at = lba as usize * SECTOR_SIZE;
            image[at + magic_len..at + SECTOR_SIZE].fill(0);
        }
        let dir = tempfile::tempdir().unwrap();
        let disc_dir = dir.path().join("Disc 1");
        std::fs::create_dir(&disc_dir).unwrap();
        std::fs::write(disc_dir.join("game.iso"), &image).unwrap();
        std::fs::write(disc_dir.join("game.dkey"), "24".repeat(16)).unwrap();
        let m3u = dir.path().join("game.m3u");
        std::fs::write(&m3u, "Disc 1/game.iso\n").unwrap();
        let opts = InfoOptions {
            basis: Some(m3u.clone()),
            ..InfoOptions::default()
        };

        let info = read_info(&m3u, &opts, &CancelToken::new()).unwrap();
        match info.entries[0].info.as_deref() {
            Some(InfoResult::Ps3(ps3)) => assert_eq!(ps3.encrypted, Some(false)),
            other => panic!("expected a PS3 disc, got {other:?}"),
        }
    }
}
