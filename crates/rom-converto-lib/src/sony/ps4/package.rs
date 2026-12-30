//! Opens a PS4 `.pkg` down to its files and packs them into a ZArchive.
//!
//! A package keeps its files in two places: the entry table holds what goes
//! under `sce_sys`, such as `param.sfo`, icons and trophies, and the PFS
//! image holds the rest. A package without a PFS image, such as an add-on
//! that only unlocks content, has the entries alone.

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use super::cnt::{self, Cnt, CntPlatform, ENTRY_IMAGE_KEY, ENTRY_KEYS};
use super::crypto::{self, RSA_LEN};
use super::error::{Ps4Error, Ps4Result};
use super::pfs::{ExtentReader, Pfs, PfsTree, XtsReader};
use super::pfsc::PfscReader;
use crate::util::positional_reader::PositionalReader;
use crate::util::worker_pool::parallelism;
use crate::util::{CancelToken, Cancelled, extent_end, is_safe_dirent_name};
use crate::zar::ZarWriter;

/// First entry id that is a file of the title; the ids below hold the
/// package's own digests, keys and tables.
const FIRST_FILE_ENTRY: u32 = 0x0400;
/// `license.info`. Fake-signed packages lock it with a key no tool has, and
/// shadPS4 then reads `license.dat`.
const ENTRY_LICENSE_INFO: u32 = 0x0401;
/// The only key index whose key a package can be opened with.
const ENTRY_KEY_INDEX: u8 = 3;
/// Cap on one entry, to bound what a corrupt table can allocate.
const MAX_ENTRY_BYTES: u64 = 256 << 20;
/// Bit of the header's PFS flags that puts the image's seed into its key.
const PFS_FLAG_SEEDED_KEY: u64 = 1 << 61;

const COPY_BUF_SIZE: usize = 1 << 20;

type ImageReader = ExtentReader<XtsReader<PositionalReader>>;

/// The inner file system image, stored as is or block-compressed.
enum InnerImage {
    Stored(Box<ImageReader>),
    Compressed(Box<PfscReader>),
}

impl Read for InnerImage {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            InnerImage::Stored(reader) => reader.read(buf),
            InnerImage::Compressed(reader) => reader.read(buf),
        }
    }
}

impl Seek for InnerImage {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            InnerImage::Stored(reader) => reader.seek(pos),
            InnerImage::Compressed(reader) => reader.seek(pos),
        }
    }
}

/// An open package with its entries and files listed.
pub(super) struct Package {
    cnt: Cnt,
    keys: EntryKeys,
    /// Archive path of each entry to pack, and its index in the table.
    entries: Vec<(String, usize)>,
    files: Option<(Pfs<InnerImage>, PfsTree)>,
    warnings: Vec<String>,
}

impl Package {
    /// Opens the package at `path` and lists its entries and files.
    /// `entry_key_primes` is the RSA key that opens an encrypted package.
    ///
    /// # Errors
    /// Returns an error if the file is not a whole, fake-signed PS4 package
    /// or a key is missing.
    pub fn open(
        path: &Path,
        entry_key_primes: Option<[u8; RSA_LEN]>,
        cancel: &CancelToken,
    ) -> Ps4Result<Self> {
        match cnt::detect(path).map_err(Ps4Error::Container)? {
            Some(CntPlatform::Ps4) => {}
            Some(CntPlatform::Ps5) | None => return Err(Ps4Error::NotPs4),
        }
        let mut cnt = Cnt::open(path).map_err(Ps4Error::Container)?;
        // Entries past the end of the file are dropped from the table, so a
        // cut-off package has to be caught here.
        if cnt.package_size > cnt.file_size {
            return Err(Ps4Error::Truncated {
                expected: cnt.package_size,
                actual: cnt.file_size,
            });
        }

        let mut keys = EntryKeys {
            primes: entry_key_primes,
            key_3: None,
        };
        let mut warnings = Vec::new();
        let entries = list_entries(&cnt, &mut warnings)?;
        // Fails here, before an output is created, when the key is missing.
        if entries
            .iter()
            .any(|&(_, index)| cnt.entries[index].encrypted)
        {
            keys.key_3(&mut cnt)?;
        }
        let files = if cnt.pfs_image_size == 0 {
            None
        } else {
            let mut pfs = open_files(path, &mut cnt, &mut keys, cancel)?;
            let uroot = pfs.uroot()?;
            let tree = pfs.walk(uroot)?;
            Some((pfs, tree))
        };
        Ok(Self {
            cnt,
            keys,
            entries,
            files,
            warnings,
        })
    }

    /// Entries that were left out, one line each.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Bytes [`Package::pack`] reads, the progress total.
    pub fn total_bytes(&self) -> u64 {
        let entries: u64 = self
            .entries
            .iter()
            .map(|&(_, index)| self.cnt.entries[index].size)
            .sum();
        let files: u64 = self
            .files
            .iter()
            .flat_map(|(_, tree)| &tree.files)
            .map(|file| file.size)
            .sum();
        entries + files
    }

    /// Packs everything into the open output file.
    ///
    /// # Errors
    /// Returns an error when a read or write fails, or when two files share
    /// a path.
    pub fn pack(
        mut self,
        output: File,
        bytes_done: &AtomicU64,
        cancel: &CancelToken,
    ) -> Ps4Result<()> {
        let writer = BufWriter::with_capacity(4 * 1024 * 1024, output);
        let mut zar = ZarWriter::new(writer, parallelism())?;
        for (path, index) in &self.entries {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let data = self.keys.read(&mut self.cnt, *index)?;
            zar.start_file(path)?;
            zar.append_data(&data)?;
            bytes_done.fetch_add(data.len() as u64, Ordering::Relaxed);
        }
        if let Some((mut pfs, tree)) = self.files {
            for dir in tree.dirs {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                zar.make_dir(&dir, true)?;
            }
            let mut buf = vec![0u8; COPY_BUF_SIZE];
            for file in tree.files {
                if cancel.is_cancelled() {
                    return Err(Cancelled.into());
                }
                zar.start_file(&file.path)?;
                pfs.read_file(&file, &mut buf, |chunk| {
                    if cancel.is_cancelled() {
                        return Err(Cancelled.into());
                    }
                    zar.append_data(chunk)?;
                    bytes_done.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                    Ok(())
                })?;
            }
        }
        zar.finish()?;
        Ok(())
    }
}

/// Entry key 3, unwrapped when the first encrypted entry needs it.
struct EntryKeys {
    /// The RSA key that unwraps it.
    primes: Option<[u8; RSA_LEN]>,
    key_3: Option<Vec<u8>>,
}

impl EntryKeys {
    fn key_3(&mut self, cnt: &mut Cnt) -> Ps4Result<&[u8]> {
        if self.key_3.is_none() {
            let primes = self.primes.as_ref().ok_or(Ps4Error::NoEntryKey)?;
            let index = find_entry(cnt, ENTRY_KEYS)?;
            self.key_3 = Some(crypto::entry_key_3(primes, &read_entry(cnt, index)?)?);
        }
        Ok(self.key_3.as_deref().expect("filled above"))
    }

    /// Reads the entry at `index` and decrypts it if needed.
    fn read(&mut self, cnt: &mut Cnt, index: usize) -> Ps4Result<Vec<u8>> {
        let mut data = read_entry(cnt, index)?;
        if cnt.entries[index].encrypted {
            let key = self.key_3(cnt)?;
            crypto::decrypt_entry(&cnt.records[index], key, &mut data)?;
            data.truncate(cnt.entries[index].size as usize);
        }
        Ok(data)
    }
}

fn find_entry(cnt: &Cnt, id: u32) -> Ps4Result<usize> {
    cnt.entries
        .iter()
        .position(|entry| entry.id == id)
        .ok_or(Ps4Error::MissingEntry(id))
}

fn read_entry(cnt: &mut Cnt, index: usize) -> Ps4Result<Vec<u8>> {
    let entry = &cnt.entries[index];
    if entry.size > MAX_ENTRY_BYTES {
        return Err(Ps4Error::EntryTooLarge {
            id: entry.id,
            size: entry.size,
            max: MAX_ENTRY_BYTES,
        });
    }
    Ok(cnt.read_stored(index)?)
}

/// Lists every entry that is a file of the title, as `(archive path, index)`.
/// An entry without a name or a usable key is left out with a warning.
fn list_entries(cnt: &Cnt, warnings: &mut Vec<String>) -> Ps4Result<Vec<(String, usize)>> {
    let mut entries = Vec::new();
    let mut size = 0;
    for (index, entry) in cnt.entries.iter().enumerate() {
        if entry.id < FIRST_FILE_ENTRY {
            continue;
        }
        let Some(name) = entry.name.clone() else {
            warnings.push(format!("left out entry {:#06x}: it has no name", entry.id));
            continue;
        };
        let path = format!("sce_sys/{name}");
        if entry.encrypted && entry.key_index != ENTRY_KEY_INDEX {
            if entry.id != ENTRY_LICENSE_INFO {
                warnings.push(format!(
                    "left out {path:?}: it is encrypted with entry key {}",
                    entry.key_index
                ));
            }
            continue;
        }
        if !name.split('/').all(is_safe_dirent_name) {
            return Err(Ps4Error::UnsafePath(path));
        }
        size += entry.size;
        entries.push((path, index));
    }
    // Entries that share data could pack far more than the package holds.
    if size > cnt.file_size {
        return Err(Ps4Error::EntriesTooLarge {
            size,
            file_size: cnt.file_size,
        });
    }
    Ok(entries)
}

/// Opens the inner file system: the outer image, decrypted, holds it as
/// `pfs_image.dat`.
fn open_files(
    path: &Path,
    cnt: &mut Cnt,
    keys: &mut EntryKeys,
    cancel: &CancelToken,
) -> Ps4Result<Pfs<InnerImage>> {
    let (offset, size) = (cnt.pfs_image_offset, cnt.pfs_image_size);
    if extent_end(offset, size, cnt.file_size).is_none() {
        return Err(Ps4Error::Truncated {
            expected: offset.saturating_add(size),
            actual: cnt.file_size,
        });
    }
    let image = PositionalReader::new(File::open(path)?.into(), offset, size);
    let outer = XtsReader::open(image, size, |seed| {
        let index = find_entry(cnt, ENTRY_IMAGE_KEY)?;
        let key = crypto::file_system_key(&keys.read(cnt, index)?)?;
        let seeded_key = cnt.pfs_flags & PFS_FLAG_SEEDED_KEY != 0;
        Ok(crypto::xts_keys(&key, seed, seeded_key))
    })?;
    let outer_len = outer.len();
    let mut outer = Pfs::open(outer, outer_len, cancel)?;
    let uroot = outer.uroot()?;
    let (reader, len, compressed) = outer.into_file(uroot, "pfs_image.dat")?;
    let (inner, len) = if compressed {
        let reader = PfscReader::open(reader, len)?;
        let len = reader.logical_size();
        (InnerImage::Compressed(Box::new(reader)), len)
    } else {
        (InnerImage::Stored(Box::new(reader)), len)
    };
    Pfs::open(inner, len, cancel)
}
