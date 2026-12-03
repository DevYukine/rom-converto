//! The NSP or XCI an NSZ or XCZ decompresses to, as a random-access view
//! instead of a file: the container headers `nx decompress` writes, built
//! up front from each NCZ's NCA size, over the input's verbatim entries
//! and an [`NczReader`] per NCZ.

use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::NczReader;
use crate::nintendo::nx::constants::{NCA_HEADER_SIZE, XCI_PARTITIONS};
use crate::nintendo::nx::container::{ContainerEntry, ContainerKind, xci_root_partitions};
use crate::nintendo::nx::crypto::aes_xts::decrypt_nca_header;
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::models::hfs0::{
    self as hfs0_mod, DEFAULT_HASHED_REGION, Hfs0, Hfs0FileSpec, Hfs0LayoutHints,
};
use crate::nintendo::nx::models::nca::NcaHeader;
use crate::nintendo::nx::models::pfs0::{self as pfs0_mod, Pfs0, Pfs0LayoutHints};
use crate::nintendo::nx::util::strip_suffix_ignore_case;
use crate::nintendo::nx::walker::NcaInput;
use crate::util::extent_end;
use crate::util::positional_reader::PositionalReader;
use crate::util::pread::file_read_exact_at;

/// The decompressed container: its kind (NSP or XCI), size, entries at
/// their decompressed offsets, and its bytes.
pub(crate) struct Expanded {
    pub kind: ContainerKind,
    pub total: u64,
    pub entries: Vec<ContainerEntry>,
    pub src: Arc<dyn NcaInput>,
}

/// Gamecard header field holding the root HFS0 offset.
const XCI_HFS0_OFFSET_FIELD: u64 = 0x130;

enum Extent {
    Bytes(Vec<u8>),
    Zeros(u64),
    Copy { offset: u64, len: u64 },
    Ncz(Box<NczReader>, u64),
}

impl Extent {
    fn len(&self) -> u64 {
        match self {
            Self::Bytes(b) => b.len() as u64,
            Self::Zeros(n) | Self::Copy { len: n, .. } | Self::Ncz(_, n) => *n,
        }
    }
}

/// Back-to-back extents covering the decompressed container.
struct Layout {
    file: Arc<File>,
    /// Length of the input file.
    len: u64,
    starts: Vec<u64>,
    extents: Vec<Extent>,
    total: u64,
}

impl Layout {
    /// Appends `extent` and returns where it starts. Copied bytes and zero
    /// padding come from header fields, so they must lie inside the input,
    /// and the total must not overflow.
    fn push(&mut self, extent: Extent) -> NxResult<u64> {
        let start = self.total;
        let in_input = match extent {
            Extent::Copy { offset, len } => extent_end(offset, len, self.len).is_some(),
            Extent::Zeros(n) => n <= self.len,
            Extent::Bytes(_) | Extent::Ncz(..) => true,
        };
        let len = extent.len();
        self.total = start
            .checked_add(len)
            .filter(|_| in_input)
            .ok_or(NxError::OverlappingEntries)?;
        if len > 0 {
            self.starts.push(start);
            self.extents.push(extent);
        }
        Ok(start)
    }

    /// Buffered `Read`/`Seek` over the whole input.
    fn reader(&self) -> BufReader<PositionalReader> {
        BufReader::new(PositionalReader::new(self.file.clone(), 0, self.len))
    }
}

impl NcaInput for Layout {
    fn read_exact_at(&self, mut buf: &mut [u8], mut offset: u64) -> NxResult<()> {
        if extent_end(offset, buf.len() as u64, self.total).is_none() {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        while !buf.is_empty() {
            let i = self.starts.partition_point(|&s| s <= offset) - 1;
            let rel = offset - self.starts[i];
            let extent = &self.extents[i];
            let n = (extent.len() - rel).min(buf.len() as u64) as usize;
            let (head, rest) = buf.split_at_mut(n);
            match extent {
                Extent::Bytes(b) => head.copy_from_slice(&b[rel as usize..rel as usize + n]),
                Extent::Zeros(_) => head.fill(0),
                Extent::Copy { offset, .. } => file_read_exact_at(&self.file, head, offset + rel)?,
                Extent::Ncz(reader, _) => reader.read_exact_at(head, rel)?,
            }
            buf = rest;
            offset += n as u64;
        }
        Ok(())
    }
}

/// Lays out the NSP or XCI that `nx decompress` makes of the NSZ or XCZ at
/// `path`, byte for byte, without decompressing anything yet.
///
/// # Errors
/// Fails when `path` is not an NSZ or XCZ, on malformed container or NCZ
/// headers, when an NCZ's payload size disagrees with its NCA header, and
/// on I/O errors.
pub(crate) fn expand(
    path: &Path,
    kind: ContainerKind,
    header_key: &[u8; 32],
) -> NxResult<Expanded> {
    let file = Arc::new(File::open(path)?);
    let mut layout = Layout {
        len: file.metadata()?.len(),
        file: file.clone(),
        starts: Vec::new(),
        extents: Vec::new(),
        total: 0,
    };
    let entries = match kind {
        ContainerKind::Nsz => expand_pfs0(&mut layout, header_key)?,
        ContainerKind::Xcz => expand_xci(&mut layout, header_key)?,
        other => return Err(NxError::WrongContainerKind(format!("{other:?}"), "expand")),
    };
    let kind = if kind.is_xci() {
        ContainerKind::Xci
    } else {
        ContainerKind::Nsp
    };
    Ok(Expanded {
        kind,
        total: layout.total,
        entries,
        src: Arc::new(layout),
    })
}

/// One file of the decompressed container: its name, size and bytes.
struct Member {
    name: String,
    extent: Extent,
}

fn member(file: &Arc<File>, abs: u64, size: u64, name: &str, key: &[u8; 32]) -> NxResult<Member> {
    let Some(stem) = strip_suffix_ignore_case(name, ".ncz") else {
        return Ok(Member {
            name: name.to_string(),
            extent: Extent::Copy {
                offset: abs,
                len: size,
            },
        });
    };
    let reader = NczReader::open(file.clone(), abs, size, key, name)?;
    // `nx decompress` writes what the payload decodes to; the layout has
    // to be fixed before that, so both must agree with the NCA header.
    let mut header = [0u8; NCA_HEADER_SIZE];
    reader.read_exact_at(&mut header, 0)?;
    decrypt_nca_header(&mut header, key)?;
    let nca_size = NcaHeader::parse(&header)?.content_size;
    if reader.decompressed_nca_size() != nca_size {
        return Err(NxError::IncompleteSection);
    }
    Ok(Member {
        name: format!("{stem}.nca"),
        extent: Extent::Ncz(Box::new(reader), nca_size),
    })
}

fn expand_pfs0(layout: &mut Layout, key: &[u8; 32]) -> NxResult<Vec<ContainerEntry>> {
    let file = layout.file.clone();
    let pfs0 = Pfs0::read(&mut layout.reader())?;
    let mut members = Vec::with_capacity(pfs0.files.len());
    for f in &pfs0.files {
        let abs = pfs0
            .data_section_offset
            .checked_add(f.data_offset)
            .ok_or(NxError::OverlappingEntries)?;
        members.push(member(&file, abs, f.size, &f.name, key)?);
    }
    let specs: Vec<(String, u64)> = members
        .iter()
        .map(|m| (m.name.clone(), m.extent.len()))
        .collect();
    let first = pfs0.files.first().map_or(0, |f| f.data_offset);
    let header = pfs0_mod::build_header(
        &specs,
        &Pfs0LayoutHints {
            target_total_header_size: Some(pfs0.data_section_offset as usize),
            first_file_data_offset: first,
        },
    )?;
    layout.push(Extent::Bytes(header.bytes))?;
    layout.push(Extent::Zeros(first))?;
    members
        .into_iter()
        .map(|m| {
            let size = m.extent.len();
            Ok(ContainerEntry {
                partition: None,
                abs_offset: layout.push(m.extent)?,
                name: m.name,
                size,
            })
        })
        .collect()
}

fn expand_xci(layout: &mut Layout, key: &[u8; 32]) -> NxResult<Vec<ContainerEntry>> {
    let file = layout.file.clone();
    let mut field = [0u8; 8];
    file_read_exact_at(&file, &mut field, XCI_HFS0_OFFSET_FIELD)?;
    let hfs0_off = u64::from_le_bytes(field);
    let mut reader = layout.reader();
    reader.seek(SeekFrom::Start(hfs0_off))?;
    let root = Hfs0::read(&mut reader)?;
    let hints = |hfs0: &Hfs0, start: u64| Hfs0LayoutHints {
        target_total_header_size: Some((hfs0.data_section_offset - start) as usize),
        first_file_data_offset: hfs0.files.first().map_or(0, |f| f.data_offset),
    };

    let mut partitions = Vec::new();
    let mut root_specs = Vec::new();
    for (entry, part_abs, sub) in xci_root_partitions(&mut reader, &root)? {
        let mut members = Vec::with_capacity(sub.files.len());
        let mut specs = Vec::with_capacity(sub.files.len());
        for f in &sub.files {
            let abs = sub
                .data_section_offset
                .checked_add(f.data_offset)
                .ok_or(NxError::InvalidXci)?;
            let m = member(&file, abs, f.size, &f.name, key)?;
            let mut head = vec![0u8; m.extent.len().min(u64::from(DEFAULT_HASHED_REGION)) as usize];
            match &m.extent {
                Extent::Ncz(r, _) => r.read_exact_at(&mut head, 0)?,
                _ => file_read_exact_at(&file, &mut head, abs)?,
            }
            specs.push(Hfs0FileSpec {
                name: m.name.clone(),
                size: m.extent.len(),
                sha256: Sha256::digest(&head).into(),
                hashed_region_size: DEFAULT_HASHED_REGION,
            });
            members.push(m);
        }
        let sub_hints = hints(&sub, part_abs);
        let header = hfs0_mod::build_header(&specs, &sub_hints)?;
        let size = specs
            .iter()
            .try_fold(header.bytes.len() as u64, |n, s| n.checked_add(s.size))
            .and_then(|n| n.checked_add(sub_hints.first_file_data_offset))
            .ok_or(NxError::OverlappingEntries)?;
        let hashed = header.bytes.len().min(DEFAULT_HASHED_REGION as usize);
        root_specs.push(Hfs0FileSpec {
            name: entry.name.clone(),
            size,
            sha256: Sha256::digest(&header.bytes[..hashed]).into(),
            hashed_region_size: entry.hashed_region_size.max(DEFAULT_HASHED_REGION),
        });
        let partition = XCI_PARTITIONS
            .iter()
            .copied()
            .find(|known| known.eq_ignore_ascii_case(&entry.name));
        partitions.push((
            partition,
            header.bytes,
            sub_hints.first_file_data_offset,
            members,
        ));
    }
    let root_hints = hints(&root, hfs0_off);
    let root_header = hfs0_mod::build_header(&root_specs, &root_hints)?;

    layout.push(Extent::Copy {
        offset: 0,
        len: hfs0_off,
    })?;
    layout.push(Extent::Bytes(root_header.bytes))?;
    layout.push(Extent::Zeros(root_hints.first_file_data_offset))?;
    let mut entries = Vec::new();
    for (partition, header, first, members) in partitions {
        layout.push(Extent::Bytes(header))?;
        layout.push(Extent::Zeros(first))?;
        for m in members {
            let size = m.extent.len();
            entries.push(ContainerEntry {
                partition,
                abs_offset: layout.push(m.extent)?,
                name: m.name,
                size,
            });
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;
    use crate::nintendo::nx::constants::{HFS0_ENTRY_SIZE, HFS0_HEADER_SIZE, PFS0_HEADER_SIZE};
    use crate::nintendo::nx::test_fixtures::{build_test_nsp, build_test_xci};

    fn expand_bytes(bytes: &[u8], kind: ContainerKind) -> NxResult<Expanded> {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(bytes).unwrap();
        expand(f.path(), kind, &[0; 32])
    }

    fn files() -> Vec<(String, Vec<u8>)> {
        vec![
            ("a.nca".into(), vec![1; 0x400]),
            ("b.nca".into(), vec![2; 0x400]),
        ]
    }

    #[test]
    fn refuses_extents_outside_the_input() {
        let nsp = build_test_nsp(&files());
        let e = expand_bytes(&nsp, ContainerKind::Nsz).unwrap();
        assert_eq!(e.total, nsp.len() as u64);

        // The first data offset is the zero padding before the first file;
        // then a file size past the end.
        for field in [0, 8] {
            let mut bad = nsp.clone();
            let at = PFS0_HEADER_SIZE + field;
            bad[at..at + 8].copy_from_slice(&(1u64 << 60).to_le_bytes());
            assert!(matches!(
                expand_bytes(&bad, ContainerKind::Nsz),
                Err(NxError::OverlappingEntries)
            ));
        }
    }

    #[test]
    fn refuses_a_partition_size_that_overflows() {
        let mut xci = build_test_xci(&files());
        assert!(expand_bytes(&xci, ContainerKind::Xcz).is_ok());

        let hfs0_off = u64::from_le_bytes(xci[0x130..0x138].try_into().unwrap());
        let mut cursor = Cursor::new(&xci);
        cursor.seek(SeekFrom::Start(hfs0_off)).unwrap();
        let root = Hfs0::read(&mut cursor).unwrap();
        let secure = xci_root_partitions(&mut cursor, &root)
            .unwrap()
            .into_iter()
            .find(|(entry, ..)| entry.name == "secure")
            .map(|(_, at, _)| at as usize)
            .unwrap();
        for i in 0..2 {
            let at = secure + HFS0_HEADER_SIZE + i * HFS0_ENTRY_SIZE + 8;
            xci[at..at + 8].copy_from_slice(&(1u64 << 63).to_le_bytes());
        }
        assert!(matches!(
            expand_bytes(&xci, ContainerKind::Xcz),
            Err(NxError::OverlappingEntries)
        ));
    }
}
