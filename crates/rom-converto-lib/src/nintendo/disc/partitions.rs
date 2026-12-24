//! Leaving the update or channel partition out of a converted Wii disc.
//!
//! [`open_disc_input_without`] presents the disc as if the partitions had
//! never been on it: their bytes read as zeroes and the partition table no
//! longer lists them. Everything else keeps its offset, so the writers need
//! no knowledge of the removal and the game data does not move.

use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::Path;

use crate::nintendo::disc::input::{DiscInputResult, DiscReader, open_disc_input};
use crate::nintendo::disc::rvz::error::{RvzError, RvzResult};
use crate::nintendo::disc::wbfs::usage::WII_RESERVED_HEAD;
use crate::nintendo::rvl::constants::{
    WII_PARTITION_ENTRY_SIZE, WII_PARTITION_GROUPS, WII_PARTITION_HEADER_TMD_SIZE_OFFSET,
    WII_PARTITION_INFO_OFFSET,
};
use crate::nintendo::rvl::disc::{WiiPartitionEntry, is_wii, read_partition_table};

const PARTITION_TYPE_UPDATE: u32 = 1;
const PARTITION_TYPE_CHANNEL: u32 = 2;

const REGION_DATA_OFFSET: u64 = 0x4E000;

/// The partitions a conversion leaves out of its output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PartitionRemoval {
    /// The system update the disc installs on a console.
    pub update: bool,
    /// The channel the disc installs on a console.
    pub channel: bool,
}

impl PartitionRemoval {
    /// True when the conversion keeps every partition.
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    fn removes(self, entry: &WiiPartitionEntry) -> bool {
        match entry.partition_type {
            PARTITION_TYPE_UPDATE => self.update,
            PARTITION_TYPE_CHANNEL => self.channel,
            _ => false,
        }
    }
}

/// Opens `path` like [`open_disc_input`], without the partitions `removal`
/// names. A disc that has none of them, or that is not a Wii disc, reads
/// unchanged.
///
/// # Errors
/// Returns an error when the image cannot be opened, when its partition table
/// is damaged, when a partition to remove starts inside one that stays, or
/// when the disc would be left without any partition.
pub(crate) fn open_disc_input_without(
    path: &Path,
    removal: PartitionRemoval,
) -> DiscInputResult<Box<dyn DiscReader>> {
    let disc = open_disc_input(path)?;
    if removal.is_empty() {
        return Ok(disc);
    }
    let reduced = remove_partitions(disc, removal)?;
    // Planning the removal read out of order, which switches off the NKit
    // reader's check of the restored image, so the caller gets a new reader.
    let inner = open_disc_input(path)?;
    Ok(match reduced {
        Some(reduced) => Box::new(ReducedDisc {
            inner,
            position: 0,
            ..reduced
        }),
        None => inner,
    })
}

/// `disc` without the partitions `removal` names, or `None` when it has none
/// of them.
fn remove_partitions(
    mut disc: Box<dyn DiscReader>,
    removal: PartitionRemoval,
) -> RvzResult<Option<ReducedDisc>> {
    let mut dhead = [0u8; 0x80];
    disc.read_exact(&mut dhead)?;
    if !is_wii(&dhead) {
        return Ok(None);
    }
    let mut groups = [[0u8; 8]; WII_PARTITION_GROUPS];
    disc.seek(SeekFrom::Start(WII_PARTITION_INFO_OFFSET))?;
    disc.read_exact(groups.as_flattened_mut())?;
    let entries = read_partition_table(&mut disc)?;
    // The table reader leaves out what it cannot read, and a partition it does
    // not report could be blanked unnoticed. The rewrite may only touch bytes
    // that belong to the table, so the group tables sit between the group
    // headers and the region data, and every partition starts after both.
    let tables = WII_PARTITION_INFO_OFFSET + size_of_val(&groups) as u64..REGION_DATA_OFFSET;
    let mut listed = 0;
    for (count, offset) in groups.iter().map(group_header).filter(|group| group.0 != 0) {
        listed += u64::from(count);
        let end = offset + u64::from(count) * WII_PARTITION_ENTRY_SIZE as u64;
        if offset < tables.start || end > tables.end {
            return Err(damaged_table());
        }
    }
    if listed != entries.len() as u64
        || entries.iter().any(|entry| entry.offset < WII_RESERVED_HEAD)
    {
        return Err(damaged_table());
    }

    let (removed, kept): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .partition(|entry| removal.removes(entry));
    if removed.is_empty() {
        return Ok(None);
    }
    if kept.is_empty() {
        return Err(RvzError::Custom(
            "removing these partitions would leave none on the disc".into(),
        ));
    }

    // Read once each and in disc order: seeking back can be slow in a
    // compressed container.
    let last_removed = removed.iter().map(|entry| entry.offset).max();
    let mut starts: Vec<u64> = kept.iter().map(|entry| entry.offset).collect();
    starts.retain(|&start| Some(start) < last_removed);
    starts.sort_unstable();
    starts.dedup();
    let mut extents = Vec::with_capacity(starts.len());
    for start in starts {
        extents.push((start, partition_end(&mut disc, start)?));
    }

    let disc_size = disc.logical_size();
    let mut blank = Vec::with_capacity(removed.len());
    for entry in &removed {
        let inside = |&(start, end): &(u64, u64)| start < entry.offset && entry.offset < end;
        if extents.iter().any(inside) {
            return Err(RvzError::Custom(format!(
                "the partition at {:#x} overlaps another one and cannot be removed",
                entry.offset
            )));
        }
        // The space up to the next partition is padding that belongs to the
        // removed one, and is just as incompressible.
        let end = kept
            .iter()
            .map(|kept| kept.offset)
            .filter(|&offset| offset >= entry.offset)
            .min()
            .unwrap_or(disc_size);
        blank.push(entry.offset..end);
    }

    let mut reduced = ReducedDisc {
        inner: disc,
        blank,
        patches: partition_table_patches(groups, &removed, &kept),
        position: 0,
    };
    // Group tables that overlap each other lose entries.
    if read_partition_table(&mut reduced)? != kept {
        return Err(damaged_table());
    }
    Ok(Some(reduced))
}

fn damaged_table() -> RvzError {
    RvzError::Custom("the partition table is damaged, so no partition can be removed".into())
}

/// Entry count and table offset of a partition group.
fn group_header(&[c0, c1, c2, c3, o0, o1, o2, o3]: &[u8; 8]) -> (u32, u64) {
    (
        u32::from_be_bytes([c0, c1, c2, c3]),
        u64::from(u32::from_be_bytes([o0, o1, o2, o3])) << 2,
    )
}

/// Where the partition at `offset` ends, from the ranges its header declares.
/// The title key is not needed and may be encrypted with an unknown key.
fn partition_end<R: Read + Seek>(disc: &mut R, offset: u64) -> RvzResult<u64> {
    const H3_TABLE_SIZE: u64 = 0x18000;

    let mut words = [[0u8; 4]; 7];
    disc.seek(SeekFrom::Start(
        offset + WII_PARTITION_HEADER_TMD_SIZE_OFFSET as u64,
    ))?;
    disc.read_exact(words.as_flattened_mut())?;
    let [tmd_size, tmd, cert_size, cert, h3, data, data_size] =
        words.map(|word| u64::from(u32::from_be_bytes(word)));
    let end = ((data + data_size) << 2)
        .max((tmd << 2) + tmd_size)
        .max((cert << 2) + cert_size)
        .max((h3 << 2) + H3_TABLE_SIZE);
    Ok(offset + end)
}

/// The bytes that take the removed entries out of the partition table, as
/// `(disc offset, bytes)`. Each affected group's entries close up and the
/// freed slots are zeroed.
fn partition_table_patches(
    mut groups: [[u8; 8]; WII_PARTITION_GROUPS],
    removed: &[WiiPartitionEntry],
    kept: &[WiiPartitionEntry],
) -> Vec<(u64, Vec<u8>)> {
    let mut patches = Vec::new();
    for (group, header) in groups.iter_mut().enumerate() {
        let in_group = |entry: &&WiiPartitionEntry| usize::from(entry.group) == group;
        if !removed.iter().any(|entry| in_group(&entry)) {
            continue;
        }
        let (slots, table_offset) = group_header(header);
        let mut table = vec![[0u8; WII_PARTITION_ENTRY_SIZE]; slots as usize];
        let mut count = 0u32;
        for (slot, entry) in table.iter_mut().zip(kept.iter().filter(in_group)) {
            slot[..4].copy_from_slice(&((entry.offset >> 2) as u32).to_be_bytes());
            slot[4..].copy_from_slice(&entry.partition_type.to_be_bytes());
            count += 1;
        }
        header[..4].copy_from_slice(&count.to_be_bytes());
        patches.push((table_offset, table.into_flattened()));
    }
    patches.push((WII_PARTITION_INFO_OFFSET, groups.as_flattened().to_vec()));
    patches
}

/// A disc with zeroes over its removed partitions and a rewritten table.
struct ReducedDisc {
    inner: Box<dyn DiscReader>,
    /// Ranges that read as zeroes.
    blank: Vec<Range<u64>>,
    /// Replacement bytes and the disc offset they start at.
    patches: Vec<(u64, Vec<u8>)>,
    position: u64,
}

impl DiscReader for ReducedDisc {
    fn logical_size(&self) -> u64 {
        self.inner.logical_size()
    }

    fn container_name(&self) -> &'static str {
        self.inner.container_name()
    }
}

impl Read for ReducedDisc {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // The removed ranges are read too: the NKit reader checks the
        // restored image's CRC only when no byte of it was skipped.
        let read = self.inner.read(buf)?;
        let start = self.position;
        self.position += read as u64;
        for range in &self.blank {
            let from = range.start.max(start);
            let to = range.end.min(self.position);
            if from < to {
                buf[(from - start) as usize..(to - start) as usize].fill(0);
            }
        }
        for (offset, bytes) in &self.patches {
            let from = start.max(*offset);
            let to = self.position.min(offset + bytes.len() as u64);
            if from < to {
                buf[(from - start) as usize..(to - start) as usize]
                    .copy_from_slice(&bytes[(from - offset) as usize..(to - offset) as usize]);
            }
        }
        Ok(read)
    }
}

impl Seek for ReducedDisc {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        self.position = self.inner.seek(from)?;
        Ok(self.position)
    }
}

#[cfg(all(test, feature = "embedded-keys"))]
mod tests {
    use super::*;
    use crate::nintendo::rvl::test_fixtures::make_fake_wii_iso_with_partitions;

    const UPDATE: PartitionRemoval = PartitionRemoval {
        update: true,
        channel: false,
    };

    fn open(image: &[u8], removal: PartitionRemoval) -> DiscInputResult<Box<dyn DiscReader>> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.iso");
        std::fs::write(&path, image).unwrap();
        open_disc_input_without(&path, removal)
    }

    fn read_all(reader: &mut dyn DiscReader) -> Vec<u8> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        bytes
    }

    fn table(reader: &mut Box<dyn DiscReader>) -> Vec<(u8, u32, u64)> {
        read_partition_table(reader)
            .unwrap()
            .iter()
            .map(|entry| (entry.group, entry.partition_type, entry.offset))
            .collect()
    }

    #[test]
    fn removed_partition_and_its_padding_read_as_zeroes() {
        let (image, offsets) = make_fake_wii_iso_with_partitions(&[(0, 1), (0, 0), (0, 2)]);
        let mut reader = open(&image, UPDATE).unwrap();
        let reduced = read_all(&mut *reader);

        let (update, data) = (offsets[0] as usize, offsets[1] as usize);
        assert_eq!(reduced.len(), image.len());
        assert_eq!(
            reduced[..WII_PARTITION_INFO_OFFSET as usize],
            image[..WII_PARTITION_INFO_OFFSET as usize]
        );
        assert!(reduced[update..data].iter().all(|&byte| byte == 0));
        assert_eq!(reduced[data..], image[data..]);
        assert_eq!(table(&mut reader), [(0, 0, offsets[1]), (0, 2, offsets[2])]);
    }

    #[test]
    fn seeks_and_small_reads_agree_with_a_full_read() {
        let (image, offsets) = make_fake_wii_iso_with_partitions(&[(0, 1), (0, 0)]);
        let mut reader = open(&image, UPDATE).unwrap();
        let reduced = read_all(&mut *reader);

        for edge in [WII_PARTITION_INFO_OFFSET, offsets[0], offsets[1]] {
            let start = edge as usize - 5;
            reader.seek(SeekFrom::Start(start as u64)).unwrap();
            for step in 0..300 {
                let mut chunk = [0xFFu8; 3];
                reader.read_exact(&mut chunk).unwrap();
                let at = start + step * 3;
                assert_eq!(chunk, reduced[at..at + 3], "{at:#x}");
            }
        }
        assert_eq!(
            reader.seek(SeekFrom::End(-4)).unwrap(),
            image.len() as u64 - 4
        );
        assert_eq!(read_all(&mut *reader), image[image.len() - 4..]);
    }

    #[test]
    fn last_partition_is_blank_to_the_end_and_its_group_empties() {
        let (image, offsets) = make_fake_wii_iso_with_partitions(&[(0, 0), (1, 1)]);
        let mut reader = open(&image, UPDATE).unwrap();
        let reduced = read_all(&mut *reader);
        let update = offsets[1] as usize;
        assert!(reduced[update..].iter().all(|&byte| byte == 0));
        assert_eq!(
            reduced[offsets[0] as usize..update],
            image[offsets[0] as usize..update]
        );
        assert_eq!(table(&mut reader), [(0, 0, offsets[0])]);
    }

    #[test]
    fn partition_sharing_a_removed_offset_keeps_its_bytes() {
        let (mut image, offsets) = make_fake_wii_iso_with_partitions(&[(0, 1), (0, 0)]);
        move_entry(&mut image, 1, offsets[0]);
        let mut reader = open(&image, UPDATE).unwrap();
        let reduced = read_all(&mut *reader);
        assert_eq!(reduced[offsets[0] as usize..], image[offsets[0] as usize..]);
        assert_eq!(table(&mut reader), [(0, 0, offsets[0])]);
    }

    #[test]
    fn disc_without_the_partition_reads_unchanged() {
        use crate::nintendo::dol::test_fixtures::make_fake_gamecube_iso;

        let (wii, _) = make_fake_wii_iso_with_partitions(&[(0, 0), (1, 0x4841_3845)]);
        for image in [
            wii,
            make_fake_gamecube_iso(0x100000),
            make_fake_gamecube_iso(0x10000),
        ] {
            let both = PartitionRemoval {
                update: true,
                channel: true,
            };
            assert_eq!(read_all(&mut *open(&image, both).unwrap()), image);
        }
    }

    #[test]
    fn removing_every_partition_is_refused() {
        let (image, _) = make_fake_wii_iso_with_partitions(&[(0, 1)]);
        assert!(open(&image, UPDATE).is_err());
    }

    /// Points slot `slot` of the first group's table at `offset`.
    fn move_entry(image: &mut [u8], slot: usize, offset: u64) {
        let at = 0x40100 + slot * WII_PARTITION_ENTRY_SIZE;
        image[at..at + 4].copy_from_slice(&((offset >> 2) as u32).to_be_bytes());
    }

    #[test]
    fn partitions_overlapping_the_disc_head_or_each_other_are_refused() {
        let (image, offsets) = make_fake_wii_iso_with_partitions(&[(0, 0), (0, 1)]);
        assert!(open(&image, UPDATE).is_ok());
        let update = [0x20, WII_RESERVED_HEAD - 4, offsets[0] + 0x20_0000];
        let data = [0x20, WII_RESERVED_HEAD - 4];
        let moves = update
            .map(|at| (1, at))
            .into_iter()
            .chain(data.map(|at| (0, at)));
        for (slot, offset) in moves {
            let mut image = image.clone();
            move_entry(&mut image, slot, offset);
            assert!(open(&image, UPDATE).is_err(), "{slot} at {offset:#x}");
        }
    }

    #[test]
    fn removed_partition_over_kept_metadata_is_refused() {
        // The TMD, certificate chain and H3 table may follow the data.
        for field in [0x2A8, 0x2B0, 0x2B4] {
            let (mut image, offsets) = make_fake_wii_iso_with_partitions(&[(0, 0), (0, 1)]);
            let at = offsets[0] as usize + field;
            let past_data = (offsets[1] - offsets[0]) as u32 - 0x100;
            image[at - 4..at].copy_from_slice(&0x200u32.to_be_bytes());
            image[at..at + 4].copy_from_slice(&(past_data >> 2).to_be_bytes());
            assert!(open(&image, UPDATE).is_err(), "{field:#x}");
        }
    }

    #[test]
    fn table_that_cannot_be_read_in_full_is_refused() {
        let (mut image, _) = make_fake_wii_iso_with_partitions(&[(0, 0), (0, 1), (1, 7)]);
        let second_group_count = WII_PARTITION_INFO_OFFSET as usize + 8;
        image[second_group_count..second_group_count + 4].copy_from_slice(&17u32.to_be_bytes());
        assert!(open(&image, UPDATE).is_err());
    }

    #[test]
    fn overlapping_group_tables_are_refused() {
        let (mut image, _) = make_fake_wii_iso_with_partitions(&[(0, 1), (0, 0)]);
        // The second group lists the update twice, from a table whose second
        // slot is the first slot of the first group.
        let info = WII_PARTITION_INFO_OFFSET as usize;
        let entry: [u8; 8] = image[0x40100..0x40108].try_into().unwrap();
        let data: [u8; 8] = image[0x40108..0x40110].try_into().unwrap();
        image[0x40108..0x40110].copy_from_slice(&entry);
        image[0x40110..0x40118].copy_from_slice(&data);
        image[info + 4..info + 8].copy_from_slice(&(0x40108u32 >> 2).to_be_bytes());
        image[info + 8..info + 12].copy_from_slice(&2u32.to_be_bytes());
        image[info + 12..info + 16].copy_from_slice(&(0x40100u32 >> 2).to_be_bytes());
        assert!(open(&image, UPDATE).is_err());
    }

    #[test]
    fn group_table_over_other_data_is_refused() {
        let (image, offsets) = make_fake_wii_iso_with_partitions(&[(0, 1), (0, 0), (1, 7)]);
        for table in [
            0x20,
            REGION_DATA_OFFSET,
            offsets[0] + 0x1000,
            offsets[1] + 0x2B8,
        ] {
            let mut image = image.clone();
            let header = WII_PARTITION_INFO_OFFSET as usize + 8;
            image.copy_within(0x40140..0x40148, table as usize);
            image[header + 4..header + 8].copy_from_slice(&((table >> 2) as u32).to_be_bytes());
            assert!(open(&image, UPDATE).is_err(), "{table:#x}");
        }
    }

    /// Fails when bytes are skipped, the way the NKit reader's CRC check
    /// switches off.
    struct InOrder(std::io::Cursor<Vec<u8>>, u64);

    impl Read for InOrder {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            assert_eq!(self.0.position(), self.1);
            let read = self.0.read(buf)?;
            self.1 += read as u64;
            Ok(read)
        }
    }

    impl Seek for InOrder {
        fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(from)
        }
    }

    impl DiscReader for InOrder {
        fn logical_size(&self) -> u64 {
            self.0.get_ref().len() as u64
        }

        fn container_name(&self) -> &'static str {
            "test"
        }
    }

    #[test]
    fn removed_ranges_are_still_read() {
        let mut reduced = ReducedDisc {
            inner: Box::new(InOrder(std::io::Cursor::new(vec![7; 0x1000]), 0)),
            blank: vec![0x100..0x900],
            patches: Vec::new(),
            position: 0,
        };
        let bytes = read_all(&mut reduced);
        assert_eq!(bytes[..0x100], [7; 0x100]);
        assert_eq!(bytes[0x100..0x900], [0; 0x800]);
        assert_eq!(bytes[0x900..], [7; 0x700]);
    }

    #[test]
    fn nkit_image_crc_is_still_checked() {
        use crate::nintendo::disc::nkit::format::NKIT_HEADER_OFFSET;
        use crate::nintendo::disc::nkit::test_fixtures::{make_fake_wii_fs_iso, make_nkit_wii};

        // List the partition a second time, as an update after the data. The
        // stored CRC is still the one of the shorter disc.
        let iso = make_fake_wii_fs_iso();
        let mut nkit = make_nkit_wii(&iso);
        let info = WII_PARTITION_INFO_OFFSET as usize;
        let table = info + 0x20;
        let partition = |bytes: &[u8]| {
            u32::from_be_bytes(bytes[table..table + 4].try_into().unwrap()) as usize * 4
        };
        let (first, second) = (partition(&nkit), nkit.len());
        nkit.extend_from_within(first..);
        nkit[info..info + 4].copy_from_slice(&2u32.to_be_bytes());
        nkit[table + 8..table + 12].copy_from_slice(&((second >> 2) as u32).to_be_bytes());
        nkit[table + 12..table + 16].copy_from_slice(&1u32.to_be_bytes());
        let size = 2 * iso.len() - partition(&iso);
        nkit[NKIT_HEADER_OFFSET + 0x10..NKIT_HEADER_OFFSET + 0x14]
            .copy_from_slice(&((size >> 2) as u32).to_be_bytes());

        let mut reader = open(&nkit, UPDATE).unwrap();
        let mut bytes = vec![0; size];
        let error = reader.read_exact(&mut bytes).unwrap_err();
        assert!(error.to_string().contains("restored image"), "{error}");
        assert_eq!(bytes[info..info + 4], 1u32.to_be_bytes());
    }
}
