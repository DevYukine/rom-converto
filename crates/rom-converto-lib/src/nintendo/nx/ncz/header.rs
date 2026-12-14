//! NCZSECTN and NCZBLOCK headers. Layouts come straight from the upstream
//! `IndependentNczDecompressorConcise.py`.

use std::io::{Read, Seek, SeekFrom, Write};

use byteorder::{LE, ReadBytesExt, WriteBytesExt};

use crate::nintendo::nx::constants::{
    MAX_BLOCK_SIZE_EXP, MIN_BLOCK_SIZE_EXP, NCA_PREFIX_SIZE, NCZ_SECTION_ENTRY_SIZE,
    NCZBLOCK_MAGIC, NCZSECTN_MAGIC,
};
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::util::extent_end;

/// One NCZSECTN entry: an NCA section's byte range plus the
/// encryption type, key, and counter needed to re-encrypt it after decompression.
#[derive(Debug, Clone, Copy)]
pub struct NczSectionEntry {
    pub offset: i64,
    pub size: i64,
    pub crypto_type: i64,
    pub crypto_key: [u8; 16],
    pub crypto_counter: [u8; 16],
}

/// Parsed NCZBLOCK header: block-mode layout plus the per-block
/// compressed sizes needed to locate each block in the payload.
#[derive(Debug, Clone)]
pub struct NczBlockInfo {
    pub version: u8,
    pub kind: u8,
    pub block_size_exp: u8,
    pub decompressed_size: i64,
    /// Per-block on-disk size. A block whose `compressed_block_sizes[i]
    /// == (1 << block_size_exp)` was stored raw because compression
    /// failed to shrink it; the decompressor passes those through.
    pub compressed_block_sizes: Vec<u32>,
}

impl NczBlockInfo {
    /// Returns the block size in bytes (`1 << block_size_exp`).
    pub fn block_size_bytes(&self) -> u64 {
        1u64 << self.block_size_exp
    }
}

/// Writes the NCZSECTN header: magic, section count, then each
/// section's offset, size, crypto type, and key/counter.
///
/// # Errors
///
/// Returns an error if writing to `writer` fails.
pub fn write_nczsectn<W: Write>(writer: &mut W, sections: &[NczSectionEntry]) -> NxResult<()> {
    writer.write_all(&NCZSECTN_MAGIC)?;
    writer.write_i64::<LE>(sections.len() as i64)?;
    for s in sections {
        writer.write_i64::<LE>(s.offset)?;
        writer.write_i64::<LE>(s.size)?;
        writer.write_i64::<LE>(s.crypto_type)?;
        writer.write_i64::<LE>(0)?;
        writer.write_all(&s.crypto_key)?;
        writer.write_all(&s.crypto_counter)?;
    }
    Ok(())
}

/// Writes the NCZBLOCK header: magic, version/kind/block-size-exp,
/// decompressed size, and the per-block compressed size table.
///
/// # Errors
///
/// Returns an error if `info.block_size_exp` is out of range or
/// writing to `writer` fails.
pub fn write_nczblock<W: Write>(writer: &mut W, info: &NczBlockInfo) -> NxResult<()> {
    if !(MIN_BLOCK_SIZE_EXP..=MAX_BLOCK_SIZE_EXP).contains(&info.block_size_exp) {
        return Err(NxError::BlockSizeOutOfRange(info.block_size_exp));
    }
    writer.write_all(&NCZBLOCK_MAGIC)?;
    writer.write_u8(info.version)?;
    writer.write_u8(info.kind)?;
    writer.write_u8(0)?;
    writer.write_u8(info.block_size_exp)?;
    writer.write_u32::<LE>(info.compressed_block_sizes.len() as u32)?;
    writer.write_i64::<LE>(info.decompressed_size)?;
    for s in &info.compressed_block_sizes {
        writer.write_u32::<LE>(*s)?;
    }
    Ok(())
}

/// Result of reading an NCZ file's headers: the section table, the
/// optional block-mode layout, and where the payload starts.
#[derive(Debug, Clone)]
pub struct ParsedHeaders {
    pub sections: Vec<NczSectionEntry>,
    pub block: Option<NczBlockInfo>,
    /// Position of the first payload byte (zstd frame start).
    pub payload_offset: u64,
}

/// Read both headers starting at the current reader position. After
/// the call the reader is positioned at the first payload byte.
pub fn read_headers<R: Read + Seek>(reader: &mut R) -> NxResult<ParsedHeaders> {
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic)?;
    if magic != NCZSECTN_MAGIC {
        return Err(NxError::NczBadMagic(magic));
    }
    let count = reader.read_i64::<LE>()?;
    if count < 0 {
        return Err(NxError::IncompleteSection);
    }
    let after_count = reader.stream_position()?;
    let end = reader.seek(SeekFrom::End(0))?;
    let section_bytes = u64::try_from(count)
        .ok()
        .and_then(|n| n.checked_mul(crate::nintendo::nx::constants::NCZ_SECTION_ENTRY_SIZE as u64))
        .ok_or(NxError::IncompleteSection)?;
    if extent_end(after_count, section_bytes, end).is_none() {
        return Err(NxError::IncompleteSection);
    }
    reader.seek(SeekFrom::Start(after_count))?;
    let count = usize::try_from(count).map_err(|_| NxError::IncompleteSection)?;
    let mut sections = Vec::with_capacity(count);
    for _ in 0..count {
        let offset = reader.read_i64::<LE>()?;
        let size = reader.read_i64::<LE>()?;
        let crypto_type = reader.read_i64::<LE>()?;
        let _padding = reader.read_i64::<LE>()?;
        let mut crypto_key = [0u8; 16];
        reader.read_exact(&mut crypto_key)?;
        let mut crypto_counter = [0u8; 16];
        reader.read_exact(&mut crypto_counter)?;
        sections.push(NczSectionEntry {
            offset,
            size,
            crypto_type,
            crypto_key,
            crypto_counter,
        });
    }

    let pos_after_sectn = reader.stream_position()?;

    let mut maybe_block = [0u8; 8];
    let block = match reader.read_exact(&mut maybe_block) {
        Ok(()) if maybe_block == NCZBLOCK_MAGIC => {
            let version = reader.read_u8()?;
            let kind = reader.read_u8()?;
            let _u8 = reader.read_u8()?;
            let block_size_exp = reader.read_u8()?;
            if !(MIN_BLOCK_SIZE_EXP..=MAX_BLOCK_SIZE_EXP).contains(&block_size_exp) {
                return Err(NxError::BlockSizeOutOfRange(block_size_exp));
            }
            let num_blocks = reader.read_u32::<LE>()?;
            let decompressed_size = reader.read_i64::<LE>()?;
            // The declared block count is authoritative for compatibility
            // with NCZ files accepted by the original decoder.
            let _logical_size =
                u64::try_from(decompressed_size).map_err(|_| NxError::IncompleteSection)?;
            let after_block_header = reader.stream_position()?;
            let block_table_bytes = u64::from(num_blocks)
                .checked_mul(4)
                .ok_or(NxError::IncompleteSection)?;
            if extent_end(after_block_header, block_table_bytes, end).is_none() {
                return Err(NxError::IncompleteSection);
            }
            let mut compressed_block_sizes = Vec::with_capacity(num_blocks as usize);
            for _ in 0..num_blocks {
                compressed_block_sizes.push(reader.read_u32::<LE>()?);
            }
            Some(NczBlockInfo {
                version,
                kind,
                block_size_exp,
                decompressed_size,
                compressed_block_sizes,
            })
        }
        _ => {
            reader.seek(SeekFrom::Start(pos_after_sectn))?;
            None
        }
    };
    let payload_offset = reader.stream_position()?;
    Ok(ParsedHeaders {
        sections,
        block,
        payload_offset,
    })
}

/// The NCA size an NCZ expands to and the block size of a block-mode
/// payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NczLayout {
    /// End of the last section, at least the NCA prefix.
    pub nca_size: u64,
    pub block_size: Option<u64>,
}

/// Section entries [`read_layout`] reads at most. An NCZ lists one entry
/// per encrypted range of its NCA, so real ones stay far below this.
const MAX_LAYOUT_SECTIONS: u64 = 0x1000;

/// Reads the NCZSECTN table and the NCZBLOCK header that start at the
/// reader position, with `len` bytes of the NCZ left there. Section
/// entries stream one at a time, so a declared count never sizes an
/// allocation, and a table longer than `len` or than
/// [`MAX_LAYOUT_SECTIONS`] entries is refused unread.
///
/// # Errors
///
/// [`NxError::NczBadMagic`], [`NxError::IncompleteSection`] for a table
/// that does not fit or is too long, or a negative offset or size,
/// [`NxError::BlockSizeOutOfRange`], and read errors.
pub fn read_layout<R: Read>(reader: &mut R, len: u64) -> NxResult<NczLayout> {
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic)?;
    if magic != NCZSECTN_MAGIC {
        return Err(NxError::NczBadMagic(magic));
    }
    let count = u64::try_from(reader.read_i64::<LE>()?)
        .ok()
        .filter(|&count| count <= MAX_LAYOUT_SECTIONS)
        .ok_or(NxError::IncompleteSection)?;
    let table_end = count
        .checked_mul(NCZ_SECTION_ENTRY_SIZE as u64)
        .and_then(|bytes| bytes.checked_add(16))
        .filter(|&end| end <= len)
        .ok_or(NxError::IncompleteSection)?;
    let mut nca_size = NCA_PREFIX_SIZE as u64;
    let mut rest = [0u8; NCZ_SECTION_ENTRY_SIZE - 16];
    for _ in 0..count {
        let offset = u64::try_from(reader.read_i64::<LE>()?);
        let size = u64::try_from(reader.read_i64::<LE>()?);
        reader.read_exact(&mut rest)?;
        let end = offset
            .ok()
            .zip(size.ok())
            .and_then(|(offset, size)| offset.checked_add(size))
            .ok_or(NxError::IncompleteSection)?;
        nca_size = nca_size.max(end);
    }
    let mut block = [0u8; 12];
    if len - table_end < block.len() as u64 {
        return Ok(NczLayout {
            nca_size,
            block_size: None,
        });
    }
    reader.read_exact(&mut block)?;
    let block_size = if block[..8] == NCZBLOCK_MAGIC {
        let exp = block[11];
        if !(MIN_BLOCK_SIZE_EXP..=MAX_BLOCK_SIZE_EXP).contains(&exp) {
            return Err(NxError::BlockSizeOutOfRange(exp));
        }
        Some(1u64 << exp)
    } else {
        None
    };
    Ok(NczLayout {
        nca_size,
        block_size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn section(offset: i64, size: i64) -> NczSectionEntry {
        NczSectionEntry {
            offset,
            size,
            crypto_type: 1,
            crypto_key: [0; 16],
            crypto_counter: [0; 16],
        }
    }

    #[test]
    fn layout_reads_the_nca_size_and_block_size() {
        let sections = [section(0x8000, 0x2000), section(0x4000, 0x4000)];
        let mut solid = Vec::new();
        write_nczsectn(&mut solid, &sections).unwrap();
        solid.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD, 0, 0, 0, 0, 0, 0, 0, 0]);
        let layout = read_layout(&mut Cursor::new(&solid), solid.len() as u64).unwrap();
        assert_eq!(
            layout,
            NczLayout {
                nca_size: 0xA000,
                block_size: None
            }
        );

        let mut block = Vec::new();
        write_nczsectn(&mut block, &sections).unwrap();
        write_nczblock(
            &mut block,
            &NczBlockInfo {
                version: 2,
                kind: 1,
                block_size_exp: 16,
                decompressed_size: 0x6000,
                compressed_block_sizes: vec![0x100],
            },
        )
        .unwrap();
        let layout = read_layout(&mut Cursor::new(&block), block.len() as u64).unwrap();
        assert_eq!(layout.block_size, Some(0x10000));
        assert_eq!(layout.nca_size, 0xA000);
    }

    #[test]
    fn layout_refuses_a_table_longer_than_the_ncz() {
        let mut blob = Vec::new();
        blob.extend_from_slice(&NCZSECTN_MAGIC);
        blob.write_i64::<LE>(i64::MAX / 0x40).unwrap();
        let err = read_layout(&mut Cursor::new(&blob), 1 << 40).unwrap_err();
        assert!(matches!(err, NxError::IncompleteSection));

        // A table that fits a multi-GB entry is still refused unread.
        let mut long = Vec::new();
        long.extend_from_slice(&NCZSECTN_MAGIC);
        long.write_i64::<LE>(MAX_LAYOUT_SECTIONS as i64 + 1)
            .unwrap();
        let mut reader = Cursor::new(&long);
        let err = read_layout(&mut reader, 8 << 30).unwrap_err();
        assert!(matches!(err, NxError::IncompleteSection));
        assert_eq!(reader.position(), 16);

        let mut negative = Vec::new();
        write_nczsectn(&mut negative, &[section(-1, 0x10)]).unwrap();
        let err = read_layout(&mut Cursor::new(&negative), negative.len() as u64).unwrap_err();
        assert!(matches!(err, NxError::IncompleteSection));
    }

    #[test]
    fn round_trip_sectn_only() {
        let entries = vec![NczSectionEntry {
            offset: 0xC00,
            size: 0x10000,
            crypto_type: 3,
            crypto_key: [0x55; 16],
            crypto_counter: [0xAA; 16],
        }];
        let mut blob = Vec::new();
        write_nczsectn(&mut blob, &entries).unwrap();
        let mut cur = Cursor::new(&blob);
        let parsed = read_headers(&mut cur).unwrap();
        assert_eq!(parsed.sections.len(), 1);
        assert!(parsed.block.is_none());
        assert_eq!(parsed.sections[0].offset, 0xC00);
        assert_eq!(parsed.sections[0].crypto_key[0], 0x55);
    }

    #[test]
    fn round_trip_sectn_and_block() {
        let entries = vec![NczSectionEntry {
            offset: 0,
            size: 0x100000,
            crypto_type: 1,
            crypto_key: [0; 16],
            crypto_counter: [0; 16],
        }];
        let block = NczBlockInfo {
            version: 1,
            kind: 0,
            block_size_exp: 20,
            decompressed_size: 0x400000,
            compressed_block_sizes: vec![0x40000, 0x30000, 0x20000, 0x10000],
        };
        let mut blob = Vec::new();
        write_nczsectn(&mut blob, &entries).unwrap();
        write_nczblock(&mut blob, &block).unwrap();
        let mut cur = Cursor::new(&blob);
        let parsed = read_headers(&mut cur).unwrap();
        assert_eq!(parsed.sections.len(), 1);
        let b = parsed.block.unwrap();
        assert_eq!(
            b.compressed_block_sizes,
            vec![0x40000, 0x30000, 0x20000, 0x10000]
        );
        assert_eq!(b.block_size_exp, 20);
    }

    #[test]
    fn block_table_uses_declared_count_and_allows_zero_sizes() {
        let mut blob = Vec::new();
        write_nczsectn(&mut blob, &[]).unwrap();
        blob.extend_from_slice(&NCZBLOCK_MAGIC);
        blob.write_u8(1).unwrap();
        blob.write_u8(0).unwrap();
        blob.write_u8(0).unwrap();
        blob.write_u8(20).unwrap();
        blob.write_u32::<LE>(2).unwrap();
        blob.write_i64::<LE>(0x100000).unwrap();
        blob.write_u32::<LE>(0).unwrap();
        blob.write_u32::<LE>(0).unwrap();

        let parsed = read_headers(&mut Cursor::new(&blob)).unwrap();
        assert_eq!(parsed.block.unwrap().compressed_block_sizes, vec![0, 0]);
    }

    #[test]
    fn zero_sized_block_mode_with_no_blocks_is_accepted() {
        let mut blob = Vec::new();
        write_nczsectn(&mut blob, &[]).unwrap();
        blob.extend_from_slice(&NCZBLOCK_MAGIC);
        blob.write_u8(1).unwrap();
        blob.write_u8(0).unwrap();
        blob.write_u8(0).unwrap();
        blob.write_u8(20).unwrap();
        blob.write_u32::<LE>(0).unwrap();
        blob.write_i64::<LE>(0).unwrap();

        let parsed = read_headers(&mut Cursor::new(&blob)).unwrap();
        assert!(parsed.block.unwrap().compressed_block_sizes.is_empty());
    }

    #[test]
    fn rejects_huge_section_count_without_allocating() {
        // A tiny file declaring billions of sections must be rejected
        // by checked arithmetic against the actual (tiny) remaining
        // length, not by attempting `Vec::with_capacity(i64::MAX)`.
        let mut blob = Vec::new();
        blob.extend_from_slice(&NCZSECTN_MAGIC);
        blob.write_i64::<LE>(i64::MAX).unwrap();
        let mut cur = Cursor::new(blob);
        let err = read_headers(&mut cur).unwrap_err();
        assert!(matches!(err, NxError::IncompleteSection));
    }
}
