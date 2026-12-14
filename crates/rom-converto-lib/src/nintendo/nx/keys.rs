//! `prod.keys` / `title.keys` parser. Key files use ASCII
//! `name = hex` lines, `#` comments and blank lines ignored. NCZ
//! decompression alone could re-encrypt sections from the keys cached
//! in `NCZSECTN`, but every operation here demands a keyfile so the
//! tool stays gated behind console-key ownership.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use crate::keys::KeysError;
use crate::keys::console::holds_switch_key;
use crate::keys::search::{MAX_FILE_LEN, read_capped, search_dirs};
use crate::keys::text::parse_key_file;
use crate::nintendo::nx::error::{NxError, NxResult};

/// The three key area categories an NCA key area entry can be encrypted
/// under, matching the `key_area_key_<kind>_<idx>` prod.keys naming.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum KeyAreaKind {
    Application,
    Ocean,
    System,
}

impl KeyAreaKind {
    fn name(self) -> &'static str {
        match self {
            KeyAreaKind::Application => "application",
            KeyAreaKind::Ocean => "ocean",
            KeyAreaKind::System => "system",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "application" => Some(KeyAreaKind::Application),
            "ocean" => Some(KeyAreaKind::Ocean),
            "system" => Some(KeyAreaKind::System),
            _ => None,
        }
    }
}

/// Keys parsed from a `prod.keys` file (and any merged `title.keys` or
/// inline tickets), indexed the way NCA decryption looks them up: master
/// keys and titlekeks by revision index, key area keys by `(kind, idx)`,
/// and title keys by rights ID.
#[derive(Debug, Default, Clone)]
pub struct KeySet {
    pub header_key: Option<[u8; 32]>,
    pub master_keys: HashMap<u8, [u8; 16]>,
    pub key_area_keys: HashMap<(KeyAreaKind, u8), [u8; 16]>,
    pub titlekeks: HashMap<u8, [u8; 16]>,
    pub title_keys: HashMap<[u8; 16], [u8; 16]>,
    /// Decrypts the CardInfo block of an XCI gamecard header.
    pub xci_header_key: Option<[u8; 16]>,
}

impl KeySet {
    /// Returns the header key used to decrypt NCA headers.
    ///
    /// # Errors
    /// Returns `NxError::MissingKey` if `header_key` was not present in
    /// the loaded keyfile.
    pub fn header_key(&self) -> NxResult<&[u8; 32]> {
        self.header_key.as_ref().ok_or_else(|| NxError::MissingKey {
            name: "header_key".into(),
        })
    }

    /// Returns the key area key for the given area kind and master key
    /// revision index.
    ///
    /// # Errors
    /// Returns `NxError::MissingKey` if no matching entry was loaded.
    pub fn key_area_key(&self, kind: KeyAreaKind, idx: u8) -> NxResult<&[u8; 16]> {
        self.key_area_keys
            .get(&(kind, idx))
            .ok_or_else(|| NxError::MissingKey {
                name: format!("key_area_key_{}_{:02x}", kind.name(), idx),
            })
    }

    /// Returns the master key for the given revision index.
    ///
    /// # Errors
    /// Returns `NxError::MissingKey` if no matching entry was loaded.
    pub fn master_key(&self, idx: u8) -> NxResult<&[u8; 16]> {
        self.master_keys
            .get(&idx)
            .ok_or_else(|| NxError::MissingKey {
                name: format!("master_key_{:02x}", idx),
            })
    }

    /// Returns the titlekek for the given master key revision index, used
    /// to unwrap a ticket's encrypted title key.
    ///
    /// # Errors
    /// Returns `NxError::MissingKey` if no matching entry was loaded.
    pub fn titlekek(&self, idx: u8) -> NxResult<&[u8; 16]> {
        self.titlekeks.get(&idx).ok_or_else(|| NxError::MissingKey {
            name: format!("titlekek_{:02x}", idx),
        })
    }

    /// Returns the encrypted title key registered for the given rights
    /// ID, from a merged `title.keys` file or an inline ticket.
    ///
    /// # Errors
    /// Returns `NxError::MissingKey` if no matching entry was loaded.
    pub fn title_key(&self, rights_id: &[u8; 16]) -> NxResult<&[u8; 16]> {
        self.title_keys
            .get(rights_id)
            .ok_or_else(|| NxError::MissingKey {
                name: format!("title_key for rights_id {}", hex::encode(rights_id)),
            })
    }

    /// Merge a `title.keys` file: each non-comment line is
    /// `<rights_id_hex> = <encrypted_title_key_hex>`, both 16 bytes.
    pub fn merge_title_keys(&mut self, path: &Path) -> NxResult<()> {
        let content = fs::read_to_string(path)?;
        for raw in content.trim_start_matches('\u{feff}').lines() {
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            let (left, right) = match line.split_once('=') {
                Some((l, r)) => (l.trim(), r.trim()),
                None => return Err(NxError::KeyfileParse { line: raw.into() }),
            };
            let rights_id = decode_fixed::<16>("rights_id", left)?;
            let title_key = decode_fixed::<16>("title_key", right)?;
            self.title_keys.insert(rights_id, title_key);
        }
        Ok(())
    }
}

/// File name of the Switch keyset.
const PROD_KEYS: &str = "prod.keys";

/// Returns the folders searched for `prod.keys` for `basis`: the key search
/// folders, then the legacy `~/.switch` and `%USERPROFILE%\.switch`.
pub fn keys_dirs(basis: Option<&Path>) -> Vec<PathBuf> {
    let mut folders = search_dirs(basis);
    folders.extend(dirs::home_dir().map(|home| home.join(".switch")));
    folders.extend(
        std::env::var_os("USERPROFILE").map(|profile| PathBuf::from(profile).join(".switch")),
    );
    folders
}

static LOGGED_KEYSETS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

/// Loads the keyset from `explicit` alone when given, else from the first
/// `prod.keys` in `dirs` (see [`keys_dirs`]). The explicit file skips the
/// search so a typo'd `--keys` flag is loud instead of silently resolving to
/// a different file.
///
/// # Errors
/// [`NxError::KeyfileMissing`] listing every path tried, [`NxError::Keys`]
/// when the file cannot be read or has a malformed line, and
/// [`NxError::InvalidKeyHex`] for a Switch key of the wrong length.
pub fn load_keyset(explicit: Option<&Path>, dirs: &[PathBuf]) -> NxResult<KeySet> {
    let path = find_keys_file(explicit, dirs)
        .ok_or_else(|| NxError::KeyfileMissing(candidate_paths(explicit, dirs)))?;
    // Once per path, so a recursive run does not repeat it.
    if LOGGED_KEYSETS
        .lock()
        .is_ok_and(|mut logged| logged.insert(path.clone()))
    {
        log::info!("using keys from {}", path.display());
    }
    let text = String::from_utf8(read_capped(&path)?)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let mut keyset = KeySet::default();
    for line in parse_key_file(&path, &text)? {
        ingest(&mut keyset, &line.name, &line.value)?;
    }
    Ok(keyset)
}

/// The `prod.keys` file [`load_keyset`] would read: `explicit` when it
/// exists (no fallback), else the first one in `dirs`. A searched file over
/// the 16 MiB key file cap is skipped with a warning.
pub fn find_keys_file(explicit: Option<&Path>, dirs: &[PathBuf]) -> Option<PathBuf> {
    candidate_paths(explicit, dirs).into_iter().find(|path| {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        if explicit.is_none() && meta.is_file() && meta.len() > MAX_FILE_LEN {
            log::warn!("{}; skipped", KeysError::TooLarge(path.clone()));
            return false;
        }
        meta.is_file()
    })
}

/// Returns `keys` unless it is a readable file without a Switch key name
/// (`header_key`, `master_key_*`, `titlekek_*`, `key_area_key_*`). `info`
/// and `organize` also take console key files with `--keys` and search for
/// `prod.keys` past those. A file that cannot be read stays, so loading it
/// reports why.
pub fn switch_keys(keys: Option<&Path>) -> Option<&Path> {
    keys.filter(|path| match read_capped(path) {
        Ok(bytes) => holds_switch_key(path, &bytes),
        Err(_) => true,
    })
}

fn candidate_paths(explicit: Option<&Path>, dirs: &[PathBuf]) -> Vec<PathBuf> {
    match explicit {
        Some(path) => vec![path.to_path_buf()],
        None => dirs.iter().map(|dir| dir.join(PROD_KEYS)).collect(),
    }
}

fn ingest(set: &mut KeySet, key: &str, value: &str) -> NxResult<()> {
    if key == "header_key" {
        set.header_key = Some(decode_fixed::<32>(key, value)?);
        return Ok(());
    }
    if key == "xci_header_key" {
        set.xci_header_key = Some(decode_fixed::<16>(key, value)?);
        return Ok(());
    }
    if let Some(rest) = key.strip_prefix("master_key_") {
        if let Some(idx) = try_parse_index(rest) {
            set.master_keys.insert(idx, decode_fixed::<16>(key, value)?);
        }
        return Ok(());
    }
    if let Some(rest) = key.strip_prefix("titlekek_") {
        if let Some(idx) = try_parse_index(rest) {
            set.titlekeks.insert(idx, decode_fixed::<16>(key, value)?);
        }
        return Ok(());
    }
    if let Some(rest) = key.strip_prefix("key_area_key_")
        && let Some((kind_str, idx_str)) = rest.rsplit_once('_')
        && let Some(kind) = KeyAreaKind::from_name(kind_str)
        && let Some(idx) = try_parse_index(idx_str)
    {
        set.key_area_keys
            .insert((kind, idx), decode_fixed::<16>(key, value)?);
        return Ok(());
    }
    // Unknown keys (eticket_rsa_kek, RSA components, key_area_key_*_source,
    // future suffixes) silently passthrough; only the subset of entries
    // needed for NCA crypto matters here. Real prod.keys files carry many
    // entries that go unused.
    Ok(())
}

fn try_parse_index(hex_idx: &str) -> Option<u8> {
    u8::from_str_radix(hex_idx, 16).ok()
}

fn decode_fixed<const N: usize>(name: &str, value: &str) -> NxResult<[u8; N]> {
    let bytes = hex::decode(value).map_err(|_| NxError::InvalidKeyHex {
        name: name.into(),
        value: value.into(),
    })?;
    if bytes.len() != N {
        return Err(NxError::InvalidKeyHex {
            name: name.into(),
            value: value.into(),
        });
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn strip_comment(line: &str) -> &str {
    match line.find('#') {
        Some(i) => &line[..i],
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeysError;
    use crate::keys::search::search_dirs_from;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn write_keys(content: &str) -> NamedTempFile {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(content.as_bytes()).unwrap();
        f
    }

    #[test]
    fn parses_basic_keys() {
        let f = write_keys(
            "header_key = 00112233445566778899AABBCCDDEEFF112233445566778899AABBCCDDEEFF00\n\
             master_key_00 = 00010203040506070809000102030405\n\
             key_area_key_application_00 = AABBCCDDEEFF00112233445566778899\n\
             xci_header_key = 0F0E0D0C0B0A09080706050403020100\n\
             # comment\n",
        );
        let set = load_keyset(Some(f.path()), &[]).unwrap();
        assert_eq!(
            set.xci_header_key.map(|k| (k[0], k[15])),
            Some((0x0F, 0x00))
        );
        assert_eq!(set.header_key.unwrap()[0], 0x00);
        assert_eq!(set.header_key.unwrap()[1], 0x11);
        assert_eq!(set.master_key(0).unwrap()[0], 0x00);
        assert_eq!(set.master_key(0).unwrap()[15], 0x05);
        assert_eq!(
            set.key_area_key(KeyAreaKind::Application, 0).unwrap()[0],
            0xAA
        );
    }

    #[test]
    fn a_utf8_bom_on_prod_keys_is_ignored() {
        let body = "header_key = 00112233445566778899AABBCCDDEEFF112233445566778899AABBCCDDEEFF00\n\
                    master_key_00 = 00010203040506070809000102030405\n";
        let plain = load_keyset(Some(write_keys(body).path()), &[]).unwrap();
        let bom = load_keyset(Some(write_keys(&format!("\u{feff}{body}")).path()), &[]).unwrap();
        assert_eq!(bom.header_key, plain.header_key);
        assert!(bom.header_key.is_some());
        assert_eq!(bom.master_key(0).unwrap(), plain.master_key(0).unwrap());
    }

    #[test]
    fn a_utf8_bom_on_title_keys_is_ignored() {
        let body = "00112233445566778899AABBCCDDEEFF = 00010203040506070809000102030405\n";
        let rights_id = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD,
            0xEE, 0xFF,
        ];
        let mut plain = KeySet::default();
        plain.merge_title_keys(write_keys(body).path()).unwrap();
        let mut bom = KeySet::default();
        bom.merge_title_keys(write_keys(&format!("\u{feff}{body}")).path())
            .unwrap();
        assert_eq!(
            bom.title_key(&rights_id).unwrap(),
            plain.title_key(&rights_id).unwrap()
        );
    }

    #[test]
    fn rejects_malformed_lines() {
        let f = write_keys("garbage\n");
        let err = load_keyset(Some(f.path()), &[]).unwrap_err();
        assert!(matches!(err, NxError::Keys(KeysError::Syntax { .. })));
    }

    #[test]
    fn rejects_bad_hex_length() {
        let f = write_keys("master_key_00 = 0011\n");
        let err = load_keyset(Some(f.path()), &[]).unwrap_err();
        assert!(matches!(err, NxError::InvalidKeyHex { .. }));
    }

    #[test]
    fn missing_index_returns_descriptive_error() {
        let f = write_keys("master_key_00 = 00010203040506070809000102030405\n");
        let set = load_keyset(Some(f.path()), &[]).unwrap();
        let err = set.master_key(5).unwrap_err();
        assert!(matches!(err, NxError::MissingKey { name } if name == "master_key_05"));
    }

    #[test]
    fn unknown_keys_ignored() {
        let f = write_keys(
            "header_key = 00112233445566778899AABBCCDDEEFF112233445566778899AABBCCDDEEFF00\n\
             eticket_rsa_kek = 00010203040506070809000102030405\n",
        );
        load_keyset(Some(f.path()), &[]).unwrap();
    }

    #[test]
    fn missing_explicit_file_errors_without_searching() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PROD_KEYS), HEADER_KEY_LINE).unwrap();
        let bogus = PathBuf::from("/definitely/not/here/prod.keys");
        let err = load_keyset(Some(&bogus), &[dir.path().to_path_buf()]).unwrap_err();
        match err {
            NxError::KeyfileMissing(paths) => assert_eq!(paths, [bogus]),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn missing_search_lists_every_candidate() {
        let dirs = [PathBuf::from("/nowhere/a"), PathBuf::from("/nowhere/b")];
        match load_keyset(None, &dirs).unwrap_err() {
            NxError::KeyfileMissing(paths) => {
                assert_eq!(paths, [dirs[0].join(PROD_KEYS), dirs[1].join(PROD_KEYS)])
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    const HEADER_KEY_LINE: &str =
        "header_key = 00112233445566778899AABBCCDDEEFF112233445566778899AABBCCDDEEFF00\n";

    #[test]
    fn prod_keys_next_to_the_input_is_found_first() {
        let root = tempfile::tempdir().unwrap();
        let (games, exe) = (root.path().join("games"), root.path().join("exe"));
        for (dir, byte) in [(&games, "11"), (&exe, "22")] {
            std::fs::create_dir(dir).unwrap();
            std::fs::write(
                dir.join(PROD_KEYS),
                format!("master_key_00 = {}\n", byte.repeat(16)),
            )
            .unwrap();
        }
        let input = games.join("game.nsp");
        let dirs = search_dirs_from(Some(&input), Some(&exe), None, None);
        assert_eq!(find_keys_file(None, &dirs), Some(games.join(PROD_KEYS)));
        assert_eq!(
            load_keyset(None, &dirs).unwrap().master_key(0).unwrap(),
            &[0x11; 16]
        );
    }

    #[test]
    fn legacy_switch_folder_comes_after_the_search_folders() {
        let folders = keys_dirs(None);
        let search = search_dirs(None);
        assert_eq!(folders[..search.len()], search[..]);
        if let Some(home) = dirs::home_dir() {
            assert!(folders[search.len()..].contains(&home.join(".switch")));
        }

        let root = tempfile::tempdir().unwrap();
        let (config, legacy) = (root.path().join("config"), root.path().join(".switch"));
        std::fs::create_dir(&config).unwrap();
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join(PROD_KEYS), HEADER_KEY_LINE).unwrap();
        let mut dirs = search_dirs_from(None, None, None, Some(&config));
        dirs.push(legacy.clone());
        assert_eq!(find_keys_file(None, &dirs), Some(legacy.join(PROD_KEYS)));
        std::fs::write(config.join(PROD_KEYS), HEADER_KEY_LINE).unwrap();
        assert_eq!(find_keys_file(None, &dirs), Some(config.join(PROD_KEYS)));
    }

    #[test]
    fn oversized_prod_keys_is_skipped_by_the_search_but_an_error_when_named() {
        let root = tempfile::tempdir().unwrap();
        let (big, small) = (root.path().join("big"), root.path().join("small"));
        std::fs::create_dir(&big).unwrap();
        std::fs::create_dir(&small).unwrap();
        let oversized = big.join(PROD_KEYS);
        std::fs::File::create(&oversized)
            .unwrap()
            .set_len(MAX_FILE_LEN + 1)
            .unwrap();
        std::fs::write(small.join(PROD_KEYS), HEADER_KEY_LINE).unwrap();
        let dirs = [big, small.clone()];

        assert_eq!(find_keys_file(None, &dirs), Some(small.join(PROD_KEYS)));
        assert!(load_keyset(None, &dirs).unwrap().header_key.is_some());
        assert!(matches!(
            load_keyset(Some(&oversized), &dirs),
            Err(NxError::Keys(KeysError::TooLarge(_)))
        ));
    }

    #[test]
    fn section_headers_and_brackets_are_skipped() {
        let f = write_keys(&format!(":AES\n[keys]\n{HEADER_KEY_LINE}"));
        assert!(
            load_keyset(Some(f.path()), &[])
                .unwrap()
                .header_key
                .is_some()
        );
    }

    #[test]
    fn switch_keys_keeps_only_a_switch_keyset() {
        let prod = write_keys(HEADER_KEY_LINE);
        let master = write_keys("master_key_00 = 00010203040506070809000102030405\n");
        let console = write_keys(":AES\nslot0x2CKeyX = 00000000000000000000000000000000\n");
        let missing = Path::new("/definitely/not/here/prod.keys");
        assert_eq!(switch_keys(Some(prod.path())), Some(prod.path()));
        assert_eq!(switch_keys(Some(master.path())), Some(master.path()));
        assert_eq!(switch_keys(Some(console.path())), None);
        assert_eq!(switch_keys(Some(missing)), Some(missing));
        assert_eq!(switch_keys(None), None);
    }
}
