//! 3DS CDN titles in organize. A title folder's TMD, ticket, and content
//! files form one unit, a [`DatUnit::CueSet`] with the TMD as its sheet, and
//! an archive holding exactly one title is one unit too. Both convert
//! through [`CDN_OP`].

use super::plan::Action;
use crate::dat::units::DatUnit;
use crate::nintendo::ctr::{
    check_metadata_size, is_ticket_file, pick_tmd_file, probe_cdn_title, read_tmd_title,
};
use crate::util::archive::{
    ArchiveMember, entry_count_without_junk, extract_flat, list_members_with,
};
use crate::util::{CancelToken, Cancelled, ResolvedInput};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// The child op a CDN unit converts through.
pub(super) const CDN_OP: &str = "ctr.cdn_to_cia";

/// Whether a plan converts a CDN title.
pub(super) fn is_cdn(action: &Action) -> bool {
    matches!(action, Action::Convert { op, .. } if *op == CDN_OP)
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

/// Replaces the files of each 3DS CDN title folder (a folder whose direct
/// children hold a 3DS TMD) with one unit at the position of its first file,
/// claiming exactly the TMD, the ticket, and the contents the TMD lists.
/// Other folders keep their files as they were. Returns the warnings for
/// folders whose TMD could not be read or whose metadata is oversized.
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
            DatUnit::File(path) if path.file_stem().is_some_and(|stem| stem == "tmd") => {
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
        let title = match probe_cdn_title(dir) {
            Ok(Some(title)) => title,
            Ok(None) => continue,
            Err(err) => {
                warnings.push(format!("{}: {err:#}", dir.display()));
                continue;
            }
        };
        let bins: Vec<PathBuf> = title
            .ticket_path
            .into_iter()
            .chain(title.content_paths)
            .collect();
        for path in std::iter::once(&title.tmd_path).chain(&bins) {
            owner.insert(path.clone(), sets.len());
        }
        sets.push(Some(DatUnit::CueSet {
            cue: title.tmd_path,
            bins,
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

/// The listing of an archive holding one 3DS CDN title and the positions of
/// the title's TMD, ticket, and content entries in it, each once.
pub(super) struct ArchivedTitle {
    members: Vec<ArchiveMember>,
    claimed: Vec<usize>,
    title_id: u64,
    version: u16,
}

/// What an archive holds in 3DS CDN titles.
pub(super) enum ArchiveProbe {
    /// No 3DS title among the first two TMDs.
    NotCdn,
    One(ArchivedTitle),
    /// A 3DS title next to another title of any console; one archive
    /// converts only one.
    Several,
}

/// Finds the 3DS CDN titles in the archive at `path`: every folder (or the
/// root) whose entries hold a TMD, picked and read the way a title folder is.
/// Only the TMD entries are extracted, one at a time, and the search stops
/// at the second TMD, whatever console its title is for.
///
/// # Errors
/// Errors when the archive cannot be listed, a TMD or ticket entry is
/// oversized, a TMD cannot be extracted or parsed, or `cancel` fires.
pub(super) fn probe_archive(path: &Path, cancel: &CancelToken) -> Result<ArchiveProbe> {
    let members = list_members_with(path, cancel)?;
    let mut folders: BTreeMap<&str, Vec<(PathBuf, usize)>> = BTreeMap::new();
    for (index, member) in members.iter().enumerate() {
        let (folder, name) = member.name.rsplit_once('/').unwrap_or(("", &member.name));
        folders
            .entry(folder)
            .or_default()
            .push((PathBuf::from(name), index));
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
        let names: Vec<PathBuf> = files.iter().map(|(name, _)| name.clone()).collect();
        let index_of = |name: &Path| {
            let at = files.partition_point(|(file, _)| file.as_path() < name);
            files
                .get(at)
                .filter(|(file, _)| file == name)
                .map(|&(_, index)| index)
        };
        let Some(tmd) = pick_tmd_file(&names) else {
            continue;
        };
        tmds += 1;
        let tmd_index = index_of(tmd).expect("the TMD was picked from these files");
        check_metadata_size(Path::new(&members[tmd_index].name), members[tmd_index].size)?;
        let staged = extract_flat(path, &members, &[tmd_index], cancel)?;
        let mut reader = std::io::BufReader::new(std::fs::File::open(staged.path().join(tmd))?);
        let Some(tmd_title) = read_tmd_title(&mut reader)? else {
            continue;
        };
        let mut claimed = BTreeSet::from([tmd_index]);
        if let Some(ticket) = names
            .iter()
            .find(|name| is_ticket_file(name))
            .and_then(|name| index_of(name))
        {
            check_metadata_size(Path::new(&members[ticket].name), members[ticket].size)?;
            claimed.insert(ticket);
        }
        claimed.extend(
            tmd_title
                .content_ids
                .iter()
                .filter_map(|id| index_of(Path::new(&format!("{id:08x}")))),
        );
        titles.push((
            claimed.into_iter().collect(),
            tmd_title.title_id,
            tmd_title.version,
        ));
    }
    Ok(match (titles.len(), tmds) {
        (0, _) => ArchiveProbe::NotCdn,
        (1, 1) => {
            let (claimed, title_id, version) = titles.swap_remove(0);
            ArchiveProbe::One(ArchivedTitle {
                members,
                claimed,
                title_id,
                version,
            })
        }
        _ => ArchiveProbe::Several,
    })
}

/// The title ID and version of the CDN title a unit converts: read from its
/// folder's TMD, or from the TMD in its archive.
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
            ArchiveProbe::One(title) => Some((title.title_id, title.version)),
            _ => None,
        },
    };
    title.ok_or_else(|| anyhow::anyhow!("{} holds no 3DS CDN title", unit.display_path().display()))
}

/// Extracts the one CDN title of the archive at `path` flat into a temp
/// folder the conversion reads, removed when the result drops. With
/// `count`, also says whether the title claims every entry, as
/// [`claims_every_entry`] does.
///
/// # Errors
/// Errors naming the archive when it holds no 3DS CDN title or several
/// titles, and as [`probe_archive`], [`extract_flat`], and
/// [`entry_count_without_junk`] do.
pub(crate) async fn stage_archive(
    path: &Path,
    count: bool,
    cancel: &CancelToken,
) -> Result<(ResolvedInput, Option<bool>)> {
    let path = path.to_path_buf();
    let token = cancel.clone();
    tokio::task::spawn_blocking(move || {
        let title = match probe_archive(&path, &token)? {
            ArchiveProbe::One(title) => title,
            ArchiveProbe::NotCdn => bail!("{} holds no 3DS CDN title", path.display()),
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
