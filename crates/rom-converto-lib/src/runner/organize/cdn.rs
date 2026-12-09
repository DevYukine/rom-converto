//! CDN titles in organize. A title folder's TMD, ticket, and content files
//! form one unit, a [`DatUnit::CueSet`] with the TMD as its sheet, and an
//! archive holding exactly one title is one unit too. Each converts through
//! the op of its [`Platform`].

use super::plan::Action;
use crate::dat::units::DatUnit;
use crate::info::DetectedConsole;
use crate::nintendo::ctr::models::signature::SignatureType;
use crate::nintendo::ctr::{check_metadata_size, is_ticket_file, probe_cdn_title, read_tmd_title};
use crate::nintendo::rvl::wad::{read_wii_tmd, wad_names};
use crate::nintendo::wup::nus::layout::{file_names, packed_names, pick_nus_names};
use crate::nintendo::wup::nus::read_tmd_file;
use crate::util::archive::{
    ArchiveMember, entry_count_without_junk, extract_flat, list_members_with,
};
use crate::util::{CancelToken, Cancelled, ResolvedInput};
use anyhow::{Result, bail};
use binrw::BinRead;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The console a CDN title is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Ctr,
    Wup,
    Rvl,
}

/// How the titles of one [`Platform`] convert.
pub(crate) struct Target {
    pub(crate) platform: Platform,
    /// The child op a unit converts through.
    pub(crate) op: &'static str,
    /// The extension organize writes, unless `no_decrypt` or `no_compress`
    /// keeps a 3DS title a `.cia`.
    pub(crate) ext: &'static str,
    pub(crate) console: DetectedConsole,
    /// The platform's name in messages.
    pub(crate) name: &'static str,
}

const TARGETS: &[Target] = &[
    Target {
        platform: Platform::Ctr,
        op: "ctr.cdn_to_cia",
        ext: "zcia",
        console: DetectedConsole::Ctr,
        name: "3DS",
    },
    Target {
        platform: Platform::Wup,
        op: "wup.cdn_to_wua",
        ext: "wua",
        console: DetectedConsole::Wup,
        name: "Wii U",
    },
    Target {
        platform: Platform::Rvl,
        op: "rvl.cdn_to_wad",
        ext: "wad",
        console: DetectedConsole::Rvl,
        name: "Wii",
    },
];

impl Platform {
    /// The platform of a title ID, by its high 16 bits, or its high 32 for
    /// the Wii and vWii system titles.
    fn of(title_id: u64) -> Option<Self> {
        match (title_id >> 48, title_id >> 32) {
            (0x0004, _) => Some(Self::Ctr),
            (0x0005, _) => Some(Self::Wup),
            (0x0001, _) | (_, 0x0000_0001 | 0x0000_0007) => Some(Self::Rvl),
            _ => None,
        }
    }

    pub(crate) fn target(self) -> &'static Target {
        TARGETS
            .iter()
            .find(|target| target.platform == self)
            .expect("every platform has a target")
    }

    /// The error for `input` when it holds no title of this platform.
    pub(crate) fn no_title(self, input: &Path) -> anyhow::Error {
        anyhow::anyhow!(
            "{} holds no {} CDN title",
            input.display(),
            self.target().name
        )
    }
}

/// The CDN platform whose child op is `op`.
pub(crate) fn op_platform(op: &str) -> Option<Platform> {
    TARGETS
        .iter()
        .find(|target| target.op == op)
        .map(|target| target.platform)
}

/// The platform of a plan that converts a CDN title.
pub(super) fn platform(action: &Action) -> Option<Platform> {
    match action {
        Action::Convert { op, .. } => op_platform(op),
        _ => None,
    }
}

/// Whether a plan converts a CDN title.
pub(super) fn is_cdn(action: &Action) -> bool {
    platform(action).is_some()
}

/// The platform, title ID, and title version of the TMD at `path`, from its
/// header, read before anything else so each platform parses only its own
/// TMDs. `None` for a title of another console.
///
/// # Errors
/// Errors when the TMD cannot be read or has an unknown signature type.
pub(crate) fn tmd_platform(path: &Path) -> Result<Option<(Platform, u64, u16)>> {
    let mut reader = std::io::BufReader::new(std::fs::File::open(path)?);
    let signature = SignatureType::read_be(&mut reader)
        .map_err(|err| anyhow::anyhow!("malformed TMD: {err}"))?;
    // A 0x40-byte issuer and 12 bytes of versions open the header.
    let skip = signature.signature_size() + signature.padding_size() + 0x4C;
    reader.seek_relative(skip as i64)?;
    let mut title_id = [0; 8];
    reader.read_exact(&mut title_id)?;
    let title_id = u64::from_be_bytes(title_id);
    let Some(platform) = Platform::of(title_id) else {
        return Ok(None);
    };
    // The title version sits at 0x9C in the header, the title ID ended at 0x54.
    reader.seek_relative(0x48)?;
    let mut version = [0; 2];
    reader.read_exact(&mut version)?;
    Ok(Some((platform, title_id, u16::from_be_bytes(version))))
}

/// The title folder of a unit [`group_titles`] built. `collect_units` only
/// groups `.cue` and `.gdi` sheets, so a set under any other sheet is one.
pub(super) fn title_dir(unit: &DatUnit) -> Option<&Path> {
    match unit {
        DatUnit::CueSet { cue, .. }
            if !matches!(
                super::ext_of(cue).to_ascii_lowercase().as_str(),
                "cue" | "gdi"
            ) =>
        {
            cue.parent()
        }
        _ => None,
    }
}

/// A CDN title in a folder, found by [`probe_folder`].
pub(super) struct FolderTitle {
    pub(super) tmd_path: PathBuf,
    /// Every other file the conversion reads: the ticket and the contents
    /// the TMD lists, and for a Wii U title also their `.h3` hashes and
    /// `title.cert`.
    pub(super) files: Vec<PathBuf>,
}

/// Probes the direct children of `dir` for a CDN title. The Wii U picker
/// takes the TMD, its names holding the 3DS and Wii ones, and the title ID
/// in its header picks the platform: a 3DS title is read as the 3DS
/// conversion reads it, a Wii U title claims exactly what its `.wua` packs,
/// and a Wii title exactly what its `.wad` reads. `None` when no file is a
/// TMD, its title is for another console, a Wii U title's first content is
/// missing, or a Wii title has none of its contents.
///
/// # Errors
/// Errors when `dir` cannot be listed or the TMD or ticket cannot be read,
/// is oversized, or is malformed.
pub(super) fn probe_folder(dir: &Path) -> Result<Option<FolderTitle>> {
    let names = file_names(dir)?;
    let Some(picked) = pick_nus_names(&names) else {
        return Ok(None);
    };
    let tmd_path = dir.join(picked.tmd);
    let packed = match tmd_platform(&tmd_path)? {
        Some((Platform::Ctr, ..)) => {
            return Ok(probe_cdn_title(dir)?.map(|title| FolderTitle {
                tmd_path: title.tmd_path,
                files: title
                    .ticket_path
                    .into_iter()
                    .chain(title.content_paths)
                    .collect(),
            }));
        }
        Some((Platform::Wup, ..)) => packed_names(&names, &picked, &read_tmd_file(&tmd_path)?),
        Some((Platform::Rvl, ..)) => wad_names(&names, &picked, &read_wii_tmd(&tmd_path)?),
        None => None,
    };
    Ok(packed.map(|packed| FolderTitle {
        files: packed
            .into_iter()
            .filter(|&name| name != picked.tmd)
            .map(|name| dir.join(name))
            .collect(),
        tmd_path,
    }))
}

/// Replaces the files of each CDN title folder (a folder whose direct
/// children hold a 3DS, Wii U, or Wii TMD) with one unit at the position of its
/// first file, claiming exactly the files [`probe_folder`] says the
/// conversion reads. Other folders keep their files as they were. Returns the
/// warnings for folders whose TMD could not be read or whose metadata is
/// oversized.
///
/// # Errors
/// Only [`Cancelled`].
pub(super) fn group_titles(
    units: Vec<DatUnit>,
    cancel: &CancelToken,
) -> Result<(Vec<DatUnit>, Vec<String>)> {
    let dirs: BTreeSet<&Path> = units
        .iter()
        .filter_map(|unit| match unit {
            DatUnit::File(path)
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| pick_nus_names(&[name]).is_some()) =>
            {
                path.parent()
            }
            _ => None,
        })
        .collect();
    let mut warnings = Vec::new();
    let mut sets = Vec::new();
    let mut owner: HashMap<PathBuf, usize> = HashMap::new();
    for dir in dirs {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let title = match probe_folder(dir) {
            Ok(Some(title)) => title,
            Ok(None) => continue,
            Err(err) => {
                warnings.push(format!("{}: {err:#}", dir.display()));
                continue;
            }
        };
        for path in std::iter::once(&title.tmd_path).chain(&title.files) {
            owner.insert(path.clone(), sets.len());
        }
        sets.push(Some(DatUnit::CueSet {
            cue: title.tmd_path,
            bins: title.files,
        }));
    }
    if sets.is_empty() {
        return Ok((units, warnings));
    }
    let mut grouped = Vec::with_capacity(units.len());
    for unit in units {
        let set = match &unit {
            DatUnit::File(path) => owner.get(path).copied(),
            DatUnit::CueSet { .. } => None,
        };
        match set {
            Some(set) => grouped.extend(sets[set].take()),
            None => grouped.push(unit),
        }
    }
    Ok((grouped, warnings))
}

/// The listing of an archive holding one CDN title and the positions of
/// the title's entries in it, each once.
pub(super) struct ArchivedTitle {
    members: Vec<ArchiveMember>,
    claimed: Vec<usize>,
    pub(super) platform: Platform,
    pub(super) title_id: u64,
    pub(super) version: u16,
}

/// What an archive holds in CDN titles.
pub(super) enum ArchiveProbe {
    /// No 3DS, Wii U, or Wii title among the first two TMDs.
    NotCdn,
    One(ArchivedTitle),
    /// A title next to another title of any console; one archive converts
    /// only one.
    Several,
}

/// Finds the CDN titles in the archive at `path`: every folder (or the
/// root) whose entries hold a TMD, picked, read, and claimed the way
/// [`probe_folder`] does it for a title folder. Only the TMD entries are
/// extracted, one at a time, and the search stops at the second TMD,
/// whatever console its title is for.
///
/// # Errors
/// Errors when the archive cannot be listed, a TMD or 3DS or Wii ticket
/// entry is oversized, a TMD cannot be extracted or parsed, or `cancel` fires.
pub(super) fn probe_archive(path: &Path, cancel: &CancelToken) -> Result<ArchiveProbe> {
    let members = list_members_with(path, cancel)?;
    let mut folders: BTreeMap<&str, Vec<(&str, usize)>> = BTreeMap::new();
    for (index, member) in members.iter().enumerate() {
        let (folder, name) = member.name.rsplit_once('/').unwrap_or(("", &member.name));
        folders.entry(folder).or_default().push((name, index));
    }
    let mut titles = Vec::new();
    let mut tmds = 0;
    for files in folders.values_mut() {
        if tmds == 2 {
            break;
        }
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        files.sort();
        let names: Vec<&str> = files.iter().map(|&(name, _)| name).collect();
        let index_of = |name: &str| {
            let at = files.partition_point(|&(file, _)| file < name);
            files
                .get(at)
                .filter(|&&(file, _)| file == name)
                .map(|&(_, index)| index)
        };
        let Some(picked) = pick_nus_names(&names) else {
            continue;
        };
        tmds += 1;
        let tmd_index = index_of(picked.tmd).expect("the TMD was picked from these files");
        check_metadata_size(Path::new(&members[tmd_index].name), members[tmd_index].size)?;
        let staged = extract_flat(path, &members, &[tmd_index], cancel)?;
        let tmd_path = staged.path().join(picked.tmd);
        let mut claimed = BTreeSet::from([tmd_index]);
        let (platform, title_id, version) = match tmd_platform(&tmd_path)? {
            Some((Platform::Ctr, ..)) => {
                let mut reader = std::io::BufReader::new(std::fs::File::open(&tmd_path)?);
                let Some(tmd_title) = read_tmd_title(&mut reader)? else {
                    continue;
                };
                if let Some(ticket) = names
                    .iter()
                    .find(|name| is_ticket_file(Path::new(name)))
                    .and_then(|name| index_of(name))
                {
                    check_metadata_size(Path::new(&members[ticket].name), members[ticket].size)?;
                    claimed.insert(ticket);
                }
                claimed.extend(
                    tmd_title
                        .content_ids
                        .iter()
                        .filter_map(|id| index_of(&format!("{id:08x}"))),
                );
                (Platform::Ctr, tmd_title.title_id, tmd_title.version)
            }
            Some((Platform::Wup, ..)) => {
                let tmd = read_tmd_file(&tmd_path)?;
                let Some(packed) = packed_names(&names, &picked, &tmd) else {
                    continue;
                };
                // A name the archive holds twice is read once; its twin stays.
                claimed.extend(packed.into_iter().filter_map(index_of));
                (Platform::Wup, tmd.title_id, tmd.title_version)
            }
            Some((Platform::Rvl, ..)) => {
                let tmd = read_wii_tmd(&tmd_path)?;
                let Some(packed) = wad_names(&names, &picked, &tmd) else {
                    continue;
                };
                if let Some(ticket) = picked.ticket.and_then(&index_of) {
                    check_metadata_size(Path::new(&members[ticket].name), members[ticket].size)?;
                }
                claimed.extend(packed.into_iter().filter_map(index_of));
                (Platform::Rvl, tmd.title_id, tmd.title_version)
            }
            None => continue,
        };
        titles.push((claimed.into_iter().collect(), platform, title_id, version));
    }
    Ok(match (titles.len(), tmds) {
        (0, _) => ArchiveProbe::NotCdn,
        (1, 1) => {
            let (claimed, platform, title_id, version) = titles.swap_remove(0);
            ArchiveProbe::One(ArchivedTitle {
                members,
                claimed,
                platform,
                title_id,
                version,
            })
        }
        _ => ArchiveProbe::Several,
    })
}

/// The title ID and version of the 3DS CDN title a unit converts: read
/// from its folder's TMD, or from the TMD in its archive.
///
/// # Errors
/// Errors when the TMD cannot be read or no longer holds one 3DS title.
pub(super) fn unit_title(unit: &DatUnit, cancel: &CancelToken) -> Result<(u64, u16)> {
    let title = match unit {
        DatUnit::CueSet { cue, .. } => {
            let mut reader = std::io::BufReader::new(std::fs::File::open(cue)?);
            read_tmd_title(&mut reader)?.map(|tmd| (tmd.title_id, tmd.version))
        }
        DatUnit::File(path) => match probe_archive(path, cancel)? {
            ArchiveProbe::One(title) if title.platform == Platform::Ctr => {
                Some((title.title_id, title.version))
            }
            _ => None,
        },
    };
    title.ok_or_else(|| Platform::Ctr.no_title(unit.display_path()))
}

/// Extracts the one CDN title of the archive at `path` flat into a temp
/// folder the conversion reads, removed when the result drops. With
/// `count`, also says whether the title claims every entry, as
/// [`claims_every_entry`] does.
///
/// # Errors
/// Errors naming the archive, before extracting anything, when it holds no
/// `platform` CDN title or several titles, and as [`probe_archive`],
/// [`extract_flat`], and [`entry_count_without_junk`] do.
pub(crate) async fn stage_archive(
    path: &Path,
    count: bool,
    platform: Platform,
    cancel: &CancelToken,
) -> Result<(ResolvedInput, Option<bool>)> {
    let path = path.to_path_buf();
    let token = cancel.clone();
    tokio::task::spawn_blocking(move || {
        let title = match probe_archive(&path, &token)? {
            ArchiveProbe::One(title) if title.platform == platform => title,
            ArchiveProbe::One(_) | ArchiveProbe::NotCdn => return Err(platform.no_title(&path)),
            ArchiveProbe::Several => bail!(
                "{} holds several CDN titles; an archive converts only one",
                path.display()
            ),
        };
        let staged = extract_flat(&path, &title.members, &title.claimed, &token)?;
        let claims = count
            .then(|| title.claims_every_entry(&path, &token))
            .transpose()?;
        Ok((staged, claims))
    })
    .await?
    .map_err(|err| crate::util::archive::cancelled_or(err, cancel))
}

/// Whether the CDN title in the archive at `path` claims every entry apart
/// from directories and OS junk, so removing the archive loses nothing else.
///
/// # Errors
/// As [`probe_archive`] and [`entry_count_without_junk`].
pub(super) fn claims_every_entry(path: &Path) -> Result<bool> {
    let cancel = CancelToken::new();
    let ArchiveProbe::One(title) = probe_archive(path, &cancel)? else {
        return Ok(false);
    };
    title.claims_every_entry(path, &cancel)
}

impl ArchivedTitle {
    /// Whether this title claims every entry of its archive at `path` apart
    /// from directories and OS junk. The claimed entries are distinct, so
    /// matching the count matches the set.
    fn claims_every_entry(&self, path: &Path, cancel: &CancelToken) -> Result<bool> {
        Ok(entry_count_without_junk(path, cancel)? == self.claimed.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::ctr::test_fixtures::write_cdn_title;
    use std::io::Write;

    const BASE_TID: u64 = 0x0004_0000_0003_0000;

    fn files_of(dir: &Path) -> Vec<DatUnit> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        files.sort();
        files.into_iter().map(DatUnit::File).collect()
    }

    #[test]
    fn title_ids_pick_their_platform() {
        for (title_id, platform) in [
            (0x0001_0001_5241_4241, Some(Platform::Rvl)),
            (0x0000_0001_0000_0002, Some(Platform::Rvl)),
            (0x0000_0007_0000_0002, Some(Platform::Rvl)),
            (BASE_TID, Some(Platform::Ctr)),
            (0x0005_0000_1010_1000, Some(Platform::Wup)),
            (0x0003_0004_4B42_4F41, None),
            (0x0000_0000_0000_0000, None),
            (0x0000_0002_0000_0001, None),
        ] {
            assert_eq!(Platform::of(title_id), platform, "{title_id:016x}");
        }
    }

    #[test]
    fn tmd_platform_reads_the_title_id_and_version() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Update");
        write_cdn_title(&dir, 0x0004_000E_0003_0000);
        assert_eq!(
            tmd_platform(&dir.join("tmd")).unwrap(),
            Some((Platform::Ctr, 0x0004_000E_0003_0000, 0x0100))
        );
    }

    /// A ticket larger than any real one is never read whole later: the
    /// folder keeps its files as they were and the run is told why.
    #[test]
    fn an_oversized_ticket_leaves_the_folder_ungrouped() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Game");
        write_cdn_title(&dir, BASE_TID);
        std::fs::OpenOptions::new()
            .write(true)
            .open(dir.join("cetk"))
            .unwrap()
            .set_len(5 << 20)
            .unwrap();

        let (units, warnings) = group_titles(files_of(&dir), &CancelToken::new()).unwrap();
        assert_eq!(units.len(), 3);
        assert!(units.iter().all(|unit| matches!(unit, DatUnit::File(_))));
        assert_eq!(warnings.len(), 1);
    }

    /// An archive goes with its title only when the title claimed every
    /// entry besides OS junk.
    #[test]
    fn an_archive_with_entries_outside_its_title_is_not_fully_claimed() {
        let tmp = tempfile::tempdir().unwrap();
        let title = tmp.path().join("title");
        write_cdn_title(&title, BASE_TID);
        let zip_title = |path: &Path, extra: &[&str]| {
            let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            for name in ["tmd", "cetk", "00000000"] {
                zip.start_file(format!("Game/{name}"), opts).unwrap();
                zip.write_all(&std::fs::read(title.join(name)).unwrap())
                    .unwrap();
            }
            for name in extra {
                zip.start_file(*name, opts).unwrap();
                zip.write_all(b"x").unwrap();
            }
            zip.finish().unwrap();
        };
        let only = tmp.path().join("only.zip");
        zip_title(&only, &["Game/.DS_Store"]);
        assert!(claims_every_entry(&only).unwrap());
        let more = tmp.path().join("more.zip");
        zip_title(&more, &["readme.txt"]);
        assert!(!claims_every_entry(&more).unwrap());
    }

    /// A 3DS title next to another console's title is one title too many,
    /// and the probe reads no TMD past the second.
    #[test]
    fn an_archive_with_a_3ds_and_another_consoles_title_holds_several() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("mixed.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for (folder, title_id) in [("A", 0x0005_0000_1010_1000), ("B", BASE_TID)] {
            let dir = tmp.path().join(folder);
            write_cdn_title(&dir, title_id);
            for name in ["tmd", "cetk", "00000000"] {
                zip.start_file(format!("{folder}/{name}"), opts).unwrap();
                zip.write_all(&std::fs::read(dir.join(name)).unwrap())
                    .unwrap();
            }
        }
        zip.finish().unwrap();

        let probe = probe_archive(&path, &CancelToken::new()).unwrap();
        assert!(matches!(probe, ArchiveProbe::Several));
    }
}
