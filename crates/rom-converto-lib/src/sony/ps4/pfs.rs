//! Reader for PFS, the PS4 file system a `.pkg` nests twice: an outer image,
//! usually AES-XTS encrypted, holds one file that is the inner image with the
//! game's files.
//!
//! Every integer is little-endian. Block 0 is the superblock, the inode table
//! follows, and a directory is a file of dirent records. Only 32-bit inodes
//! are read, the kind packages use.

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom};

use aes::Aes128;
use aes::cipher::KeyInit;
use xts_mode::{Xts128, get_tweak_default};

use super::error::{Ps4Error, Ps4Result};
use crate::util::bytes::{u16_le, u32_le, u64_le};
use crate::util::positional_reader::seek_target;
use crate::util::{CancelToken, Cancelled, extent_end, is_safe_dirent_name};

const PFS_VERSION: u64 = 1;
const PFS_MAGIC: u64 = 20130315;
const SUPERBLOCK_LEN: usize = 0x380;
const KEY_SEED: std::ops::Range<usize> = 0x370..0x380;

const MODE_SIGNED: u16 = 0x1;
const MODE_64BIT: u16 = 0x2;
const MODE_ENCRYPTED: u16 = 0x4;

const MIN_BLOCK_SIZE: u32 = 0x1000;
const MAX_BLOCK_SIZE: u32 = 32 << 20;
// A block-compressed image inflates its tables from almost nothing, so the
// image size bounds none of these.
/// Cap on the block count, 512 GiB in the smallest blocks.
const MAX_BLOCKS: u64 = 1 << 27;
/// Cap on the inode count, far above any title's file count.
const MAX_INODES: u64 = 1 << 19;
/// Cap on the bytes read from all directories of an image together.
/// Directories can share blocks, so their number bounds no time.
const MAX_DIRECTORY_BYTES: u64 = 4 << 30;
/// Least a directory block counts for against [`MAX_DIRECTORY_BYTES`], since
/// reading any part of a compressed block inflates it whole.
const MIN_DIRECTORY_READ: u64 = 64 << 10;
/// Cap on the memory the listing of one image takes.
const MAX_LISTING_BYTES: usize = 64 << 20;
/// Cap on the runs of contiguous blocks one file is scattered over.
const MAX_BLOCK_RUNS: usize = 1 << 20;

const INODE_COMPRESSED: u32 = 0x1;
const INODE_HEADER_LEN: usize = 0x64;
const DIRECT_BLOCKS: usize = 12;
const BLOCK_POINTERS: usize = DIRECT_BLOCKS + 5;
/// Second direct pointer of a file whose blocks are contiguous.
const CONTIGUOUS: u32 = u32::MAX;

const DIRENT_HEADER_LEN: usize = 0x10;
const DIRENT_FILE: u32 = 2;
const DIRENT_DIRECTORY: u32 = 3;
const DIRENT_SELF: u32 = 4;
const DIRENT_PARENT: u32 = 5;

const XTS_SECTOR: usize = 0x1000;
/// Most decrypted bytes kept at a time.
const XTS_WINDOW: usize = 1 << 20;

fn invalid(what: impl Into<String>) -> Ps4Error {
    Ps4Error::Pfs(what.into())
}

/// `Read + Seek` view that decrypts an AES-XTS image from `encrypted_from` on.
pub(super) struct XtsReader<R> {
    inner: R,
    len: u64,
    cipher: Option<Xts128<Aes128>>,
    encrypted_from: u64,
    window: Vec<u8>,
    window_start: u64,
    /// Bytes read from the window so far.
    served: usize,
    position: u64,
}

impl<R: Read + Seek> XtsReader<R> {
    /// Wraps the PFS image `inner`, `len` bytes long. An image that is not
    /// encrypted passes through, and never asks for `xts_keys`, which gets
    /// the seed in the header and returns the data and tweak keys.
    ///
    /// # Errors
    /// Returns an error when the superblock is invalid or the key is missing.
    pub fn open(
        mut inner: R,
        len: u64,
        xts_keys: impl FnOnce(&[u8]) -> Ps4Result<([u8; 16], [u8; 16])>,
    ) -> Ps4Result<Self> {
        let head = read_superblock(&mut inner)?;
        let superblock = Superblock::parse(&head)?;
        let cipher = if superblock.mode & MODE_ENCRYPTED != 0 {
            let (data, tweak) = xts_keys(&head[KEY_SEED])?;
            Some(Xts128::new(
                Aes128::new(&data.into()),
                Aes128::new(&tweak.into()),
            ))
        } else {
            None
        };
        Ok(Self {
            inner,
            // A partial last sector cannot be decrypted.
            len: len - len % XTS_SECTOR as u64,
            cipher,
            encrypted_from: u64::from(superblock.block_size),
            window: Vec::new(),
            window_start: 0,
            served: 0,
            position: 0,
        })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// Decrypts the sectors that hold the next `wanted` bytes. A read that
    /// goes on where the window ends takes up to twice what was read from it,
    /// so the work stays in proportion to the bytes read in any order.
    fn fill_window(&mut self, wanted: usize) -> io::Result<()> {
        let skip = (self.position % XTS_SECTOR as u64) as usize;
        let start = self.position - skip as u64;
        let mut size = (skip + wanted.min(XTS_WINDOW)).next_multiple_of(XTS_SECTOR);
        if start == self.window_start + self.window.len() as u64 {
            size = size.max((2 * self.served).next_multiple_of(XTS_SECTOR));
        }
        let size = (self.len - start).min(size.min(XTS_WINDOW) as u64) as usize;
        // Emptied first, so a failed read leaves no stale window behind.
        self.window.clear();
        let mut window = std::mem::take(&mut self.window);
        window.resize(size, 0);
        self.inner.seek(SeekFrom::Start(start))?;
        self.inner.read_exact(&mut window)?;
        if let Some(cipher) = &self.cipher {
            let plain = self.encrypted_from.saturating_sub(start).min(size as u64);
            let first = (start + plain) / XTS_SECTOR as u64;
            cipher.decrypt_area(
                &mut window[plain as usize..],
                XTS_SECTOR,
                u128::from(first),
                get_tweak_default,
            );
        }
        self.window = window;
        self.window_start = start;
        self.served = 0;
        Ok(())
    }
}

impl<R: Read + Seek> Read for XtsReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.position >= self.len {
            return Ok(0);
        }
        let in_window = self.window_start..self.window_start + self.window.len() as u64;
        if !in_window.contains(&self.position) {
            self.fill_window(buf.len())?;
        }
        let available = &self.window[(self.position - self.window_start) as usize..];
        let take = available.len().min(buf.len());
        buf[..take].copy_from_slice(&available[..take]);
        self.served += take;
        self.position += take as u64;
        Ok(take)
    }
}

impl<R> Seek for XtsReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.position = seek_target(self.position, self.len, pos)?;
        Ok(self.position)
    }
}

struct Superblock {
    mode: u16,
    block_size: u32,
    inode_count: u64,
    inode_blocks: u64,
    root: u64,
}

impl Superblock {
    fn parse(head: &[u8; SUPERBLOCK_LEN]) -> Ps4Result<Self> {
        if u64_le(head, 0x00) != PFS_VERSION || u64_le(head, 0x08) != PFS_MAGIC {
            return Err(invalid("the superblock has the wrong version or magic"));
        }
        let mode = u16_le(head, 0x1C);
        if mode & MODE_64BIT != 0 {
            return Err(invalid("64-bit inodes are not supported"));
        }
        let block_size = u32_le(head, 0x20);
        if !block_size.is_power_of_two() || !(MIN_BLOCK_SIZE..=MAX_BLOCK_SIZE).contains(&block_size)
        {
            return Err(invalid(format!("block size {block_size} is not supported")));
        }
        Ok(Self {
            mode,
            block_size,
            inode_count: u64_le(head, 0x30),
            inode_blocks: u64_le(head, 0x40),
            root: u64_le(head, 0x48),
        })
    }
}

fn read_superblock(reader: &mut (impl Read + Seek)) -> Ps4Result<[u8; SUPERBLOCK_LEN]> {
    let mut head = [0u8; SUPERBLOCK_LEN];
    reader.seek(SeekFrom::Start(0))?;
    reader.read_exact(&mut head)?;
    Ok(head)
}

#[derive(Clone)]
struct Inode {
    flags: u32,
    /// Stored bytes, the whole PFSC file for a compressed one.
    size: u64,
    block_count: u32,
    /// Twelve direct pointers, then the single and double indirect ones.
    pointers: [u32; BLOCK_POINTERS],
}

impl Inode {
    /// Parses one record. A signed inode has a 0x20-byte signature before
    /// every block pointer.
    fn parse(record: &[u8], pointer_len: usize) -> Self {
        Self {
            flags: u32_le(record, 0x04),
            size: u64_le(record, 0x08),
            block_count: u32_le(record, 0x60),
            pointers: std::array::from_fn(|i| {
                u32_le(record, INODE_HEADER_LEN + (i + 1) * pointer_len - 4)
            }),
        }
    }
}

/// One file of a [`Pfs`], found by [`Pfs::walk`].
#[derive(Debug, Clone)]
pub(super) struct PfsFile {
    /// Path below the walked folder, with forward slashes.
    pub path: String,
    pub size: u64,
    inode: usize,
    first_block: u32,
}

/// The files and folders below one folder.
#[derive(Debug, Default)]
pub(super) struct PfsTree {
    /// Folders, each listed before what it holds.
    pub dirs: Vec<String>,
    /// Files in the order their data is stored.
    pub files: Vec<PfsFile>,
}

struct Dirent {
    name: String,
    inode: usize,
    is_dir: bool,
}

/// An open PFS image.
pub(super) struct Pfs<R> {
    reader: R,
    len: u64,
    block_size: u32,
    /// Bytes per block pointer: 4, or 0x24 when signed.
    pointer_len: usize,
    inodes: Vec<Inode>,
    root: usize,
    cancel: CancelToken,
    /// What is left of [`MAX_DIRECTORY_BYTES`].
    directory_left: u64,
    /// What is left of [`MAX_LISTING_BYTES`].
    pub(super) listing_left: usize,
    /// One bit per block that [`Pfs::read_file`] gave to a file.
    taken: Vec<u64>,
}

impl<R: Read + Seek> Pfs<R> {
    /// Opens the decrypted image `reader`, `len` bytes long, and reads its
    /// inode table. Every read after that stops once `cancel` fires.
    ///
    /// # Errors
    /// Returns [`Ps4Error::Pfs`] when the superblock or inode table is
    /// invalid.
    pub fn open(mut reader: R, len: u64, cancel: &CancelToken) -> Ps4Result<Self> {
        let superblock = Superblock::parse(&read_superblock(&mut reader)?)?;
        let block_size = superblock.block_size;
        let blocks = len.div_ceil(u64::from(block_size));
        if blocks > MAX_BLOCKS {
            return Err(invalid(format!(
                "{blocks} blocks are over the {MAX_BLOCKS} limit"
            )));
        }
        let pointer_len = if superblock.mode & MODE_SIGNED != 0 {
            0x24
        } else {
            4
        };
        let record_len = INODE_HEADER_LEN + BLOCK_POINTERS * pointer_len;
        let per_block = u64::from(block_size) / record_len as u64;

        let table_fits = superblock
            .inode_blocks
            .checked_mul(u64::from(block_size))
            .and_then(|size| extent_end(u64::from(block_size), size, len))
            .is_some();
        if !table_fits
            || superblock.inode_count > superblock.inode_blocks * per_block
            || superblock.root >= superblock.inode_count
        {
            return Err(invalid("the inode table does not fit the image"));
        }
        if superblock.inode_count > MAX_INODES {
            return Err(invalid(format!(
                "{} inodes are over the {MAX_INODES} limit",
                superblock.inode_count
            )));
        }

        let mut inodes = Vec::with_capacity(superblock.inode_count as usize);
        let mut block = vec![0u8; block_size as usize];
        reader.seek(SeekFrom::Start(u64::from(block_size)))?;
        while inodes.len() < superblock.inode_count as usize {
            reader.read_exact(&mut block)?;
            let left = superblock.inode_count as usize - inodes.len();
            inodes.extend(
                block
                    .chunks_exact(record_len)
                    .take(left)
                    .map(|record| Inode::parse(record, pointer_len)),
            );
        }

        Ok(Self {
            reader,
            len,
            block_size,
            pointer_len,
            inodes,
            root: superblock.root as usize,
            cancel: cancel.clone(),
            directory_left: MAX_DIRECTORY_BYTES,
            listing_left: MAX_LISTING_BYTES,
            taken: vec![0; blocks.div_ceil(64) as usize],
        })
    }

    fn inode(&self, index: usize) -> Ps4Result<&Inode> {
        self.inodes
            .get(index)
            .ok_or_else(|| invalid(format!("inode {index} does not exist")))
    }

    fn read_block(&mut self, block: u32, buf: &mut [u8]) -> Ps4Result<()> {
        if self.cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let offset = u64::from(block) * u64::from(self.block_size);
        if extent_end(offset, buf.len() as u64, self.len).is_none() {
            return Err(invalid(format!("block {block} is past the end")));
        }
        self.reader.seek(SeekFrom::Start(offset))?;
        self.reader.read_exact(buf)?;
        Ok(())
    }

    /// Resolves the physical block of every block of `inode`, as runs of
    /// `(first block, count)`.
    fn block_runs(&mut self, index: usize) -> Ps4Result<Vec<(u32, u32)>> {
        let inode = self.inode(index)?.clone();
        let count = inode.size.div_ceil(u64::from(self.block_size));
        if count > u64::from(inode.block_count) || count > self.len / u64::from(self.block_size) {
            return Err(invalid(format!("inode {index} has too few blocks")));
        }
        let count = count as u32;
        if count == 0 {
            return Ok(Vec::new());
        }
        if inode.pointers[1] == CONTIGUOUS {
            return Ok(vec![(inode.pointers[0], count)]);
        }

        let mut runs = BlockRuns {
            runs: Vec::new(),
            left: count,
        };
        runs.extend(inode.pointers[..DIRECT_BLOCKS].iter().copied())?;
        if runs.left > 0 {
            let single = self.indirect_block(inode.pointers[DIRECT_BLOCKS])?;
            runs.extend(single)?;
        }
        if runs.left > 0 {
            for pointer in self.indirect_block(inode.pointers[DIRECT_BLOCKS + 1])? {
                if runs.left == 0 {
                    break;
                }
                let block = self.indirect_block(pointer)?;
                runs.extend(block)?;
            }
        }
        if runs.left > 0 {
            return Err(invalid(format!("inode {index} is too large")));
        }
        Ok(runs.runs)
    }

    /// Reads the block pointers that `block` holds.
    fn indirect_block(&mut self, block: u32) -> Ps4Result<Vec<u32>> {
        let mut data = vec![0u8; self.block_size as usize];
        self.read_block(block, &mut data)?;
        Ok(data
            .chunks_exact(self.pointer_len)
            .map(|pointer| u32_le(pointer, self.pointer_len - 4))
            .collect())
    }

    fn read_dir(&mut self, index: usize) -> Ps4Result<Vec<Dirent>> {
        let block_size = u64::from(self.block_size);
        self.directory_left = self
            .inode(index)?
            .size
            .div_ceil(block_size)
            .checked_mul(block_size.max(MIN_DIRECTORY_READ))
            .and_then(|size| self.directory_left.checked_sub(size))
            .ok_or_else(|| invalid("the directories are too large"))?;
        let mut entries = Vec::new();
        let mut data = vec![0u8; self.block_size as usize];
        for (first, count) in self.block_runs(index)? {
            for offset in 0..count {
                let block = first
                    .checked_add(offset)
                    .ok_or_else(|| invalid("a block number overflows"))?;
                self.read_block(block, &mut data)?;
                parse_dirents(&data, &mut entries, &mut self.listing_left)?;
                if entries.len() > self.inodes.len() {
                    return Err(invalid(format!(
                        "directory inode {index} lists more files than the image has"
                    )));
                }
            }
        }
        Ok(entries)
    }

    /// Returns the folder `uroot`, which holds the image's visible files.
    ///
    /// # Errors
    /// Returns an error when the image has none.
    pub fn uroot(&mut self) -> Ps4Result<usize> {
        self.read_dir(self.root)?
            .into_iter()
            .find(|entry| entry.is_dir && entry.name == "uroot")
            .map(|entry| entry.inode)
            .ok_or_else(|| invalid("there is no uroot folder"))
    }

    /// Lists everything below the folder `dir`.
    ///
    /// # Errors
    /// Returns an error on a malformed directory, a folder that contains
    /// itself, a name unsafe as a path, a file that is compressed on its own
    /// or files larger than the image together.
    pub fn walk(&mut self, dir: usize) -> Ps4Result<PfsTree> {
        let mut tree = PfsTree::default();
        let mut visited = HashSet::from([dir]);
        // Each folder still to list, with its place in `tree.dirs`.
        let mut pending = vec![(dir, None)];
        let mut total = 0u64;
        while let Some((dir, listed)) = pending.pop() {
            let prefix = listed.map_or(String::new(), |index: usize| {
                format!("{}/", tree.dirs[index])
            });
            for entry in self.read_dir(dir)? {
                take_listing(
                    &mut self.listing_left,
                    size_of::<PfsFile>() + prefix.len() + entry.name.len(),
                )?;
                let path = [prefix.as_str(), &entry.name].concat();
                if !is_safe_dirent_name(&entry.name) {
                    return Err(Ps4Error::UnsafePath(path));
                }
                if entry.is_dir {
                    if !visited.insert(entry.inode) {
                        return Err(invalid(format!("folder {path:?} is listed twice")));
                    }
                    pending.push((entry.inode, Some(tree.dirs.len())));
                    tree.dirs.push(path);
                    continue;
                }
                let inode = self.inode(entry.inode)?;
                if inode.flags & INODE_COMPRESSED != 0 {
                    return Err(invalid(format!("{path:?} is compressed on its own")));
                }
                total = total
                    .checked_add(inode.size)
                    .filter(|&total| total <= self.len)
                    .ok_or_else(|| invalid("the files take more space than the image holds"))?;
                tree.files.push(PfsFile {
                    path,
                    size: inode.size,
                    inode: entry.inode,
                    first_block: inode.pointers[0],
                });
            }
        }
        // Storage order keeps the reads sequential.
        tree.files.sort_by_key(|file| file.first_block);
        Ok(tree)
    }

    /// Gives the blocks of `runs` to a file. Files that share blocks could
    /// pack far more data than the image holds.
    fn take_blocks(&mut self, runs: &[(u32, u32)]) -> Ps4Result<()> {
        for &(first, count) in runs {
            for block in u64::from(first)..u64::from(first) + u64::from(count) {
                let word = self
                    .taken
                    .get_mut((block / 64) as usize)
                    .ok_or_else(|| invalid(format!("block {block} is past the end")))?;
                let bit = 1 << (block % 64);
                if *word & bit != 0 {
                    return Err(invalid(format!("two files share block {block}")));
                }
                *word |= bit;
            }
        }
        Ok(())
    }

    /// Streams `file` through `sink`, one chunk of `buf` at a time.
    ///
    /// # Errors
    /// Returns an error when a read or `sink` fails, or when the file shares
    /// data with one that was read before.
    pub fn read_file(
        &mut self,
        file: &PfsFile,
        buf: &mut [u8],
        mut sink: impl FnMut(&[u8]) -> Ps4Result<()>,
    ) -> Ps4Result<()> {
        let runs = self.block_runs(file.inode)?;
        self.take_blocks(&runs)?;
        let mut reader = ExtentReader::new(&mut self.reader, &runs, self.block_size, file.size);
        let mut left = file.size;
        while left > 0 {
            let take = left.min(buf.len() as u64) as usize;
            reader.read_exact(&mut buf[..take])?;
            sink(&buf[..take])?;
            left -= take as u64;
        }
        Ok(())
    }

    /// Turns the image into a reader over the file `name` in the folder
    /// `dir`. Returns it with its size and whether it is a PFSC file.
    ///
    /// # Errors
    /// Returns an error when the folder holds no such file.
    pub fn into_file(mut self, dir: usize, name: &str) -> Ps4Result<(ExtentReader<R>, u64, bool)> {
        let index = self
            .read_dir(dir)?
            .into_iter()
            .find(|entry| !entry.is_dir && entry.name == name)
            .map(|entry| entry.inode)
            .ok_or_else(|| invalid(format!("there is no {name}")))?;
        let runs = self.block_runs(index)?;
        let inode = self.inode(index)?;
        let (size, compressed) = (inode.size, inode.flags & INODE_COMPRESSED != 0);
        let reader = ExtentReader::new(self.reader, &runs, self.block_size, size);
        Ok((reader, size, compressed))
    }
}

/// Collects block numbers into runs until a file's blocks are all found.
struct BlockRuns {
    runs: Vec<(u32, u32)>,
    left: u32,
}

impl BlockRuns {
    fn extend(&mut self, blocks: impl IntoIterator<Item = u32>) -> Ps4Result<()> {
        for block in blocks.into_iter().take(self.left as usize) {
            self.left -= 1;
            match self.runs.last_mut() {
                Some((first, count)) if first.checked_add(*count) == Some(block) => *count += 1,
                _ => {
                    if self.runs.len() == MAX_BLOCK_RUNS {
                        return Err(invalid("a file is scattered over too many blocks"));
                    }
                    self.runs.push((block, 1));
                }
            }
        }
        Ok(())
    }
}

/// Takes `bytes` from what is left for the listing.
fn take_listing(left: &mut usize, bytes: usize) -> Ps4Result<()> {
    *left = left
        .checked_sub(bytes)
        .ok_or_else(|| invalid("the file list is too long"))?;
    Ok(())
}

fn parse_dirents(
    mut data: &[u8],
    entries: &mut Vec<Dirent>,
    listing_left: &mut usize,
) -> Ps4Result<()> {
    // Records never cross a block; the rest of a block is zero.
    while data.len() >= DIRENT_HEADER_LEN {
        let record_len = u32_le(data, 0x0C) as usize;
        if record_len == 0 {
            break;
        }
        let name_len = u32_le(data, 0x08) as usize;
        let name = data
            .get(..record_len)
            .and_then(|record| record.get(DIRENT_HEADER_LEN..)?.get(..name_len))
            .ok_or_else(|| invalid("a directory record has the wrong length"))?;
        let is_dir = match u32_le(data, 0x04) {
            DIRENT_FILE => Some(false),
            DIRENT_DIRECTORY => Some(true),
            DIRENT_SELF | DIRENT_PARENT => None,
            kind => return Err(invalid(format!("directory record type {kind} is unknown"))),
        };
        if let Some(is_dir) = is_dir {
            take_listing(listing_left, size_of::<Dirent>() + name.len())?;
            entries.push(Dirent {
                name: std::str::from_utf8(name)
                    .map_err(|_| invalid("a file name is not UTF-8"))?
                    .to_string(),
                inode: u32_le(data, 0x00) as usize,
                is_dir,
            });
        }
        data = &data[record_len..];
    }
    Ok(())
}

/// `Read + Seek` view over a file scattered across block runs.
pub(super) struct ExtentReader<R> {
    inner: R,
    /// `(offset in the file, offset in the image)` of each run.
    extents: Vec<(u64, u64)>,
    len: u64,
    position: u64,
}

impl<R> ExtentReader<R> {
    fn new(inner: R, runs: &[(u32, u32)], block_size: u32, len: u64) -> Self {
        let mut logical = 0;
        let extents = runs
            .iter()
            .map(|&(first, count)| {
                let extent = (logical, u64::from(first) * u64::from(block_size));
                logical += u64::from(count) * u64::from(block_size);
                extent
            })
            .collect();
        Self {
            inner,
            extents,
            len,
            position: 0,
        }
    }
}

impl<R: Read + Seek> Read for ExtentReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.position >= self.len {
            return Ok(0);
        }
        let next = self
            .extents
            .partition_point(|&(logical, _)| logical <= self.position);
        let (logical, physical) = self.extents[next - 1];
        let end = self.extents.get(next).map_or(self.len, |&(start, _)| start);
        let take = (end - self.position).min(buf.len() as u64) as usize;
        self.inner
            .seek(SeekFrom::Start(physical + (self.position - logical)))?;
        let read = self.inner.read(&mut buf[..take])?;
        self.position += read as u64;
        Ok(read)
    }
}

impl<R> Seek for ExtentReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.position = seek_target(self.position, self.len, pos)?;
        Ok(self.position)
    }
}
