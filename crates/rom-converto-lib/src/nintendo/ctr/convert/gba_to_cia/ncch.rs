//! The NCCH inside the CIA: a `.code` made of the ROM and the footer AGB_FIRM
//! reads, the HOME Menu files, and an empty RomFS.

use std::io::Cursor;
use std::ops::Range;

use anyhow::Result;
use binrw::{BinRead, BinWrite};
use sha2::{Digest, Sha256};

use super::for_each_chunk;
use super::rom::{GbaRom, GbaSaveType};
use crate::nintendo::ctr::constants::{
    CTR_MEDIA_UNIT_SIZE, EXEFS_ENTRY_SIZE, EXEFS_HEADER_SIZE, NCCH_FLAGS7_NOCRYPTO,
};
use crate::nintendo::ctr::models::ncch_header::NcchHeader;
use crate::util::CancelToken;

/// ExHeader and access descriptor of a GBA Virtual Console title, without its
/// name and IDs. The descriptor from 0x400 on is signed.
pub(super) const EXHEADER: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../resources/ctr_gba_vc/exheader.bin"
));

/// The boot logo of homebrew titles.
const LOGO: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../resources/ctr_gba_vc/homebrew_logo.bin"
));

const MEDIA_UNIT: usize = CTR_MEDIA_UNIT_SIZE as usize;
const NCCH_HEADER_SIZE: usize = 0x200;

/// Bytes of the ExHeader its hash in the NCCH header covers.
const EXHEADER_HASHED_LEN: usize = 0x400;

const EXEFS_OFFSET: usize = 0xA00;
const ROM_OFFSET: usize = EXEFS_OFFSET + EXEFS_HEADER_SIZE;

/// Product code suffix of a ROM without a usable game code.
const DEFAULT_GAME_CODE: &str = "AGBV";

/// Length of the config block, the first part of the footer.
const CONFIG_LEN: u32 = 0x324;

/// Offset of the section table in the footer.
const SECTIONS_OFFSET: u32 = 0x330;

/// Delays of the emulated save chip: flash chip erase, sector erase, and
/// program, then EEPROM write.
const SMALL_CHIP_TIMINGS: [u32; 4] = [0x27_C886, 0x8_CE35, 0x184, 0x3_1170];
const LARGE_CHIP_TIMINGS: [u32; 4] = [0x17_D43E, 0x2_6206, 0x86, 0x2_DD13];

const ROMFS_BLOCK: usize = 0x1000;

/// An unused slot in the RomFS tables.
const EMPTY: u32 = u32::MAX;

/// What a title holds besides the ROM.
pub(super) struct TitleSpec<'a> {
    pub title_id: u64,
    pub save_type: GbaSaveType,
    pub clock: bool,
    pub banner: &'a [u8],
    pub smdh: &'a [u8],
}

/// An unencrypted NCCH in the parts it is written in. The ROM stays the buffer
/// it was read into.
pub(super) struct Ncch {
    /// The NCCH header, ExHeader, and ExeFS header.
    head: Vec<u8>,
    rom: Vec<u8>,
    /// The `.code` footer, the other ExeFS files, and the RomFS.
    tail: Vec<u8>,
}

impl Ncch {
    /// Lays out the NCCH around `rom`.
    ///
    /// # Errors
    /// Fails only when cancelled.
    pub fn build(rom: GbaRom, title: &TitleSpec, cancel: &CancelToken) -> Result<Self> {
        let GbaRom {
            data: rom,
            game_code,
            ..
        } = rom;
        let mut tail = code_footer(rom.len() as u32, title.save_type, title.clock);
        let code_len = rom.len() + tail.len();
        let mut code_hash = Sha256::new();
        for_each_chunk(&[&rom, &tail], cancel, |chunk| {
            code_hash.update(chunk);
            Ok(())
        })?;

        let mut exefs_header = [0u8; EXEFS_HEADER_SIZE];
        put_exefs_entry(
            &mut exefs_header,
            0,
            ".code",
            0..code_len,
            &code_hash.finalize(),
        );
        let files = [
            ("banner", title.banner),
            ("icon", title.smdh),
            ("logo", LOGO),
        ];
        for (index, (name, data)) in files.into_iter().enumerate() {
            tail.resize(tail.len().next_multiple_of(MEDIA_UNIT), 0);
            let start = rom.len() + tail.len();
            put_exefs_entry(
                &mut exefs_header,
                index + 1,
                name,
                start..start + data.len(),
                &Sha256::digest(data),
            );
            tail.extend_from_slice(data);
        }
        tail.resize(tail.len().next_multiple_of(MEDIA_UNIT), 0);

        let exefs_end = ROM_OFFSET + rom.len() + tail.len();
        let romfs_offset = exefs_end.next_multiple_of(ROMFS_BLOCK);
        let romfs = empty_romfs();
        tail.resize(tail.len() + romfs_offset - exefs_end, 0);
        tail.extend_from_slice(&romfs);

        let game_code = product_game_code(&game_code);
        let exheader = exheader(title, &game_code);

        let media_units = |len: usize| (len / MEDIA_UNIT) as u32;
        let mut header = NcchHeader::read(&mut Cursor::new([0u8; NCCH_HEADER_SIZE]))?;
        header.magic = *b"NCCH";
        header.ncchsize = media_units(romfs_offset + romfs.len());
        header.titleid = title.title_id.to_le_bytes();
        header.programid = title.title_id.to_le_bytes();
        header.makercode = u16::from_le_bytes(*b"01");
        header.formatversion = 2;
        let product_code = format!("CTR-N-{game_code}");
        header.productcode[..product_code.len()].copy_from_slice(product_code.as_bytes());
        header.exhdrhash = Sha256::digest(&exheader[..EXHEADER_HASHED_LEN]).into();
        header.exhdrsize = EXHEADER_HASHED_LEN as u32;
        // A CTR title (1) whose content is an executable with data (3).
        header.flags = [0, 0, 0, 0, 1, 3, 0, NCCH_FLAGS7_NOCRYPTO];
        header.exefsoffset = media_units(EXEFS_OFFSET);
        header.exefssize = media_units(exefs_end - EXEFS_OFFSET);
        header.exefshashsize = 1;
        header.exefshash = Sha256::digest(exefs_header).into();
        header.romfsoffset = media_units(romfs_offset);
        header.romfssize = media_units(romfs.len());
        header.romfshashsize = 1;
        header.romfshash = Sha256::digest(&romfs[..MEDIA_UNIT]).into();

        let mut head = Vec::with_capacity(ROM_OFFSET);
        header.write(&mut Cursor::new(&mut head))?;
        head.extend_from_slice(&exheader);
        head.extend_from_slice(&exefs_header);
        Ok(Self { head, rom, tail })
    }

    /// The NCCH as the slices that follow each other.
    pub fn parts(&self) -> [&[u8]; 3] {
        [&self.head, &self.rom, &self.tail]
    }

    pub fn size(&self) -> u64 {
        self.parts().iter().map(|part| part.len() as u64).sum()
    }
}

/// Size of the save file the console keeps for the title: two slots of a
/// 0x200-byte header and the chip's data. The console drops the save when the
/// size is any other.
pub(super) fn save_data_size(save_type: GbaSaveType) -> u32 {
    let chip_size: u32 = match save_type {
        GbaSaveType::None => 0,
        GbaSaveType::Eeprom4k => 0x200,
        GbaSaveType::Eeprom64k => 0x2000,
        GbaSaveType::Sram => 0x8000,
        GbaSaveType::Flash512k => 0x1_0000,
        GbaSaveType::Flash1m => 0x2_0000,
    };
    (2 * (0x200 + chip_size)).max(0x3_0000)
}

/// The footer AGB_FIRM finds the ROM and its settings with. See
/// <https://www.3dbrew.org/wiki/3DS_Virtual_Console#GBA_VC>.
fn code_footer(rom_len: u32, save_type: GbaSaveType, clock: bool) -> Vec<u8> {
    let mut footer = Vec::new();
    // The last word holds a constant 0xFFFF, then the buttons to press when the
    // lid closes: none.
    let save_value = save_value(save_type, clock, rom_len);
    put_words(&mut footer, &[0, rom_len, save_value, 0xFFFF]);
    let timings = match save_type {
        GbaSaveType::Eeprom64k | GbaSaveType::Flash1m => LARGE_CHIP_TIMINGS,
        _ => SMALL_CHIP_TIMINGS,
    };
    put_words(&mut footer, &timings);
    // No LCD ghosting, and a colour table that changes nothing.
    put_words(&mut footer, &[0xFF]);
    footer.extend((0..=u8::MAX).flat_map(|level| [level; 3]));

    footer.resize(SECTIONS_OFFSET as usize, 0);
    put_words(&mut footer, &[0, 0, rom_len, 0]);
    put_words(&mut footer, &[1, rom_len, CONFIG_LEN, 0]);
    footer.extend_from_slice(b".CAA");
    put_words(&mut footer, &[1, rom_len + SECTIONS_OFFSET, 0x20]);
    footer
}

/// The config block's save type, which also tells whether there is a clock.
fn save_value(save_type: GbaSaveType, clock: bool, rom_len: u32) -> u32 {
    // EEPROM is mapped elsewhere next to a ROM this large.
    let large_rom = u32::from(rom_len > 16 * 1024 * 1024);
    let no_clock = u32::from(!clock);
    match save_type {
        GbaSaveType::Eeprom4k => large_rom,
        GbaSaveType::Eeprom64k => 0x2 + large_rom,
        GbaSaveType::Flash512k => 0x8 + no_clock,
        GbaSaveType::Flash1m => 0xA + no_clock,
        GbaSaveType::Sram => 0xE,
        GbaSaveType::None => 0xF,
    }
}

/// The last four characters of the product code.
fn product_game_code(game_code: &str) -> String {
    if game_code.len() == 4 && game_code.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        game_code.to_ascii_uppercase()
    } else {
        DEFAULT_GAME_CODE.to_string()
    }
}

/// The template with the name, save data size, and IDs of this title.
fn exheader(title: &TitleSpec, name: &str) -> Vec<u8> {
    let mut exheader = EXHEADER.to_vec();
    exheader[..name.len()].copy_from_slice(name.as_bytes());
    let save_data_size = u64::from(save_data_size(title.save_type));
    exheader[0x1C0..0x1C8].copy_from_slice(&save_data_size.to_le_bytes());
    exheader[0x1C8..0x1D0].copy_from_slice(&title.title_id.to_le_bytes());
    exheader[0x200..0x208].copy_from_slice(&title.title_id.to_le_bytes());
    exheader
}

/// Describes file `index` in an ExeFS header. `range` counts from the end of
/// the header.
fn put_exefs_entry(
    header: &mut [u8; EXEFS_HEADER_SIZE],
    index: usize,
    name: &str,
    range: Range<usize>,
    hash: &[u8],
) {
    let entry = &mut header[index * EXEFS_ENTRY_SIZE..][..EXEFS_ENTRY_SIZE];
    entry[..name.len()].copy_from_slice(name.as_bytes());
    entry[8..12].copy_from_slice(&(range.start as u32).to_le_bytes());
    entry[12..].copy_from_slice(&(range.len() as u32).to_le_bytes());
    // The hashes are stored last file first, up to the end of the header.
    let hash_offset = EXEFS_HEADER_SIZE - (index + 1) * hash.len();
    header[hash_offset..][..hash.len()].copy_from_slice(hash);
}

/// A RomFS without files: an IVFC header, the file system (level 3), and the
/// two levels of hashes over it, each in its own block.
fn empty_romfs() -> Vec<u8> {
    let mut level3 = Vec::with_capacity(ROMFS_BLOCK);
    // Header length, then offset and length of each table, then the data.
    put_words(
        &mut level3,
        &[0x28, 0x28, 0xC, 0x34, 0x18, 0x4C, 0xC, 0x58, 0, 0x60],
    );
    // Directory buckets, the root directory, and file buckets.
    put_words(&mut level3, &[0, EMPTY, EMPTY]);
    put_words(&mut level3, &[0, EMPTY, EMPTY, EMPTY, EMPTY, 0]);
    put_words(&mut level3, &[EMPTY; 3]);
    level3.resize(ROMFS_BLOCK, 0);

    let hash_block = |block: &[u8]| {
        let mut hashes = Sha256::digest(block).to_vec();
        hashes.resize(ROMFS_BLOCK, 0);
        hashes
    };
    let level2 = hash_block(&level3);
    let level1 = hash_block(&level2);

    let mut romfs = b"IVFC".to_vec();
    put_words(&mut romfs, &[0x1_0000, 0x20]);
    // Offset and length as 64-bit values, then the block size as a power of 2.
    for (offset, len) in [(0, 0x20), (0x1000, 0x20), (0x2000, 0x60)] {
        put_words(&mut romfs, &[offset, 0, len, 0, 12, 0]);
    }
    put_words(&mut romfs, &[0x5C, 0, 0]);
    romfs.extend_from_slice(&Sha256::digest(&level1));
    romfs.resize(ROMFS_BLOCK, 0);
    for level in [level3, level1, level2] {
        romfs.extend_from_slice(&level);
    }
    romfs
}

/// Appends `words` in little-endian order.
fn put_words(out: &mut Vec<u8>, words: &[u32]) {
    out.extend(words.iter().flat_map(|word| word.to_le_bytes()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::bytes::u32_le;

    const MIB: u32 = 1024 * 1024;

    fn words(bytes: &[u8]) -> Vec<u32> {
        (0..bytes.len() / 4)
            .map(|index| u32_le(bytes, index * 4))
            .collect()
    }

    #[test]
    fn the_code_footer_has_the_documented_layout() {
        let footer = code_footer(4 * MIB, GbaSaveType::Flash1m, true);
        assert_eq!(footer.len(), 0x360);
        assert_eq!(words(&footer[..0x10]), [0, 0x40_0000, 0xA, 0xFFFF]);
        assert_eq!(u32_le(&footer, 0x20), 0xFF);
        for (level, rgb) in footer[0x24..0x324].chunks(3).enumerate() {
            assert_eq!(rgb, [level as u8; 3]);
        }
        assert!(footer[0x324..0x330].iter().all(|&byte| byte == 0));
        assert_eq!(words(&footer[0x330..0x340]), [0, 0, 0x40_0000, 0]);
        assert_eq!(words(&footer[0x340..0x350]), [1, 0x40_0000, 0x324, 0]);
        assert_eq!(&footer[0x350..0x354], b".CAA");
        assert_eq!(words(&footer[0x354..]), [1, 0x40_0330, 0x20]);
    }

    #[test]
    fn save_settings_follow_the_save_type() {
        let small = [0x27_C886, 0x8_CE35, 0x184, 0x3_1170];
        let large = [0x17_D43E, 0x2_6206, 0x86, 0x2_DD13];
        for (save_type, timings, size) in [
            (GbaSaveType::None, small, 0x3_0000),
            (GbaSaveType::Eeprom4k, small, 0x3_0000),
            (GbaSaveType::Eeprom64k, large, 0x3_0000),
            (GbaSaveType::Sram, small, 0x3_0000),
            (GbaSaveType::Flash512k, small, 0x3_0000),
            (GbaSaveType::Flash1m, large, 0x4_0400),
        ] {
            let footer = code_footer(MIB, save_type, false);
            assert_eq!(words(&footer[0x10..0x20]), timings, "{save_type:?}");
            assert_eq!(save_data_size(save_type), size, "{save_type:?}");
        }
    }

    #[test]
    fn save_values_depend_on_the_clock_and_rom_size() {
        for (save_type, clock, rom_len, value) in [
            (GbaSaveType::Eeprom4k, false, 16 * MIB, 0x0),
            (GbaSaveType::Eeprom4k, false, 32 * MIB, 0x1),
            (GbaSaveType::Eeprom64k, false, 16 * MIB, 0x2),
            (GbaSaveType::Eeprom64k, false, 32 * MIB, 0x3),
            (GbaSaveType::Flash512k, true, 32 * MIB, 0x8),
            (GbaSaveType::Flash512k, false, 32 * MIB, 0x9),
            (GbaSaveType::Flash1m, true, 32 * MIB, 0xA),
            (GbaSaveType::Flash1m, false, 32 * MIB, 0xB),
            (GbaSaveType::Sram, false, 32 * MIB, 0xE),
            (GbaSaveType::None, false, 32 * MIB, 0xF),
        ] {
            assert_eq!(
                save_value(save_type, clock, rom_len),
                value,
                "{save_type:?} clock {clock} {rom_len}"
            );
        }
    }

    #[test]
    fn only_a_plain_game_code_enters_the_product_code() {
        for (game_code, expected) in [
            ("ATRP", "ATRP"),
            ("btrp", "BTRP"),
            ("", "AGBV"),
            ("AT", "AGBV"),
            ("AT-P", "AGBV"),
        ] {
            assert_eq!(product_game_code(game_code), expected);
        }
    }

    #[test]
    fn the_empty_romfs_is_the_one_such_titles_carry() {
        let romfs = empty_romfs();
        assert_eq!(romfs.len(), 0x4000);
        assert_eq!(
            hex::encode(Sha256::digest(&romfs)),
            "afcd2d8fd818654d196a385f7207d8011644f89b168dbf6fa9c4904515088f3d"
        );
    }
}
