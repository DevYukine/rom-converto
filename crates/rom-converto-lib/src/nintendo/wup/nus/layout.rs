//! Ticket / TMD / content file discovery in a NUS-style directory.
//!
//! Handles two layouts:
//!
//! - **Canonical**: `title.tmd` + `title.tik` + `{id:08x}.app`.
//! - **Community**: `tmd` or `tmd.<version>` + optional `cetk` or
//!   `cetk.<version>` + extensionless `{id:08x}` content files plus
//!   `{id:08x}.h3` hash sidecars.
//!
//! When a directory has several `tmd.<N>` files, the highest-numbered
//! version wins. The matching `cetk.<N>` is preferred as the ticket;
//! otherwise the highest cetk, otherwise a derived ticket via
//! [`title_key_derive`][super::super::title_key_derive]. [`pick_nus_names`]
//! makes this pick over plain file names, so a folder and an archive
//! listing pick the same files.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use crate::nintendo::wup::error::{WupError, WupResult};
use crate::nintendo::wup::models::WupTmd;

/// Where the loader pulls the ticket (and title key) from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TicketSource {
    /// Ticket file on disk to parse.
    OnDisk(PathBuf),
    /// Derive the title key from the title id once the TMD has been
    /// read.
    Derive,
}

/// Maps a TMD content id to its on-disk filename. Tries the
/// `{id:08x}.app` form first and falls back to the extensionless
/// `{id:08x}` form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentFilenameResolver {
    root: PathBuf,
}

impl ContentFilenameResolver {
    /// Builds a resolver rooted at `root`.
    pub fn new<P: Into<PathBuf>>(root: P) -> Self {
        Self { root: root.into() }
    }

    /// Return the first existing candidate path for `content_id`, or
    /// `None` if neither form is on disk.
    pub fn resolve(&self, content_id: u32) -> Option<PathBuf> {
        let canonical = self.root.join(format!("{content_id:08x}.app"));
        if canonical.is_file() {
            return Some(canonical);
        }
        let extensionless = self.root.join(format!("{content_id:08x}"));
        if extensionless.is_file() {
            return Some(extensionless);
        }
        None
    }

    /// The path of the `.h3` hash table a hashed content `content_id` has
    /// beside it in a CDN dump.
    pub fn h3_path(&self, content_id: u32) -> PathBuf {
        self.root.join(format!("{content_id:08x}.h3"))
    }
}

/// Rank of a TMD or ticket name: `<raw>.<n>` by `n`, below the bare
/// `<raw>`, below the canonical name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Slot {
    Numbered(u32),
    Raw,
    Canonical,
}

impl Slot {
    fn of(name: &str, canonical: &str, raw: &str) -> Option<Self> {
        if name == canonical {
            Some(Self::Canonical)
        } else if name == raw {
            Some(Self::Raw)
        } else {
            let version = name.strip_prefix(raw)?.strip_prefix('.')?;
            version.parse().ok().map(Self::Numbered)
        }
    }

    fn tmd(name: &str) -> Option<Self> {
        Self::of(name, "title.tmd", "tmd")
    }

    fn ticket(name: &str) -> Option<Self> {
        Self::of(name, "title.tik", "cetk")
    }
}

/// The TMD and ticket names [`pick_nus_names`] picks.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NusNames<'a> {
    pub(crate) tmd: &'a str,
    pub(crate) ticket: Option<&'a str>,
}

/// Picks the TMD and ticket of a NUS title among the file `names` of its
/// folder. The TMD is `title.tmd`, else `tmd`, else the `tmd.<n>` with the
/// highest `n`. The ticket is `title.tik`, else `cetk`, else the `cetk.<n>`
/// of the TMD's `n`, else the highest. `None` when no name is a TMD.
pub(crate) fn pick_nus_names<S: AsRef<str>>(names: &[S]) -> Option<NusNames<'_>> {
    let ranked = |slot: fn(&str) -> Option<Slot>| {
        names
            .iter()
            .filter_map(move |name| Some((slot(name.as_ref())?, name.as_ref())))
    };
    let (tmd_slot, tmd) = ranked(Slot::tmd).max()?;
    // A named ticket, then the TMD's own version, beats any other version.
    let ticket = ranked(Slot::ticket)
        .max_by_key(|&(slot, _)| (slot >= Slot::Raw || slot == tmd_slot, slot))
        .map(|(_, name)| name);
    Some(NusNames { tmd, ticket })
}

/// The content ID of a NUS content file name, `{id:08x}` or
/// `{id:08x}.app`, in lowercase hex.
pub(crate) fn content_id(name: &str) -> Option<u32> {
    let stem = name.strip_suffix(".app").unwrap_or(name);
    if stem.len() != 8 || !stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    u32::from_str_radix(stem, 16).ok()
}

/// The names among a NUS title folder's file `names` that its `.wua` packs,
/// each once: the `picked` TMD and ticket, `title.cert`, and for each
/// content `tmd` lists that is there, the file [`ContentFilenameResolver`]
/// reads and its `.h3` hashes. `None` when the first content, which holds
/// the file table, is missing: no title reads then, like the `code` folder
/// of an unpacked title, which holds a TMD but no contents.
pub(crate) fn packed_names<'a, S: AsRef<str>>(
    names: &'a [S],
    picked: &NusNames<'a>,
    tmd: &WupTmd,
) -> Option<BTreeSet<&'a str>> {
    let present: HashSet<&'a str> = names.iter().map(AsRef::as_ref).collect();
    let find = |name: String| present.get(name.as_str()).copied();
    let resolve = |id: u32| find(format!("{id:08x}.app")).or_else(|| find(format!("{id:08x}")));
    resolve(tmd.contents.first()?.content_id)?;
    let mut packed: BTreeSet<&'a str> =
        [Some(picked.tmd), picked.ticket, find("title.cert".into())]
            .into_iter()
            .flatten()
            .collect();
    for id in tmd.contents.iter().map(|content| content.content_id) {
        if let Some(file) = resolve(id) {
            packed.insert(file);
            packed.extend(find(format!("{id:08x}.h3")));
        }
    }
    Some(packed)
}

/// The names of the regular files directly in `dir`. A name that is not
/// UTF-8 is no title file.
pub(crate) fn file_names(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && let Ok(name) = entry.file_name().into_string()
        {
            names.push(name);
        }
    }
    Ok(names)
}

/// Full resolution of one title directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NusLayout {
    pub tmd_path: PathBuf,
    pub ticket_source: TicketSource,
    pub content: ContentFilenameResolver,
}

impl NusLayout {
    /// Inspect `dir` and produce a layout description, or fail with
    /// [`WupError::UnrecognizedTitleDirectory`] if no TMD is found.
    pub fn discover(dir: &Path) -> WupResult<Self> {
        if !dir.is_dir() {
            return Err(WupError::UnrecognizedTitleDirectory(dir.to_path_buf()));
        }
        let names = file_names(dir)?;
        let picked = pick_nus_names(&names)
            .ok_or_else(|| WupError::UnrecognizedTitleDirectory(dir.to_path_buf()))?;
        Ok(Self {
            tmd_path: dir.join(picked.tmd),
            ticket_source: picked.ticket.map_or(TicketSource::Derive, |ticket| {
                TicketSource::OnDisk(dir.join(ticket))
            }),
            content: ContentFilenameResolver::new(dir),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn touch(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), b"x").unwrap();
    }

    #[test]
    fn canonical_layout_wins_when_present() {
        let dir = TempDir::new().unwrap();
        touch(dir.path(), "title.tmd");
        touch(dir.path(), "title.tik");
        touch(dir.path(), "00000000.app");
        let layout = NusLayout::discover(dir.path()).unwrap();
        assert_eq!(layout.tmd_path, dir.path().join("title.tmd"));
        assert_eq!(
            layout.ticket_source,
            TicketSource::OnDisk(dir.path().join("title.tik"))
        );
        assert_eq!(
            layout.content.resolve(0),
            Some(dir.path().join("00000000.app"))
        );
    }

    #[test]
    fn no_intro_with_cetk_matches_highest_version() {
        let dir = TempDir::new().unwrap();
        for v in [32u32, 48, 64, 80] {
            touch(dir.path(), &format!("tmd.{v}"));
        }
        touch(dir.path(), "cetk.80");
        touch(dir.path(), "00000000");
        touch(dir.path(), "00000000.h3");
        let layout = NusLayout::discover(dir.path()).unwrap();
        assert_eq!(layout.tmd_path, dir.path().join("tmd.80"));
        assert_eq!(
            layout.ticket_source,
            TicketSource::OnDisk(dir.path().join("cetk.80"))
        );
        assert_eq!(layout.content.resolve(0), Some(dir.path().join("00000000")));
    }

    #[test]
    fn no_intro_without_cetk_uses_derive() {
        let dir = TempDir::new().unwrap();
        touch(dir.path(), "tmd.0");
        touch(dir.path(), "00000000");
        let layout = NusLayout::discover(dir.path()).unwrap();
        assert_eq!(layout.tmd_path, dir.path().join("tmd.0"));
        assert_eq!(layout.ticket_source, TicketSource::Derive);
    }

    #[test]
    fn raw_cdn_names_win_over_numbered_versions() {
        let dir = TempDir::new().unwrap();
        for name in ["tmd", "tmd.16", "cetk", "cetk.16", "00000000"] {
            touch(dir.path(), name);
        }
        let layout = NusLayout::discover(dir.path()).unwrap();
        assert_eq!(layout.tmd_path, dir.path().join("tmd"));
        assert_eq!(
            layout.ticket_source,
            TicketSource::OnDisk(dir.path().join("cetk"))
        );
    }

    #[test]
    fn cetk_without_version_match_falls_back_to_highest() {
        let dir = TempDir::new().unwrap();
        touch(dir.path(), "tmd.32");
        touch(dir.path(), "cetk.64"); // unusual name, but NUS layouts do use it
        touch(dir.path(), "00000000");
        let layout = NusLayout::discover(dir.path()).unwrap();
        assert_eq!(layout.tmd_path, dir.path().join("tmd.32"));
        assert_eq!(
            layout.ticket_source,
            TicketSource::OnDisk(dir.path().join("cetk.64"))
        );
    }

    #[test]
    fn empty_or_junk_directory_is_rejected() {
        let dir = TempDir::new().unwrap();
        touch(dir.path(), "random.bin");
        let err = NusLayout::discover(dir.path());
        assert!(matches!(err, Err(WupError::UnrecognizedTitleDirectory(_))));
    }

    #[test]
    fn h3_sidecar_is_not_mistaken_for_content() {
        let dir = TempDir::new().unwrap();
        touch(dir.path(), "tmd.0");
        touch(dir.path(), "00000000.h3");
        // Resolver should refuse to match an `.h3` file for content
        // id 0 because no matching `00000000` or `00000000.app`
        // exists.
        let layout = NusLayout::discover(dir.path()).unwrap();
        assert_eq!(layout.content.resolve(0), None);
    }

    #[test]
    fn canonical_app_preferred_over_extensionless_when_both_present() {
        let dir = TempDir::new().unwrap();
        touch(dir.path(), "tmd.0");
        touch(dir.path(), "00000001.app");
        touch(dir.path(), "00000001");
        let layout = NusLayout::discover(dir.path()).unwrap();
        assert_eq!(
            layout.content.resolve(1),
            Some(dir.path().join("00000001.app"))
        );
    }

    #[test]
    fn non_numeric_tmd_suffix_is_ignored() {
        let dir = TempDir::new().unwrap();
        touch(dir.path(), "tmd.cert");
        touch(dir.path(), "tmd.bak");
        touch(dir.path(), "00000000");
        let err = NusLayout::discover(dir.path());
        assert!(matches!(err, Err(WupError::UnrecognizedTitleDirectory(_))));
    }

    #[test]
    fn non_directory_input_is_rejected() {
        let dir = TempDir::new().unwrap();
        let f = dir.path().join("file.bin");
        std::fs::write(&f, b"x").unwrap();
        let err = NusLayout::discover(&f);
        assert!(matches!(err, Err(WupError::UnrecognizedTitleDirectory(_))));
    }

    #[test]
    fn packed_names_are_the_files_the_loader_reads() {
        use crate::nintendo::wup::models::tmd::{TmdContentEntry, TmdContentFlags};

        let content = |content_id| TmdContentEntry {
            content_id,
            index: 0,
            flags: TmdContentFlags::ENCRYPTED,
            size: 0,
            hash: [0; 32],
        };
        let tmd = WupTmd {
            signature_type: 0x0001_0004,
            tmd_version: 1,
            title_id: 0x0005_0000_1010_1000,
            title_type: 0,
            group_id: 0,
            access_rights: 0,
            title_version: 0,
            boot_index: 0,
            content_info_hash: [0; 32],
            contents: vec![content(0), content(1)],
        };
        let names = [
            "tmd",
            "tmd.31",
            "cetk",
            "00000000",
            "00000000.h3",
            "00000001.app",
            "00000001",
            "00000001.h3",
            "00000002.h3",
            "notes.txt",
        ];
        let picked = pick_nus_names(&names).unwrap();
        let packed = packed_names(&names, &picked, &tmd).unwrap();
        assert_eq!(
            packed.into_iter().collect::<Vec<_>>(),
            [
                "00000000",
                "00000000.h3",
                "00000001.app",
                "00000001.h3",
                "cetk",
                "tmd"
            ]
        );

        let names = ["title.tmd", "title.cert", "00000000.app"];
        let picked = pick_nus_names(&names).unwrap();
        let packed = packed_names(&names, &picked, &tmd).unwrap();
        assert_eq!(
            packed.into_iter().collect::<Vec<_>>(),
            ["00000000.app", "title.cert", "title.tmd"]
        );

        let names = ["title.tmd", "title.tik", "00000001.app"];
        let picked = pick_nus_names(&names).unwrap();
        assert!(packed_names(&names, &picked, &tmd).is_none());
    }
}
