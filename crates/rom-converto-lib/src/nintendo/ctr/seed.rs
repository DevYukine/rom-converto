//! NCCH seed-crypto resolution from local `seeddb.bin` files.
//!
//! The decrypt path (`crate::nintendo::ctr::decrypt`) falls back to
//! Nintendo's CDN when no local seed verifies. The `info` path stays
//! offline: it reports whether a local seed verifies against the NCCH
//! `seedcheck`.

use crate::keys::search::{find_files, read_capped, search_dirs};
use crate::nintendo::ctr::models::ncch_header::NcchHeader;
use crate::nintendo::ctr::models::seeddb::{SeedDatabase, SeedEntry};
use anyhow::Context;
use binrw::BinRead;
use byteorder::{BigEndian, ByteOrder};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// File name of a seed database.
const SEED_DB: &str = "seeddb.bin";

/// A seed database's path and its seeds, or why they could not be read.
type SeedDatabaseFile = (PathBuf, Result<Vec<SeedEntry>, String>);

/// Where one request reads 3DS title seeds from. The default holds no
/// file and no folder, so only the CDN supplies seeds.
#[derive(Debug, Clone, Default)]
pub struct SeedSource {
    /// The `--seeddb` file, read instead of the search; a seed it lacks is
    /// an error, never a CDN fetch.
    pub file: Option<PathBuf>,
    /// Folders searched for `seeddb.bin`, every one found read in order.
    pub dirs: Vec<PathBuf>,
    /// Each database, parsed on first use, or why it could not be.
    databases: OnceLock<Vec<SeedDatabaseFile>>,
}

impl SeedSource {
    /// Seeds for `input`, the path the user passed: `file` alone when
    /// given, else `seeddb.bin` in the [`search_dirs`] of `input`.
    ///
    /// # Errors
    /// `file` is missing, unreadable or not a seed database, checked up front
    /// so a bad `--seeddb` fails even for titles that need no seed.
    pub fn new(input: &Path, file: Option<PathBuf>) -> anyhow::Result<Self> {
        let databases = match &file {
            Some(file) => OnceLock::from(vec![(file.clone(), Ok(read_db(file)?.seeds))]),
            None => OnceLock::new(),
        };
        Ok(Self {
            dirs: search_dirs(Some(input)),
            file,
            databases,
        })
    }

    /// Returns the first local seed for the title `title_id` (big-endian)
    /// that `seedcheck`, the NCCH header field, verifies. Each database is
    /// tried in turn, so a stale entry in one falls through to the next.
    ///
    /// # Errors
    /// For [`Self::file`] only: it is missing, unreadable or not a seed
    /// database. A searched database with such a problem is skipped with a
    /// warning.
    pub(crate) fn local_seed(
        &self,
        title_id: [u8; 8],
        seedcheck: &[u8; 4],
    ) -> anyhow::Result<Option<[u8; 16]>> {
        let key = hex::encode(title_id);
        let mut title_id_le = title_id;
        title_id_le.reverse();
        let check = BigEndian::read_u32(seedcheck);
        for (path, seeds) in self.databases() {
            let seeds = match seeds {
                Ok(seeds) => seeds,
                Err(err) if self.file.is_none() => {
                    log::warn!("skipping seed database {}: {err}", path.display());
                    continue;
                }
                Err(err) => anyhow::bail!("{err}"),
            };
            if let Some(seed) = seeds.iter().find(|seed| seed.key == key)
                && seedcheck_value(&seed.value, &title_id_le) == check
            {
                return Ok(Some(seed.value));
            }
        }
        Ok(None)
    }

    /// The databases to read, parsed once: [`Self::file`] alone, else every
    /// `seeddb.bin` in [`Self::dirs`].
    fn databases(&self) -> &[SeedDatabaseFile] {
        self.databases.get_or_init(|| {
            let files = match &self.file {
                Some(file) => vec![file.clone()],
                None => find_files(&self.dirs, &[SEED_DB]),
            };
            files
                .into_iter()
                .map(|path| {
                    let seeds = read_db(&path)
                        .map(|db| db.seeds)
                        .map_err(|err| format!("{err:#}"));
                    (path, seeds)
                })
                .collect()
        })
    }
}

fn read_db(path: &Path) -> anyhow::Result<SeedDatabase> {
    SeedDatabase::read(&mut Cursor::new(read_capped(path)?))
        .with_context(|| format!("{} is not a seed database", path.display()))
}

/// Outcome of resolving an NCCH's seed from the local seed databases.
pub struct SeedResolution {
    /// A matching seed was present locally and verified against `seedcheck`.
    pub found: bool,
    /// Seed KeyY derived from the base KeyY and the seed, when verified.
    pub derived_key_y: Option<u128>,
}

/// Look up the NCCH's title seed in the local seed databases of `seeds`,
/// verify it against the header's `seedcheck`, and derive the seed KeyY.
/// Never touches the network. Returns `found = false` when no local seed
/// verifies; a `--seeddb` file that cannot be read is logged and counts as
/// no seed.
pub fn resolve_seed_offline(header: &NcchHeader, seeds: &SeedSource) -> SeedResolution {
    // The header stores the title id little-endian.
    let mut title_id = header.titleid;
    title_id.reverse();
    let seed = seeds
        .local_seed(title_id, &header.seedcheck)
        .unwrap_or_else(|err| {
            log::warn!("{err:#}");
            None
        });
    let base_key_y = BigEndian::read_u128(&header.signature[0..16]);
    SeedResolution {
        found: seed.is_some(),
        derived_key_y: seed.map(|seed| derive_seed_key_y(base_key_y, &seed)),
    }
}

/// First 4 bytes (big-endian) of `sha256(seed || title_id_le)`, the value an
/// NCCH stores in its `seedcheck` field.
pub(crate) fn seedcheck_value(seed: &[u8; 16], title_id_le: &[u8; 8]) -> u32 {
    let mut buf = Vec::with_capacity(seed.len() + title_id_le.len());
    buf.extend_from_slice(seed);
    buf.extend_from_slice(title_id_le);
    let sha = sha256::digest(buf);
    hex::decode(&sha[..8])
        .map(|b| BigEndian::read_u32(&b))
        .unwrap_or(0)
}

/// Seed KeyY = first 16 bytes of `sha256(base_key_y || seed)`.
pub(crate) fn derive_seed_key_y(base_key_y: u128, seed: &[u8; 16]) -> u128 {
    let mut buf = Vec::with_capacity(16 + seed.len());
    buf.extend_from_slice(&base_key_y.to_be_bytes());
    buf.extend_from_slice(seed);
    let keystr = sha256::digest(buf);
    hex::decode(&keystr[..32])
        .map(|b| BigEndian::read_u128(&b))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::search::search_dirs_from;
    use crate::nintendo::ctr::test_fixtures::{make_ncch_header_bytes, make_seeddb};

    const TITLE_ID: u64 = 0x0004_0000_0012_3400;
    const RIGHT: [u8; 16] = [0x11; 16];
    const WRONG: [u8; 16] = [0x22; 16];

    fn seedcheck(seed: &[u8; 16]) -> [u8; 4] {
        seedcheck_value(seed, &TITLE_ID.to_le_bytes()).to_be_bytes()
    }

    fn write_seeddb(dir: &Path, entries: &[(u64, [u8; 16])]) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(SEED_DB);
        std::fs::write(&path, make_seeddb(entries)).unwrap();
        path
    }

    #[test]
    fn seeddb_next_to_the_input_resolves_the_seed() {
        let root = tempfile::tempdir().unwrap();
        let games = root.path().join("games");
        write_seeddb(&games, &[(TITLE_ID, RIGHT)]);
        let seeds = SeedSource {
            file: None,
            dirs: search_dirs_from(Some(&games.join("game.cia")), None, None, None),
            ..SeedSource::default()
        };
        let mut header =
            NcchHeader::read(&mut Cursor::new(make_ncch_header_bytes(TITLE_ID))).unwrap();
        header.seedcheck = seedcheck(&RIGHT);

        let res = resolve_seed_offline(&header, &seeds);
        assert!(res.found);
        assert_eq!(res.derived_key_y, Some(derive_seed_key_y(0, &RIGHT)));
        assert!(!resolve_seed_offline(&header, &SeedSource::default()).found);
    }

    #[test]
    fn each_seed_database_is_checked_before_the_next() {
        let root = tempfile::tempdir().unwrap();
        let (input, exe) = (root.path().join("games"), root.path().join("exe"));
        write_seeddb(&input, &[(TITLE_ID, WRONG)]);
        write_seeddb(&exe, &[(TITLE_ID, RIGHT)]);
        let seeds = SeedSource {
            file: None,
            dirs: search_dirs_from(Some(&input), Some(&exe), None, None),
            ..SeedSource::default()
        };

        let id = TITLE_ID.to_be_bytes();
        assert_eq!(
            seeds.local_seed(id, &seedcheck(&RIGHT)).unwrap(),
            Some(RIGHT)
        );
        assert_eq!(
            seeds.local_seed(id, &seedcheck(&WRONG)).unwrap(),
            Some(WRONG)
        );
        assert_eq!(seeds.local_seed(id, &seedcheck(&[0x33; 16])).unwrap(), None);
    }

    #[test]
    fn explicit_seeddb_replaces_the_search() {
        let root = tempfile::tempdir().unwrap();
        let searched = root.path().join("searched");
        write_seeddb(&searched, &[(TITLE_ID, RIGHT)]);
        let file = write_seeddb(&root.path().join("explicit"), &[(TITLE_ID + 1, RIGHT)]);
        let source = |file| SeedSource {
            file: Some(file),
            dirs: vec![searched.clone()],
            ..SeedSource::default()
        };

        let id = TITLE_ID.to_be_bytes();
        assert_eq!(
            source(file).local_seed(id, &seedcheck(&RIGHT)).unwrap(),
            None
        );
        assert!(
            source(root.path().join("missing.bin"))
                .local_seed(id, &seedcheck(&RIGHT))
                .is_err()
        );
    }

    #[test]
    fn each_database_is_parsed_once() {
        let root = tempfile::tempdir().unwrap();
        let path = write_seeddb(root.path(), &[(TITLE_ID, RIGHT)]);
        let seeds = SeedSource {
            dirs: vec![root.path().to_path_buf()],
            ..SeedSource::default()
        };
        let id = TITLE_ID.to_be_bytes();

        assert_eq!(
            seeds.local_seed(id, &seedcheck(&RIGHT)).unwrap(),
            Some(RIGHT)
        );
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            seeds.local_seed(id, &seedcheck(&RIGHT)).unwrap(),
            Some(RIGHT)
        );
    }

    #[test]
    fn new_rejects_a_missing_or_malformed_seeddb_up_front() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("game.cia");
        let good = write_seeddb(root.path(), &[(TITLE_ID, RIGHT)]);
        let bad = root.path().join("bad.bin");
        std::fs::write(&bad, b"xxxx").unwrap();

        assert!(SeedSource::new(&input, None).is_ok());
        assert!(SeedSource::new(&input, Some(good)).is_ok());
        assert!(SeedSource::new(&input, Some(bad)).is_err());
        assert!(SeedSource::new(&input, Some(root.path().join("missing.bin"))).is_err());
    }

    #[test]
    fn seedcheck_matches_self_generated_value() {
        let seed = [0x11u8; 16];
        let title_id_le = [0x00, 0x00, 0x10, 0x10, 0x0E, 0x00, 0x05, 0x00];
        let check = seedcheck_value(&seed, &title_id_le);
        // Recomputing with the same inputs is stable; a different seed differs.
        assert_eq!(check, seedcheck_value(&seed, &title_id_le));
        assert_ne!(check, seedcheck_value(&[0x22u8; 16], &title_id_le));
    }

    #[test]
    fn derive_seed_key_y_is_deterministic_and_mixes_inputs() {
        let seed = [0xABu8; 16];
        let base = 0x0123_4567_89AB_CDEF_0123_4567_89AB_CDEFu128;
        let derived = derive_seed_key_y(base, &seed);
        assert_eq!(derived, derive_seed_key_y(base, &seed));
        assert_ne!(derived, base, "derived KeyY must not equal the base KeyY");
        assert_ne!(derived, derive_seed_key_y(base, &[0xCDu8; 16]));
    }
}
