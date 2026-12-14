//! PS3 disc data key lookup.
//!
//! The file passed with `--key` is the only source when given. Otherwise the
//! candidates are `<basis>.dkey`, `<basis>.key`, every `ps3_disc.keys` in the
//! search folders and the embedded entry for the disc's `TITLE_ID`, in that
//! order. Every file is read as a disc key list, so a hex `.dkey`, a raw
//! 16-byte `.key` and a list of many discs work in each place. The key is
//! used verbatim (no transform) for sector decryption.

use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::keys::disc_list::{
    DiscKeyList, MAX_FILE_KEYS, disc_basis, names_disc, parse_key_file, read_searched, stem,
};
use crate::keys::search::{find_files, read_capped, search_dirs};
use crate::sony::ps3::embedded_keys::embedded_key;
use crate::sony::ps3::error::{Ps3Error, Ps3Result};
use crate::sony::ps3::region::Region;
use crate::util::iso9660::SectorSource;

/// The disc key list looked up in every search folder.
const DISC_KEY_LIST: &str = "ps3_disc.keys";

/// The 16-byte AES-128 data key used to decrypt encrypted sectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ps3Key(pub [u8; 16]);

impl Ps3Key {
    /// The raw 16-byte AES-128 key.
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// Where to look for the data key of one PS3 disc.
#[derive(Debug, Clone, Default)]
pub struct Ps3KeySource {
    /// Naming basis for `<basis>.dkey` and `<basis>.key`.
    pub basis: PathBuf,
    /// The archive the disc was read from; its stem names the disc too.
    pub archive: Option<PathBuf>,
    /// The file passed with `--key`, read instead of every other source.
    pub file: Option<PathBuf>,
    /// Folders searched for `ps3_disc.keys`.
    pub dirs: Vec<PathBuf>,
}

impl Ps3KeySource {
    /// Looks for the key of `disc`, the file read for `input`. The basis is
    /// `input` itself, or for an archive `input`, its folder plus the name
    /// of `disc`. The folders are the [`search_dirs`] of the basis, and
    /// `file` is the `--key` file.
    pub fn new(input: &Path, disc: &Path, file: Option<PathBuf>) -> Self {
        let (basis, archive) = disc_basis(input, disc);
        Self {
            dirs: search_dirs(Some(&basis)),
            basis,
            archive,
            file,
        }
    }
}

/// A disc key to try.
pub(super) struct Candidate {
    pub(super) key: Ps3Key,
    /// Named for this disc: the one key of a file named after it or given
    /// with `--key`, a list entry whose label names it, or the embedded
    /// `TITLE_ID` entry. Only these count without the probe.
    pub(super) targeted: bool,
    /// The one key of a file named after the disc.
    single: bool,
    /// The file the key was read from, shared by every key of that file;
    /// `None` for the embedded entry.
    file: Option<Rc<Path>>,
}

/// Resolves the data key of the PS3 disc `disc` with the encrypted
/// `regions` from `source`, with the file it was read from (`None` for the
/// embedded table).
///
/// The probe reads the encrypted sample sectors once, before any key file,
/// and takes the first candidate that turns one into plaintext. With
/// `skip_probe` only targeted candidates count: the one key of a file named
/// after the disc or given with `--key` wins, and otherwise the targeted
/// keys from lists and the embedded table must agree.
///
/// # Errors
/// [`Ps3Error::Keys`] when the `--key` file cannot be read,
/// [`Ps3Error::AlreadyDecrypted`] when the samples read as plaintext,
/// [`Ps3Error::KeyNotInFile`] when no key in the `--key` file fits,
/// [`Ps3Error::KeyMissing`] when there is no candidate,
/// [`Ps3Error::KeyMismatch`] when none fits, [`Ps3Error::AmbiguousKey`]
/// when targeted keys disagree under `skip_probe`, and I/O errors.
pub(super) fn resolve_ps3_key(
    disc: &File,
    regions: &[Region],
    source: &Ps3KeySource,
    skip_probe: bool,
) -> Ps3Result<(Ps3Key, Option<PathBuf>)> {
    let samples = if skip_probe {
        None
    } else {
        Some(super::encrypted_samples(&mut { disc }, regions)?)
    };
    let candidates = candidates(source, title_id(disc).as_deref())?;
    let found = match samples {
        Some(samples) => pick(source, &candidates, |key| {
            super::key_decrypts_a_sample(&samples, key).is_ok()
        }),
        None => unprobed(source, &candidates),
    }?;
    Ok((found.key, found.file.as_deref().map(Path::to_path_buf)))
}

/// The key `info` reports for the PS3 disc at `path`, found as by
/// [`info_key`].
///
/// # Errors
/// As [`info_key`], plus errors opening the disc or reading its region
/// table. A disc without a valid table has nothing to probe.
pub fn ps3_info_key(path: &Path, source: &Ps3KeySource) -> Ps3Result<Ps3Key> {
    let file = File::open(path)?;
    let regions = match super::read_region_table(&file) {
        Ok((regions, _)) => regions,
        Err(Ps3Error::InvalidRegionTable(_)) => Vec::new(),
        Err(err) => return Err(err),
    };
    info_key(&mut &file, &regions, source, title_id(&file).as_deref())
}

/// The key `info` reports for `disc`, a disc with the encrypted `regions`
/// and `title_id`: the first candidate that turns an encrypted sample into
/// plaintext, as [`resolve_ps3_key`] picks it. Only when there is nothing
/// to probe, such as on a decrypted disc, it is the first targeted
/// candidate.
///
/// # Errors
/// [`Ps3Error::Keys`] when the `--key` file cannot be read,
/// [`Ps3Error::KeyNotInFile`] when no key in it fits,
/// [`Ps3Error::KeyMissing`] when there is no candidate,
/// [`Ps3Error::KeyMismatch`] when none fits, and I/O errors.
pub(super) fn info_key<S: SectorSource>(
    disc: &mut S,
    regions: &[Region],
    source: &Ps3KeySource,
    title_id: Option<&str>,
) -> Ps3Result<Ps3Key> {
    let candidates = candidates(source, title_id)?;
    match super::encrypted_samples(disc, regions) {
        Ok(samples) => pick(source, &candidates, |key| {
            super::key_decrypts_a_sample(&samples, key).is_ok()
        })
        .map(|candidate| candidate.key),
        Err(Ps3Error::AlreadyDecrypted) => candidates
            .into_iter()
            .find(|candidate| candidate.targeted)
            .map(|candidate| candidate.key)
            .ok_or_else(|| not_found(source, true)),
        Err(err) => Err(err),
    }
}

/// The disc's `TITLE_ID` from its plaintext metadata.
pub(super) fn title_id(disc: &File) -> Option<String> {
    let mut src = disc;
    super::info::read_ps3_info_from(&mut src, 0)
        .ok()?
        .0
        .title_id
}

/// Every key candidate for a disc with `title_id`, in the order they are
/// tried.
///
/// # Errors
/// Fails when the `--key` file cannot be read. A searched file that cannot
/// be read is skipped with a warning.
pub(super) fn candidates(
    source: &Ps3KeySource,
    title_id: Option<&str>,
) -> Ps3Result<Vec<Candidate>> {
    let hints: Vec<&str> = [
        title_id,
        stem(&source.basis),
        source.archive.as_deref().and_then(stem),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut out = Vec::new();
    if let Some(file) = &source.file {
        push_file(
            &mut out,
            file,
            &parse_key_file(file, &read_capped(file)?),
            &hints,
            true,
        );
        return Ok(out);
    }
    for ext in ["dkey", "key"] {
        let path = source.basis.with_extension(ext);
        if let Some(list) = read_searched(&path) {
            push_file(&mut out, &path, &list, &hints, false);
        }
    }
    for path in find_files(&source.dirs, &[DISC_KEY_LIST]) {
        if let Some(list) = read_searched(&path) {
            push_list(&mut out, &path, &list, &hints);
        }
    }
    // Each candidate costs a check against the disc, so the found files
    // together get the budget of one file.
    if out.len() > MAX_FILE_KEYS {
        log::warn!(
            "{} disc key candidates found; only the first {MAX_FILE_KEYS} are tried",
            out.len()
        );
        out.truncate(MAX_FILE_KEYS);
    }
    if let Some(key) = title_id.and_then(embedded_key) {
        out.push(Candidate {
            key,
            targeted: true,
            single: false,
            file: None,
        });
    }
    Ok(out)
}

/// The first candidate `accepts` takes, trying each key once.
///
/// # Errors
/// [`Ps3Error::KeyNotInFile`] when the `--key` file holds no accepted key,
/// else [`Ps3Error::KeyMissing`] without any candidate and
/// [`Ps3Error::KeyMismatch`] when none was accepted.
pub(super) fn pick<'a>(
    source: &Ps3KeySource,
    candidates: &'a [Candidate],
    mut accepts: impl FnMut(&Ps3Key) -> bool,
) -> Ps3Result<&'a Candidate> {
    let mut tried = HashSet::new();
    candidates
        .iter()
        .filter(|candidate| tried.insert(candidate.key.0))
        .find(|candidate| accepts(&candidate.key))
        .ok_or_else(|| not_found(source, candidates.is_empty()))
}

/// The candidate a run without the probe uses: the first targeted one when
/// it is the one key of a file named after the disc or given with `--key`,
/// else the targeted key the lists and the embedded table agree on.
fn unprobed<'a>(source: &Ps3KeySource, candidates: &'a [Candidate]) -> Ps3Result<&'a Candidate> {
    let mut targeted = candidates.iter().filter(|candidate| candidate.targeted);
    let first = targeted.next().ok_or_else(|| not_found(source, true))?;
    if !first.single && targeted.any(|candidate| candidate.key != first.key) {
        return Err(Ps3Error::AmbiguousKey);
    }
    Ok(first)
}

/// The error for a disc no candidate fits; `none` means there was no
/// candidate to try.
fn not_found(source: &Ps3KeySource, none: bool) -> Ps3Error {
    match &source.file {
        Some(file) => Ps3Error::KeyNotInFile(file.clone()),
        None if none => Ps3Error::KeyMissing(source.basis.clone()),
        None => Ps3Error::KeyMismatch,
    }
}

/// Adds the keys of the key file `path`, a sibling or the `--key` file
/// (`given`). Its one key is named for the disc when its label names the
/// disc or, without a label, when the file was given or its name names the
/// disc. Any other file is read as a list, so a key labeled for another
/// disc is never taken unchecked.
fn push_file(
    out: &mut Vec<Candidate>,
    path: &Path,
    list: &DiscKeyList,
    hints: &[&str],
    given: bool,
) {
    match list.entries.as_slice() {
        [entry]
            if match entry.label.as_deref() {
                Some(label) => names_disc(label, hints),
                None => given || stem(path).is_some_and(|name| names_disc(name, hints)),
            } =>
        {
            out.push(Candidate {
                key: Ps3Key(entry.key),
                targeted: true,
                single: true,
                file: Some(Rc::from(path)),
            });
        }
        _ => push_list(out, path, list, hints),
    }
}

/// Adds every key of the list `path`, the ones whose label names the disc
/// first.
fn push_list(out: &mut Vec<Candidate>, path: &Path, list: &DiscKeyList, hints: &[&str]) {
    let targeted = list.matching(hints).len();
    let file: Rc<Path> = Rc::from(path);
    out.extend(
        list.ordered(hints)
            .into_iter()
            .enumerate()
            .map(|(i, key)| Candidate {
                key: Ps3Key(key),
                targeted: i < targeted,
                single: false,
                file: Some(file.clone()),
            }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeysError;
    use crate::sony::ps3::SECTOR_SIZE;
    use crate::sony::ps3::crypto::encrypt_sector;
    use crate::sony::ps3::fs::tests::{EBOOT_LBA, LIC_LBA, build_ps3_iso};
    use crate::util::sfo::test_fixtures::{Val, build_sfo};
    use std::fs;

    const TITLE_ID: &str = "BLUS30490";
    const KEY: [u8; 16] = [0x24; 16];

    fn hex(key: &[u8; 16]) -> String {
        hex::encode_upper(key)
    }

    /// A disc whose `PARAM.SFO` holds `title_id` and whose one region
    /// meant to be encrypted, `LIC.DAT` and `EBOOT.BIN`, holds
    /// low-diversity plaintext.
    fn clear_disc(title_id: &'static str) -> Vec<u8> {
        let sfo = build_sfo(&[("TITLE_ID", Val::Str(title_id))]);
        let mut iso = build_ps3_iso(b"sfb-bytes", &sfo);
        iso.resize(iso.len() + SECTOR_SIZE, 0);
        let last = (iso.len() / SECTOR_SIZE) as u32 - 1;
        iso[0..4].copy_from_slice(&2u32.to_be_bytes());
        for (i, v) in [LIC_LBA - 1, EBOOT_LBA + 1, last].iter().enumerate() {
            iso[0x0C + i * 4..0x10 + i * 4].copy_from_slice(&v.to_be_bytes());
        }
        for (i, b) in iso[LIC_LBA as usize * SECTOR_SIZE..(EBOOT_LBA as usize + 1) * SECTOR_SIZE]
            .iter_mut()
            .enumerate()
        {
            *b = (i % 16) as u8;
        }
        iso
    }

    /// [`clear_disc`] with its encrypted region encrypted with `key`.
    fn disc(title_id: &'static str, key: &[u8; 16]) -> Vec<u8> {
        let mut iso = clear_disc(title_id);
        for lba in LIC_LBA..=EBOOT_LBA {
            let at = lba as usize * SECTOR_SIZE;
            encrypt_sector(key, lba, &mut iso[at..at + SECTOR_SIZE]);
        }
        iso
    }

    /// Writes `image` as `<dir>/game/Game.iso` and returns the path plus a
    /// source that searches `<dir>/keys` only.
    fn setup(dir: &Path, image: &[u8]) -> (PathBuf, Ps3KeySource) {
        let games = dir.join("game");
        let keys = dir.join("keys");
        fs::create_dir_all(&games).unwrap();
        fs::create_dir_all(&keys).unwrap();
        let iso = games.join("Game.iso");
        fs::write(&iso, image).unwrap();
        let source = Ps3KeySource {
            basis: iso.clone(),
            dirs: vec![games, keys],
            ..Default::default()
        };
        (iso, source)
    }

    fn write_list(source: &Ps3KeySource, text: &str) {
        fs::write(source.dirs[1].join(DISC_KEY_LIST), text).unwrap();
    }

    fn resolve_from(
        iso: &Path,
        source: &Ps3KeySource,
        skip_probe: bool,
    ) -> Ps3Result<(Ps3Key, Option<PathBuf>)> {
        let file = File::open(iso).unwrap();
        let (regions, _) = crate::sony::ps3::read_region_table(&file).unwrap();
        resolve_ps3_key(&file, &regions, source, skip_probe)
    }

    fn resolve(iso: &Path, source: &Ps3KeySource, skip_probe: bool) -> Ps3Result<Ps3Key> {
        resolve_from(iso, source, skip_probe).map(|(key, _)| key)
    }

    #[test]
    fn list_picks_the_key_that_fits_among_labeled_unlabeled_and_colliding_entries() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, source) = setup(dir.path(), &disc(TITLE_ID, &KEY));

        // Two entries for the TITLE_ID, only the second fits; the
        // unlabeled entries and the other game never do.
        write_list(
            &source,
            &format!(
                "# redump pack\n{}\nBLUS-30490 = {} # bad dump\nOther Game (USA) = {}\nnot a key\nblus30490 = 0x{}\n{} ; spare\n",
                hex(&[0x01; 16]),
                hex(&[0x02; 16]),
                hex(&[0x03; 16]),
                hex(&KEY),
                hex(&[0x04; 16]),
            ),
        );
        assert_eq!(resolve(&iso, &source, false).unwrap(), Ps3Key(KEY));

        // An unlabeled entry fits too, after the labeled ones miss.
        write_list(
            &source,
            &format!(
                "BLUS30490 = {}\nOther Game (USA) = {}\n{}\n",
                hex(&[0x02; 16]),
                hex(&[0x03; 16]),
                hex(&KEY),
            ),
        );
        assert_eq!(resolve(&iso, &source, false).unwrap(), Ps3Key(KEY));

        write_list(&source, &format!("BLUS30490 = {}\n", hex(&[0x02; 16])));
        assert!(matches!(
            resolve(&iso, &source, false),
            Err(Ps3Error::KeyMismatch)
        ));
    }

    #[test]
    fn dkey_and_raw_key_siblings_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, source) = setup(dir.path(), &disc(TITLE_ID, &KEY));

        fs::write(iso.with_extension("dkey"), hex(&KEY).to_lowercase()).unwrap();
        assert_eq!(resolve(&iso, &source, false).unwrap(), Ps3Key(KEY));

        fs::remove_file(iso.with_extension("dkey")).unwrap();
        fs::write(iso.with_extension("key"), KEY).unwrap();
        assert_eq!(resolve(&iso, &source, false).unwrap(), Ps3Key(KEY));

        // A stale .dkey falls through to the .key that fits.
        fs::write(iso.with_extension("dkey"), hex(&[0x99; 16])).unwrap();
        assert_eq!(resolve(&iso, &source, false).unwrap(), Ps3Key(KEY));
    }

    #[test]
    fn the_key_comes_with_the_file_it_was_read_from() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, source) = setup(dir.path(), &disc(TITLE_ID, &KEY));
        let (dkey, key) = (iso.with_extension("dkey"), iso.with_extension("key"));

        // The probe rejects the .dkey and takes the .key.
        fs::write(&dkey, hex(&[0x99; 16])).unwrap();
        fs::write(&key, KEY).unwrap();
        assert_eq!(
            resolve_from(&iso, &source, false).unwrap(),
            (Ps3Key(KEY), Some(key.clone()))
        );

        // Neither sibling fits, the list does.
        fs::write(&key, [0x98; 16]).unwrap();
        write_list(&source, &format!("{}\n", hex(&KEY)));
        assert_eq!(
            resolve_from(&iso, &source, false).unwrap(),
            (Ps3Key(KEY), Some(source.dirs[1].join(DISC_KEY_LIST)))
        );
    }

    #[test]
    fn basis_and_archive_stems_name_the_disc() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, mut source) = setup(dir.path(), &disc("ZZZZ00000", &KEY));
        write_list(
            &source,
            &format!("{}\nGame = {}\n", hex(&[0x01; 16]), hex(&KEY)),
        );
        assert_eq!(resolve(&iso, &source, true).unwrap(), Ps3Key(KEY));

        source.archive = Some(dir.path().join("game/Game (Disc).zip"));
        write_list(
            &source,
            &format!("{}\nGame (Disc) = {}\n", hex(&[0x01; 16]), hex(&KEY)),
        );
        assert_eq!(resolve(&iso, &source, true).unwrap(), Ps3Key(KEY));
    }

    #[test]
    fn new_names_an_archive_member_after_itself_beside_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Game (Disc).zip");
        let staged = dir.path().join("tmp/Game.iso");

        let source = Ps3KeySource::new(&zip, &staged, None);
        assert_eq!(source.basis, dir.path().join("Game.iso"));
        assert_eq!(source.archive, Some(zip));
        assert_eq!(source.dirs.first(), Some(&dir.path().to_path_buf()));

        let source = Ps3KeySource::new(&staged, &staged, None);
        assert_eq!((source.basis, source.archive), (staged, None));
    }

    #[test]
    fn siblings_come_before_lists_and_the_embedded_entry() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, source) = setup(dir.path(), &disc(TITLE_ID, &KEY));
        write_list(&source, &format!("BLUS30490 = {}\n", hex(&[0x02; 16])));
        fs::write(iso.with_extension("key"), [0x01; 16]).unwrap();
        fs::write(iso.with_extension("dkey"), hex(&KEY)).unwrap();

        let keys: Vec<Ps3Key> = candidates(&source, Some(TITLE_ID))
            .unwrap()
            .into_iter()
            .map(|candidate| candidate.key)
            .collect();
        let mut expected = vec![Ps3Key(KEY), Ps3Key([0x01; 16]), Ps3Key([0x02; 16])];
        expected.extend(embedded_key(TITLE_ID));
        assert_eq!(keys, expected);
    }

    #[test]
    fn found_files_share_one_file_budget_and_keep_the_embedded_entry() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, source) = setup(dir.path(), &disc(TITLE_ID, &KEY));
        let list: String = (0..MAX_FILE_KEYS as u128)
            .map(|i| format!("{i:032X}\n"))
            .collect();
        fs::write(iso.with_extension("dkey"), list).unwrap();
        write_list(&source, &format!("{}\n", hex(&KEY)));

        let keys: Vec<Ps3Key> = candidates(&source, Some(TITLE_ID))
            .unwrap()
            .into_iter()
            .map(|candidate| candidate.key)
            .collect();
        let mut expected: Vec<Ps3Key> = (0..MAX_FILE_KEYS as u128)
            .map(|i| Ps3Key(i.to_be_bytes()))
            .collect();
        expected.extend(embedded_key(TITLE_ID));
        assert_eq!(keys, expected);
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn sibling_beats_the_embedded_entry() {
        let embedded = embedded_key(TITLE_ID).expect("embedded entry");
        let dir = tempfile::tempdir().unwrap();
        let (iso, source) = setup(dir.path(), &disc(TITLE_ID, &embedded.0));

        // Alone, the embedded entry decrypts the disc.
        assert_eq!(resolve(&iso, &source, false).unwrap(), embedded);

        // Without the probe a sibling wins over it.
        fs::write(iso.with_extension("dkey"), hex(&KEY)).unwrap();
        assert_eq!(resolve(&iso, &source, true).unwrap(), Ps3Key(KEY));
    }

    #[test]
    fn key_file_replaces_the_search() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, mut source) = setup(dir.path(), &disc(TITLE_ID, &KEY));
        fs::write(iso.with_extension("dkey"), hex(&KEY)).unwrap();
        write_list(&source, &format!("BLUS30490 = {}\n", hex(&KEY)));
        let file = dir.path().join("mine.keys");
        source.file = Some(file.clone());

        let err = resolve(&iso, &source, false).unwrap_err();
        assert!(
            matches!(&err, Ps3Error::Keys(KeysError::Missing(p)) if *p == file),
            "{err}"
        );

        fs::write(&file, format!("{}\n", hex(&[0x99; 16]))).unwrap();
        let err = resolve(&iso, &source, false).unwrap_err();
        assert!(
            matches!(&err, Ps3Error::KeyNotInFile(p) if *p == file),
            "{err}"
        );
        assert!(err.to_string().contains(&file.display().to_string()));

        fs::write(&file, format!("{}\n{}\n", hex(&[0x99; 16]), hex(&KEY))).unwrap();
        assert_eq!(resolve(&iso, &source, false).unwrap(), Ps3Key(KEY));
    }

    #[test]
    fn no_key_anywhere_reports_key_missing_for_the_basis() {
        let dir = tempfile::tempdir().unwrap();
        // A TITLE_ID the embedded table lacks.
        let (iso, source) = setup(dir.path(), &disc("ZZZZ00000", &KEY));

        let err = resolve(&iso, &source, false).unwrap_err();
        assert!(matches!(err, Ps3Error::KeyMissing(p) if p == iso));
    }

    #[test]
    fn skip_probe_uses_the_one_targeted_key() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, source) = setup(dir.path(), &disc("ZZZZ00000", &KEY));

        // Only the labeled entry counts, even though it is listed last.
        write_list(
            &source,
            &format!("{}\nZZZZ-00000 = {}\n", hex(&[0x01; 16]), hex(&[0x02; 16])),
        );
        assert_eq!(resolve(&iso, &source, true).unwrap(), Ps3Key([0x02; 16]));

        write_list(&source, &format!("{}\n", hex(&KEY)));
        assert!(matches!(
            resolve(&iso, &source, true),
            Err(Ps3Error::KeyMissing(_))
        ));
    }

    #[test]
    fn skip_probe_refuses_two_targeted_keys_unless_a_sibling_names_one() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, source) = setup(dir.path(), &disc("ZZZZ00000", &KEY));
        write_list(
            &source,
            &format!(
                "ZZZZ00000 = {}\nZZZZ00000 = {}\n",
                hex(&[0x01; 16]),
                hex(&KEY)
            ),
        );
        assert!(matches!(
            resolve(&iso, &source, true),
            Err(Ps3Error::AmbiguousKey)
        ));
        // The probe still tells them apart.
        assert_eq!(resolve(&iso, &source, false).unwrap(), Ps3Key(KEY));

        fs::write(iso.with_extension("dkey"), hex(&[0x03; 16])).unwrap();
        assert_eq!(resolve(&iso, &source, true).unwrap(), Ps3Key([0x03; 16]));
    }

    #[test]
    fn info_key_is_picked_by_the_probe_and_falls_back_to_the_first_targeted() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, source) = setup(dir.path(), &disc("ZZZZ00000", &KEY));
        let list = format!(
            "ZZZZ00000 = {}\n{}\nZZZZ00000 = {}\n",
            hex(&[0x01; 16]),
            hex(&KEY),
            hex(&[0x02; 16])
        );
        write_list(&source, &list);
        // The unlabeled key decrypts the disc; the labeled ones do not.
        assert_eq!(ps3_info_key(&iso, &source).unwrap(), Ps3Key(KEY));

        // A decrypted disc has nothing to probe.
        let (iso, source) = setup(dir.path(), &clear_disc("ZZZZ00000"));
        write_list(&source, &list);
        assert_eq!(ps3_info_key(&iso, &source).unwrap(), Ps3Key([0x01; 16]));
        write_list(&source, &format!("{}\n", hex(&KEY)));
        assert!(matches!(
            ps3_info_key(&iso, &source),
            Err(Ps3Error::KeyMissing(_))
        ));
    }

    #[test]
    fn a_one_key_file_counts_for_the_disc_only_when_it_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let (iso, mut source) = setup(dir.path(), &disc("ZZZZ00000", &KEY));
        let file = dir.path().join("keys/one.dkey");
        source.file = Some(file.clone());

        // A --key file labeled for another disc is a list entry: the probe
        // still finds it, but it is not used unchecked.
        fs::write(&file, format!("Other Game = {}", hex(&KEY))).unwrap();
        assert_eq!(resolve(&iso, &source, false).unwrap(), Ps3Key(KEY));
        assert!(matches!(
            resolve(&iso, &source, true),
            Err(Ps3Error::KeyNotInFile(_))
        ));

        // The one unlabeled key of a --key file was given for this disc,
        // whatever the file is named.
        fs::write(&file, hex(&[0x04; 16])).unwrap();
        assert_eq!(resolve(&iso, &source, true).unwrap(), Ps3Key([0x04; 16]));

        // Its label or its file name names the disc.
        fs::write(&file, format!("ZZZZ-00000 = {}", hex(&[0x01; 16]))).unwrap();
        assert_eq!(resolve(&iso, &source, true).unwrap(), Ps3Key([0x01; 16]));
        let file = dir.path().join("keys/Game.dkey");
        fs::write(&file, [0x02; 16]).unwrap();
        source.file = Some(file);
        assert_eq!(resolve(&iso, &source, true).unwrap(), Ps3Key([0x02; 16]));

        // A sibling labeled for another disc is not used unchecked either.
        source.file = None;
        fs::write(
            iso.with_extension("dkey"),
            format!("Other Game = {}", hex(&[0x03; 16])),
        )
        .unwrap();
        assert!(matches!(
            resolve(&iso, &source, true),
            Err(Ps3Error::KeyMissing(_))
        ));
    }
}
