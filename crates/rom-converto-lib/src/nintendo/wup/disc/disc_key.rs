//! Per-disc master key lookup.
//!
//! Wii U optical discs have no universal master key, so each disc has its
//! own 128 bit key. The file passed with `--key` is the only source when
//! given. Otherwise the candidates are `<basis>.key`, `game.key` beside the
//! basis, every `wiiu_disc.keys` and Cemu `keys.txt` in the search folders,
//! the embedded key named by the basis stem and then every embedded key.
//! Every file is read as a disc key list, so a raw 16-byte `game.key`, a hex
//! key and a list of many discs work in each place. Each candidate is checked
//! against the encrypted partition table, and the first that fits wins.

use std::path::{Path, PathBuf};

use crate::keys::disc_list::{disc_basis, parse_key_file, read_searched, stem};
use crate::keys::search::{find_files, read_capped, search_dirs};
use crate::nintendo::wup::disc::embedded_keys::{embedded_key_by_name, embedded_keys};
use crate::nintendo::wup::disc::partition_table::{read_toc_first_block, toc_key_matches};
use crate::nintendo::wup::disc::sector_stream::DiscSectorSource;
use crate::nintendo::wup::error::{WupError, WupResult};

/// The disc key lists looked up in every search folder, in this order.
const DISC_KEY_LISTS: &[&str] = &["wiiu_disc.keys", "keys.txt"];

/// Sixteen byte AES-128 key used for disc-level decryption.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscKey(pub [u8; 16]);

impl DiscKey {
    /// Returns the raw 16 key bytes.
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// Where to look for the master key of one Wii U disc.
#[derive(Debug, Clone, Default)]
pub struct DiscKeySource {
    /// Naming basis for `<basis>.key`; `game.key` is looked up beside it.
    pub basis: PathBuf,
    /// The archive the disc was read from; its stem names the disc too.
    pub archive: Option<PathBuf>,
    /// The file passed with `--key`, read instead of every other source.
    pub file: Option<PathBuf>,
    /// Folders searched for `wiiu_disc.keys` and `keys.txt`.
    pub dirs: Vec<PathBuf>,
}

impl DiscKeySource {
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

/// Resolves the master key of `disc` from `source`.
///
/// Reads the first block of the encrypted partition table once and returns
/// the first candidate that decrypts it. List entries labeled with the
/// basis or archive stem are tried first.
///
/// # Errors
/// [`WupError::Keys`] when the `--key` file cannot be read,
/// [`WupError::DiscKeyNotInFile`] when no key in it fits,
/// [`WupError::DiscKeyMissing`] when no other candidate fits, and errors
/// reading the partition table.
pub fn resolve_disc_key(
    disc: &mut dyn DiscSectorSource,
    source: &DiscKeySource,
) -> WupResult<DiscKey> {
    let first_block = read_toc_first_block(disc)?;
    let fits = |key: &DiscKey| toc_key_matches(&first_block, key);
    let basis_stem = stem(&source.basis);
    let hints: Vec<&str> = [basis_stem, source.archive.as_deref().and_then(stem)]
        .into_iter()
        .flatten()
        .collect();
    if let Some(file) = &source.file {
        return parse_key_file(file, &read_capped(file)?)
            .ordered(&hints)
            .into_iter()
            .map(DiscKey)
            .find(fits)
            .ok_or_else(|| WupError::DiscKeyNotInFile(file.clone()));
    }
    let siblings = [
        source.basis.with_extension("key"),
        source.basis.with_file_name("game.key"),
    ];
    for path in siblings
        .into_iter()
        .chain(find_files(&source.dirs, DISC_KEY_LISTS))
    {
        if let Some(key) = read_searched(&path)
            .and_then(|list| list.ordered(&hints).into_iter().map(DiscKey).find(fits))
        {
            return Ok(key);
        }
    }
    basis_stem
        .and_then(embedded_key_by_name)
        .into_iter()
        .chain(embedded_keys().iter().map(|key| DiscKey(*key)))
        .find(fits)
        .ok_or_else(|| WupError::DiscKeyMissing(source.basis.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeysError;
    use crate::nintendo::wup::disc::partition_table::DECRYPTED_AREA_SIGNATURE;
    use crate::nintendo::wup::disc::sector_stream::SECTOR_SIZE;
    use aes::Aes128;
    use aes::cipher::{BlockModeEncrypt, KeyIvInit};
    use block_padding::NoPadding;
    use cbc::Encryptor;
    use std::fs;

    type Aes128CbcEnc = Encryptor<Aes128>;

    const KEY: [u8; 16] = [0x5A; 16];

    /// Encrypt a sentinel-prefixed plaintext block under `key` with a
    /// zero IV, yielding the ciphertext a real disc's TOC would hold.
    fn sentinel_cipher_block(key: &[u8; 16]) -> [u8; 16] {
        let mut block = [0u8; 16];
        block[0..4].copy_from_slice(&DECRYPTED_AREA_SIGNATURE);
        let iv = [0u8; 16];
        Aes128CbcEnc::new_from_slices(key, &iv)
            .unwrap()
            .encrypt_padded::<NoPadding>(&mut block, 16)
            .unwrap();
        block
    }

    /// Minimal disc whose sector 3 first block is a fixed ciphertext.
    struct MockDisc {
        first_block: [u8; 16],
    }

    impl DiscSectorSource for MockDisc {
        fn total_sectors(&self) -> u64 {
            4
        }
        fn read_sector(&mut self, sector_index: u64, dst: &mut [u8]) -> WupResult<()> {
            assert_eq!(dst.len(), SECTOR_SIZE);
            dst.fill(0);
            if sector_index == 3 {
                dst[..16].copy_from_slice(&self.first_block);
            }
            Ok(())
        }
    }

    fn disc(key: &[u8; 16]) -> MockDisc {
        MockDisc {
            first_block: sentinel_cipher_block(key),
        }
    }

    fn hex(key: &[u8; 16]) -> String {
        hex::encode_upper(key)
    }

    /// A source for `<dir>/game/Game.wud` that searches `<dir>/game` and
    /// `<dir>/keys` only.
    fn setup(dir: &Path) -> DiscKeySource {
        let games = dir.join("game");
        let keys = dir.join("keys");
        fs::create_dir_all(&games).unwrap();
        fs::create_dir_all(&keys).unwrap();
        DiscKeySource {
            basis: games.join("Game.wud"),
            dirs: vec![games, keys],
            ..Default::default()
        }
    }

    fn resolve(key: &[u8; 16], source: &DiscKeySource) -> WupResult<DiscKey> {
        resolve_disc_key(&mut disc(key), source)
    }

    #[test]
    fn toc_key_matches_correct_and_rejects_wrong() {
        let cipher = sentinel_cipher_block(&KEY);
        assert!(toc_key_matches(&cipher, &DiscKey(KEY)));
        assert!(!toc_key_matches(&cipher, &DiscKey([0x5Bu8; 16])));
    }

    #[test]
    fn sibling_key_files_are_read_raw_or_hex() {
        let dir = tempfile::tempdir().unwrap();
        let source = setup(dir.path());

        fs::write(source.basis.with_extension("key"), KEY).unwrap();
        assert_eq!(resolve(&KEY, &source).unwrap(), DiscKey(KEY));

        fs::write(
            source.basis.with_extension("key"),
            format!("{}\n", hex(&KEY).to_lowercase()),
        )
        .unwrap();
        assert_eq!(resolve(&KEY, &source).unwrap(), DiscKey(KEY));

        fs::remove_file(source.basis.with_extension("key")).unwrap();
        fs::write(source.basis.with_file_name("game.key"), KEY).unwrap();
        assert_eq!(resolve(&KEY, &source).unwrap(), DiscKey(KEY));
    }

    #[test]
    fn disc_key_lists_in_the_search_folders_find_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let source = setup(dir.path());
        let other = [0x11; 16];

        fs::write(
            source.dirs[1].join("wiiu_disc.keys"),
            format!(
                "# Wii U disc keys\nOther Game (USA) = {}\nnot a key\nGame = 0x{}\n",
                hex(&other),
                hex(&KEY)
            ),
        )
        .unwrap();
        assert_eq!(resolve(&KEY, &source).unwrap(), DiscKey(KEY));

        // Cemu keys.txt: one key per line, `#` starts a comment.
        fs::remove_file(source.dirs[1].join("wiiu_disc.keys")).unwrap();
        fs::write(
            source.dirs[1].join("keys.txt"),
            format!(
                "# this file contains keys needed for decryption\n{} # other game\n{}\n",
                hex(&other).to_lowercase(),
                hex(&KEY).to_lowercase()
            ),
        )
        .unwrap();
        assert_eq!(resolve(&KEY, &source).unwrap(), DiscKey(KEY));
        assert_eq!(resolve(&other, &source).unwrap(), DiscKey(other));
    }

    #[test]
    fn stale_siblings_fall_through_to_a_list() {
        let dir = tempfile::tempdir().unwrap();
        let source = setup(dir.path());
        fs::write(source.basis.with_extension("key"), [0x01; 16]).unwrap();
        fs::write(source.basis.with_file_name("game.key"), [0x02; 16]).unwrap();
        fs::write(
            source.dirs[1].join("wiiu_disc.keys"),
            format!("{}\n", hex(&KEY)),
        )
        .unwrap();
        assert_eq!(resolve(&KEY, &source).unwrap(), DiscKey(KEY));
    }

    #[test]
    fn missing_override_errors_instead_of_using_the_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = setup(dir.path());
        fs::write(source.basis.with_file_name("game.key"), KEY).unwrap();
        let bogus = dir.path().join("does_not_exist.key");
        source.file = Some(bogus.clone());

        let err = resolve(&KEY, &source).unwrap_err();
        assert!(
            matches!(&err, WupError::Keys(KeysError::Missing(p)) if *p == bogus),
            "{err}"
        );
    }

    #[test]
    fn key_file_that_does_not_fit_errors_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut source = setup(dir.path());
        fs::write(source.basis.with_extension("key"), KEY).unwrap();
        let file = dir.path().join("mine.key");
        source.file = Some(file.clone());

        // A single key that fails the check, then a list without a match.
        for contents in [
            vec![0x99; 16],
            format!("Game = {}\n{}\n", hex(&[0x98; 16]), hex(&[0x97; 16])).into_bytes(),
        ] {
            fs::write(&file, contents).unwrap();
            let err = resolve(&KEY, &source).unwrap_err();
            assert!(
                matches!(&err, WupError::DiscKeyNotInFile(p) if *p == file),
                "{err}"
            );
            assert!(err.to_string().contains(&file.display().to_string()));
        }

        fs::write(&file, format!("{}\n{}\n", hex(&[0x99; 16]), hex(&KEY))).unwrap();
        assert_eq!(resolve(&KEY, &source).unwrap(), DiscKey(KEY));
    }

    #[test]
    fn an_archive_member_finds_its_key_beside_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("Game (Disc).zip");
        let staged = dir.path().join("tmp/Game.wud");
        fs::create_dir_all(staged.parent().unwrap()).unwrap();
        fs::write(staged.with_extension("key"), [0x01; 16]).unwrap();
        fs::write(dir.path().join("Game.key"), KEY).unwrap();

        let mut source = DiscKeySource::new(&zip, &staged, None);
        assert_eq!(source.basis, dir.path().join("Game.wud"));
        assert_eq!(source.archive.as_deref(), Some(zip.as_path()));
        assert_eq!(source.dirs.first(), Some(&dir.path().to_path_buf()));
        source.dirs.truncate(1);
        assert_eq!(resolve(&KEY, &source).unwrap(), DiscKey(KEY));
    }

    #[test]
    fn no_key_anywhere_reports_key_missing_for_the_basis() {
        let dir = tempfile::tempdir().unwrap();
        let source = setup(dir.path());
        fs::write(source.basis.with_extension("key"), [0x01; 16]).unwrap();

        let err = resolve(&KEY, &source).unwrap_err();
        assert!(
            matches!(&err, WupError::DiscKeyMissing(p) if *p == source.basis),
            "{err}"
        );
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn resolve_probes_embedded_set() {
        let dir = tempfile::tempdir().unwrap();
        let key = embedded_keys()[0];
        // A basis that matches no name forces the probe path.
        let found = resolve(&key, &setup(dir.path())).unwrap();
        assert_eq!(found, DiscKey(key));
    }

    #[cfg(feature = "embedded-keys")]
    #[test]
    fn resolve_matches_by_filename() {
        // 007 Legends (USA) is in the baked set.
        let stem = "007 Legends (USA) (En,Fr)";
        let key = embedded_key_by_name(stem).expect("baked").0;
        let dir = tempfile::tempdir().unwrap();
        let mut source = setup(dir.path());
        source.basis.set_file_name(format!("{stem}.wud"));
        assert_eq!(resolve(&key, &source).unwrap(), DiscKey(key));
    }
}
