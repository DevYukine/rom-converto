//! CDN titles inside archives: the one 3DS, Wii U, or Wii title an archive
//! holds, staged whole for a conversion or in part for `info`.

use crate::nintendo::ctr::{check_metadata_size, is_ticket_file, read_tmd_title};
use crate::nintendo::rvl::info::MAX_BANNER_CONTENT;
use crate::nintendo::rvl::wad::{read_wii_tmd, wad_names};
use crate::nintendo::tmd::{Platform, tmd_platform};
use crate::nintendo::wup::nus::layout::{packed_names, pick_nus_names};
use crate::nintendo::wup::nus::read_tmd_file;
use crate::nintendo::wup::nus::source::NusSource;
use crate::util::archive::{
    ArchiveMember, entry_count_without_junk, extract_flat, extract_flat_into, list_members_with,
};
use crate::util::{CancelToken, Cancelled, ResolvedInput};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The listing of an archive holding one CDN title and the positions of
/// the title's entries in it, each once.
pub(crate) struct ArchivedTitle {
    pub(crate) members: Vec<ArchiveMember>,
    /// Every entry the title converts from.
    pub(crate) claimed: Vec<usize>,
    /// The entries `info` opens first: the TMD, ticket, and content 0.
    head: Vec<usize>,
    pub(crate) platform: Platform,
    pub(crate) title_id: u64,
    pub(crate) version: u16,
}

/// What an archive holds in CDN titles.
pub(crate) enum ArchiveProbe {
    /// No 3DS, Wii U, or Wii title among the first two TMDs.
    NotCdn,
    One(ArchivedTitle),
    /// A title next to another title of any console; one archive converts
    /// only one.
    Several,
}

/// Finds the CDN titles in the archive at `path`: every folder (or the
/// root) whose entries hold a TMD, picked, read, and claimed the way a
/// title folder's files are. Only the TMD entries are extracted, one at a
/// time, and the search stops at the second TMD, whatever console its
/// title is for.
///
/// # Errors
/// Errors when the archive cannot be listed, a TMD or ticket entry is
/// oversized, a TMD cannot be extracted or parsed, or `cancel` fires.
pub(crate) fn probe_archive(path: &Path, cancel: &CancelToken) -> Result<ArchiveProbe> {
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
        let staged = extract_flat(path, &members, &[tmd_index], u64::MAX, cancel)?;
        let tmd_path = staged.path().join(picked.tmd);
        let mut claimed = BTreeSet::from([tmd_index]);
        let mut head = BTreeSet::from([tmd_index]);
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
                    head.insert(ticket);
                }
                claimed.extend(
                    tmd_title
                        .content_ids
                        .iter()
                        .filter_map(|id| index_of(&format!("{id:08x}"))),
                );
                head.extend(
                    tmd_title
                        .content_ids
                        .first()
                        .and_then(|id| index_of(&format!("{id:08x}"))),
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
                // The FST in content 0 names the contents `info` reads next.
                let content0 = tmd.contents.first().and_then(|content| {
                    let id = content.content_id;
                    index_of(&format!("{id:08x}.app")).or_else(|| index_of(&format!("{id:08x}")))
                });
                if let Some(ticket) = picked.ticket.and_then(index_of) {
                    check_metadata_size(Path::new(&members[ticket].name), members[ticket].size)?;
                    head.insert(ticket);
                }
                head.extend(content0);
                (Platform::Wup, tmd.title_id, tmd.title_version)
            }
            Some((Platform::Rvl, ..)) => {
                let tmd = read_wii_tmd(&tmd_path)?;
                let Some(packed) = wad_names(&names, &picked, &tmd) else {
                    continue;
                };
                if let Some(ticket) = picked.ticket.and_then(&index_of) {
                    check_metadata_size(Path::new(&members[ticket].name), members[ticket].size)?;
                    head.insert(ticket);
                }
                claimed.extend(packed.into_iter().filter_map(index_of));
                // Content 0 holds the channel banner.
                head.extend(
                    tmd.contents
                        .iter()
                        .find(|content| content.index == 0)
                        .and_then(|content| {
                            let id = content.content_id;
                            index_of(&format!("{id:08x}"))
                                .or_else(|| index_of(&format!("{id:08x}.app")))
                        }),
                );
                (Platform::Rvl, tmd.title_id, tmd.title_version)
            }
            None => continue,
        };
        titles.push((
            claimed.into_iter().collect(),
            head.into_iter().collect(),
            platform,
            title_id,
            version,
        ));
    }
    Ok(match (titles.len(), tmds) {
        (0, _) => ArchiveProbe::NotCdn,
        (1, 1) => {
            let (claimed, head, platform, title_id, version) = titles.swap_remove(0);
            ArchiveProbe::One(ArchivedTitle {
                members,
                claimed,
                head,
                platform,
                title_id,
                version,
            })
        }
        _ => ArchiveProbe::Several,
    })
}

impl ArchivedTitle {
    /// Whether this title claims every entry of its archive at `path` apart
    /// from directories and OS junk. The claimed entries are distinct, so
    /// matching the count matches the set.
    pub(crate) fn claims_every_entry(&self, path: &Path, cancel: &CancelToken) -> Result<bool> {
        Ok(entry_count_without_junk(path, cancel)? == self.claimed.len())
    }

    /// The bytes of every entry the title claims, as its folder holds them.
    /// The sizes are the archive's word, so the sum saturates.
    pub(crate) fn claimed_bytes(&self) -> u64 {
        self.claimed
            .iter()
            .fold(0, |sum, &i| sum.saturating_add(self.members[i].size))
    }

    /// The claimed entry whose basename is `name`.
    fn claimed_entry(&self, name: &str) -> Option<usize> {
        self.claimed
            .iter()
            .copied()
            .find(|&i| self.members[i].name.rsplit('/').next() == Some(name))
    }

    /// The claimed entries of a Wii U title that hold the files `info` reads,
    /// as the FST in the staged `dir` places them. Empty when the FST does
    /// not read: the read of the staged folder then says why.
    fn wup_meta_entries(&self, dir: &Path) -> BTreeSet<usize> {
        let Ok(source) = NusSource::open(dir) else {
            return BTreeSet::new();
        };
        let Ok(fst) = source.virtual_fs() else {
            return BTreeSet::new();
        };
        // The files the Wii U reader opens, each the first FST entry of its
        // path as that reader resolves it. A crafted FST can list a path in
        // every content, and any other file under `meta/` could sit in a
        // content of its own; both would stage more.
        let clusters: BTreeSet<u16> = [
            "code/app.xml",
            "meta/meta.xml",
            "meta/iconTex.tga",
            "meta/bootTvTex.tga",
        ]
        .into_iter()
        .filter_map(|path| fst.files.iter().find(|file| file.path == path))
        .map(|file| file.cluster_index)
        .collect();
        clusters
            .into_iter()
            .filter_map(|cluster| source.tmd().content_by_index(cluster))
            .filter_map(|content| {
                let id = content.content_id;
                self.claimed_entry(&format!("{id:08x}.app"))
                    .or_else(|| self.claimed_entry(&format!("{id:08x}")))
            })
            .collect()
    }
}

/// The bytes of a content `info` stages from an archived 3DS or Wii U title.
/// A 3DS NCCH header, exheader and ExeFS up to its icon, a DSiWare SRL, a
/// Wii U FST, and the Wii U files `info` reads all fit in it.
pub(crate) const INFO_CONTENT_LIMIT: u64 = 64 << 20;

/// Extracts what `info` reads of the one CDN title in the archive at
/// `path` flat into a temp folder, removed when the result drops: the TMD,
/// ticket, and content 0, plus for a Wii U title the contents that hold its
/// `code/app.xml` and `meta/` files. Each content stops at the bytes its
/// reader can open: [`MAX_BANNER_CONTENT`] for Wii, [`INFO_CONTENT_LIMIT`]
/// otherwise. Every other content stays in the archive, so a large title
/// stages only a little. Also returns the bytes of every entry the title
/// claims, the size its folder would have. `None` when the archive holds no
/// CDN title.
///
/// # Errors
/// Errors naming the archive when it holds several titles, and as
/// [`probe_archive`] and [`extract_flat`] do.
pub(crate) fn stage_title_for_info(
    path: &Path,
    cancel: &CancelToken,
) -> Result<Option<(ResolvedInput, u64)>> {
    let title = match probe_archive(path, cancel)? {
        ArchiveProbe::NotCdn => return Ok(None),
        ArchiveProbe::One(title) => title,
        ArchiveProbe::Several => bail!(
            "{} holds several CDN titles; an archive is read only when it holds one",
            path.display()
        ),
    };
    let limit = match title.platform {
        Platform::Rvl => MAX_BANNER_CONTENT,
        _ => INFO_CONTENT_LIMIT,
    };
    let staged = extract_flat(path, &title.members, &title.head, limit, cancel)?;
    if title.platform == Platform::Wup {
        let more: Vec<usize> = title
            .wup_meta_entries(staged.path())
            .into_iter()
            .filter(|index| !title.head.contains(index))
            .collect();
        if !more.is_empty() {
            extract_flat_into(
                path,
                &title.members,
                &more,
                INFO_CONTENT_LIMIT,
                staged.path(),
                cancel,
            )?;
        }
    }
    Ok(Some((staged, title.claimed_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zips the files of `folder` under `Title/` into `zip_path` and returns
    /// their bytes.
    fn zip_folder(folder: &Path, zip_path: &Path) -> u64 {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(zip_path).unwrap());
        let mut total = 0;
        for entry in std::fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            zip.start_file(
                format!("Title/{name}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            total +=
                std::io::copy(&mut std::fs::File::open(entry.path()).unwrap(), &mut zip).unwrap();
        }
        zip.finish().unwrap();
        total
    }

    #[cfg(feature = "embedded-keys")]
    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    // The fixture encrypts its contents under the embedded keys.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn info_stages_only_the_contents_it_reads() {
        use crate::nintendo::rvl::test_fixtures::{WiiTicketMode, write_wii_cdn_title};

        let dir = tempfile::tempdir().unwrap();
        let title = dir.path().join("title");
        write_wii_cdn_title(&title, 0x0001_0001_5241_4241, WiiTicketMode::Ticket);
        let zip_path = dir.path().join("title.zip");
        let total = zip_folder(&title, &zip_path);

        let (staged, bytes) = stage_title_for_info(&zip_path, &CancelToken::new())
            .unwrap()
            .unwrap();
        // The title holds three contents; only content 0 holds the banner.
        assert_eq!(file_names(staged.path()), ["00000000", "cetk", "tmd"]);
        assert_eq!(bytes, total);
    }

    // The fixture's ticket wraps its title key in the embedded common key.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn wup_info_stages_what_it_reads_without_the_cert() {
        use crate::info::{InfoOptions, InfoResult, read_info};
        use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};

        let dir = tempfile::tempdir().unwrap();
        let title = dir.path().join("title");
        write_wup_cdn_title(&title, 0x0005_0000_1010_2000, WupTicketMode::Ticket, false);
        std::fs::write(title.join("title.cert"), [0u8; 0xA00]).unwrap();
        let zip_path = dir.path().join("title.zip");
        zip_folder(&title, &zip_path);

        let (staged, _) = stage_title_for_info(&zip_path, &CancelToken::new())
            .unwrap()
            .unwrap();
        // Content 1 holds code/app.xml and meta/meta.xml.
        assert_eq!(
            file_names(staged.path()),
            ["00000000.app", "00000001.app", "title.tik", "title.tmd"]
        );
        let opts = InfoOptions::default();
        let from_folder = read_info(&title, &opts).unwrap();
        let InfoResult::Wup(wup) = &from_folder else {
            panic!("not read as Wii U");
        };
        assert!(wup.meta.is_some() && wup.os_version.is_some(), "{wup:?}");
        assert_eq!(
            serde_json::to_value(read_info(staged.path(), &opts).unwrap()).unwrap(),
            serde_json::to_value(&from_folder).unwrap()
        );
    }

    /// An FST listing `meta/meta.xml` in two contents stages only the first,
    /// the one the Wii U reader opens.
    // The fixture's key is derived with the embedded secret.
    #[cfg(feature = "embedded-keys")]
    #[test]
    fn wup_info_stages_only_the_first_content_of_a_path() {
        use crate::nintendo::wup::models::tmd::{WUP_TMD_CONTENT_ENTRY_SIZE, WUP_TMD_HEADER_SIZE};
        use crate::nintendo::wup::nus::fst_parser::{
            FST_CLUSTER_ENTRY_SIZE, FST_FILE_ENTRY_SIZE, FST_HEADER_SIZE,
        };
        use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};
        use crate::nintendo::wup::title_key_derive::derive_title_key;
        use crate::util::aes::{aes128_cbc_decrypt_nopad, aes128_cbc_encrypt_nopad};

        const TID: u64 = 0x0005_0000_1010_2000;
        let dir = tempfile::tempdir().unwrap();
        let title = dir.path().join("title");
        write_wup_cdn_title(&title, TID, WupTicketMode::NoTicketDerivedKey, false);
        // The fixture's FST holds content/hello.bin and meta/meta.xml at
        // entries 5 and 7 in folders 4 and 6, every file in cluster 1. The
        // first becomes a meta/meta.xml too, and the second moves to cluster 2.
        let key = derive_title_key(TID).unwrap();
        let fst_path = title.join("00000000.app");
        let mut fst = std::fs::read(&fst_path).unwrap();
        aes128_cbc_decrypt_nopad(&key, &[0; 16], &mut fst).unwrap();
        let entry =
            |i: usize| FST_HEADER_SIZE + 2 * FST_CLUSTER_ENTRY_SIZE + i * FST_FILE_ENTRY_SIZE;
        fst.copy_within(entry(6)..entry(6) + 4, entry(4));
        fst.copy_within(entry(7)..entry(7) + 4, entry(5));
        fst[entry(7) + 14..entry(7) + 16].copy_from_slice(&2u16.to_be_bytes());
        aes128_cbc_encrypt_nopad(&key, &[0; 16], &mut fst).unwrap();
        std::fs::write(&fst_path, fst).unwrap();
        // The TMD gains content 2, a copy of content 1.
        let tmd_path = title.join("title.tmd");
        let mut tmd = std::fs::read(&tmd_path).unwrap();
        tmd[0x1DE..0x1E0].copy_from_slice(&3u16.to_be_bytes());
        let mut record = tmd[WUP_TMD_HEADER_SIZE + WUP_TMD_CONTENT_ENTRY_SIZE..]
            [..WUP_TMD_CONTENT_ENTRY_SIZE]
            .to_vec();
        record[0..4].copy_from_slice(&2u32.to_be_bytes());
        record[4..6].copy_from_slice(&2u16.to_be_bytes());
        tmd.extend(record);
        std::fs::write(&tmd_path, tmd).unwrap();
        std::fs::copy(title.join("00000001.app"), title.join("00000002.app")).unwrap();
        let zip_path = dir.path().join("title.zip");
        zip_folder(&title, &zip_path);

        let (staged, _) = stage_title_for_info(&zip_path, &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            file_names(staged.path()),
            ["00000000.app", "00000001.app", "title.tmd"]
        );
    }

    #[test]
    fn an_oversized_wup_ticket_is_refused_before_staging() {
        use crate::nintendo::wup::test_fixtures::{WupTicketMode, write_wup_cdn_title};

        let dir = tempfile::tempdir().unwrap();
        let title = dir.path().join("title");
        write_wup_cdn_title(
            &title,
            0x0005_0000_1010_2000,
            WupTicketMode::NoTicketOtherKey,
            false,
        );
        std::fs::write(title.join("title.tik"), vec![0u8; (4 << 20) + 1]).unwrap();
        let zip_path = dir.path().join("title.zip");
        zip_folder(&title, &zip_path);

        let err = stage_title_for_info(&zip_path, &CancelToken::new()).unwrap_err();
        assert!(
            format!("{err:#}").contains("more than a TMD or ticket can be"),
            "{err:#}"
        );
    }

    #[test]
    fn claimed_bytes_saturates_past_u64() {
        let member = |name: &str| ArchiveMember {
            name: name.to_string(),
            size: u64::MAX - 1,
        };
        let title = ArchivedTitle {
            members: vec![member("tmd"), member("00000000")],
            claimed: vec![0, 1],
            head: Vec::new(),
            platform: Platform::Ctr,
            title_id: 0,
            version: 0,
        };
        assert_eq!(title.claimed_bytes(), u64::MAX);
    }
}
