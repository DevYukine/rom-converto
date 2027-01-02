//! Reads a GBA ROM for a Virtual Console title: the padded image, the save
//! hardware and clock its cartridge has, and the title ID.

use std::io::{Read, Seek, SeekFrom};
use std::str::FromStr;

use sha2::{Digest, Sha256};

use super::error::{GbaToCiaError, GbaToCiaResult};
use crate::nintendo::agb;
use crate::trim::{TrimError, detect_restore};
use crate::util::bytes::u32_be;

/// The largest GBA cartridge ROM.
const MAX_ROM_LEN: u64 = 32 * 1024 * 1024;

/// The smallest GBA cartridge ROM.
const MIN_ROM_LEN: u64 = 1024 * 1024;

/// How often the title holds a ROM of the smallest size. On the GBA such a
/// cartridge repeats in the address space, and the Classic NES Series reads
/// the copies.
const SMALLEST_ROM_COPIES: usize = 4;

const HEADER_LEN: u64 = 0xC0;
const HEADER_CHECKSUM: usize = 0xBD;

/// Fills a ROM without a restore footer up to its padded size.
const PADDING: u8 = 0xFF;

/// The ID string of the SDK's real-time clock library.
const CLOCK_TAG: &[u8] = b"SIIRTC_V";

/// Games that get a clock even when their ROM lacks [`CLOCK_TAG`]. FireRed
/// (BPR) and LeafGreen (BPG) ignore it, but hacks of them read it.
const CLOCK_GAME_CODES: [&str; 4] = ["BPR", "BPG", "BR4", "BKA"];

/// Title ID of an application whose unique ID, in bits 8 to 31, is 0.
const TITLE_ID_BASE: u64 = 0x0004_0000_0000_0000;

/// The save hardware of a GBA cartridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GbaSaveType {
    /// No save hardware.
    None,
    /// 4 Kbit (512 bytes) of EEPROM.
    Eeprom4k,
    /// 64 Kbit (8 KiB) of EEPROM.
    Eeprom64k,
    /// 256 Kbit (32 KiB) of SRAM or FRAM.
    Sram,
    /// 512 Kbit (64 KiB) of flash.
    Flash512k,
    /// 1 Mbit (128 KiB) of flash.
    Flash1m,
}

impl GbaSaveType {
    const ALL: [Self; 6] = [
        Self::None,
        Self::Eeprom4k,
        Self::Eeprom64k,
        Self::Sram,
        Self::Flash512k,
        Self::Flash1m,
    ];

    /// The name `--save-type` takes, which [`FromStr`] parses.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Eeprom4k => "eeprom-4k",
            Self::Eeprom64k => "eeprom-64k",
            Self::Sram => "sram",
            Self::Flash512k => "flash-512k",
            Self::Flash1m => "flash-1m",
        }
    }

    /// Whether AGB_FIRM can emulate a clock next to this save type.
    pub fn can_have_clock(self) -> bool {
        matches!(self, Self::Flash512k | Self::Flash1m)
    }
}

impl FromStr for GbaSaveType {
    type Err = GbaToCiaError;

    fn from_str(text: &str) -> GbaToCiaResult<Self> {
        Self::ALL
            .into_iter()
            .find(|save_type| save_type.as_str() == text)
            .ok_or_else(|| GbaToCiaError::UnknownSaveType(text.to_string()))
    }
}

/// Parses a title ID for a Virtual Console title: 16 hex digits for an
/// application (`00040000`) with a unique ID from 0x300 to 0xFFFFF and the
/// variation `00`.
///
/// # Errors
/// Returns [`GbaToCiaError::InvalidTitleId`] for anything else.
pub fn parse_title_id(text: &str) -> GbaToCiaResult<u64> {
    let allowed = TITLE_ID_BASE + (0x300 << 8)..=TITLE_ID_BASE + (0xF_FFFF << 8);
    Some(text)
        // The digits are checked first because `from_str_radix` takes a sign.
        .filter(|text| text.len() == 16 && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .and_then(|digits| u64::from_str_radix(digits, 16).ok())
        .filter(|id| allowed.contains(id) && id & 0xFF == 0)
        .ok_or_else(|| GbaToCiaError::InvalidTitleId(text.to_string()))
}

/// The size of the cartridge a ROM of `len` bytes fits on.
fn cartridge_len(len: u64) -> u64 {
    len.clamp(MIN_ROM_LEN, MAX_ROM_LEN).next_power_of_two()
}

/// The size a ROM of `len` bytes has in the title.
pub(super) fn image_len(len: u64) -> u64 {
    match cartridge_len(len) {
        MIN_ROM_LEN => MIN_ROM_LEN * SMALLEST_ROM_COPIES as u64,
        len => len,
    }
}

/// A GBA ROM with a valid header checksum, as the title holds it.
#[derive(Debug)]
pub(super) struct GbaRom {
    /// The ROM padded to its cartridge size. The smallest size is repeated.
    pub data: Vec<u8>,
    /// The title ID this ROM always gets.
    pub title_id: u64,
    pub game_code: String,
    pub maker_code: String,
}

impl GbaRom {
    /// Reads the ROM in `source`, trimmed or not. `warn` is told about a wrong
    /// header checksum, which is corrected.
    ///
    /// # Errors
    /// Errors when `source` cannot be read, is no GBA ROM, or is or would be
    /// restored to more than 32 MiB.
    pub fn read(source: &mut (impl Read + Seek), warn: &dyn Fn(&str)) -> GbaToCiaResult<Self> {
        let len = source.seek(SeekFrom::End(0))?;
        if len > MAX_ROM_LEN {
            return Err(GbaToCiaError::TooLarge(len));
        }
        let (data_len, restored_len, fill) = match detect_restore(source) {
            Ok(Some(restore)) if restore.from_footer => {
                (restore.data_len, restore.restored_len, restore.fill)
            }
            // Homebrew can lack the logo that identifies a cartridge. The
            // header check below decides what is a ROM.
            Ok(_) | Err(TrimError::UnknownCartridge) => (len, len, PADDING),
            Err(err) => return Err(err.into()),
        };
        if restored_len > MAX_ROM_LEN {
            return Err(GbaToCiaError::TooLarge(restored_len));
        }
        if data_len < HEADER_LEN {
            return Err(GbaToCiaError::TooShort(data_len));
        }

        let mut data = vec![PADDING; cartridge_len(restored_len) as usize];
        source.seek(SeekFrom::Start(0))?;
        source.read_exact(&mut data[..data_len as usize])?;
        data[data_len as usize..restored_len as usize].fill(fill);

        let header = agb::parse(&data).map_err(GbaToCiaError::InvalidHeader)?;
        if !header.header_checksum_valid {
            data[HEADER_CHECKSUM] = header.computed_header_checksum;
            warn("the ROM's header checksum is wrong; the title gets the correct one");
        }
        let title_id = content_title_id(&data);
        if data.len() as u64 == MIN_ROM_LEN {
            data = data.repeat(SMALLEST_ROM_COPIES);
        }
        Ok(Self {
            data,
            title_id,
            game_code: header.game_code,
            maker_code: header.maker_code,
        })
    }

    /// The save type the ROM's code is linked for. `warn` is told when it is a
    /// guess or there is none.
    pub fn detect_save_type(&self, warn: &dyn Fn(&str)) -> GbaSaveType {
        // The NES ports (Classic NES Series, Famicom Mini) all have this chip.
        if self.game_code.starts_with('F') {
            return GbaSaveType::Eeprom4k;
        }
        // The Minish Cap, whose chip is known, needs no guess.
        if self.game_code.starts_with("BZM") {
            return GbaSaveType::Eeprom64k;
        }
        let Some((at, tag, _)) = agb::find_save_tag(&self.data) else {
            warn(
                "no save type found in the ROM, so the game cannot save; \
                 if it should, set the type with --save-type",
            );
            return GbaSaveType::None;
        };
        match tag {
            b"FLASH1M_V" => GbaSaveType::Flash1m,
            b"FLASH512_V" | b"FLASH_V" => GbaSaveType::Flash512k,
            b"SRAM_V" | b"SRAM_F_V" => GbaSaveType::Sram,
            // EEPROM_V, which both sizes share. Only the version after it
            // hints at the size.
            _ => {
                let version_at = at + tag.len();
                let guess = match self.data.get(version_at..version_at + 3) {
                    Some(b"121" | b"124") => GbaSaveType::Eeprom64k,
                    _ => GbaSaveType::Eeprom4k,
                };
                warn(&format!(
                    "the EEPROM size is a guess ({}); if the game does not save, \
                     set the other one with --save-type",
                    guess.as_str()
                ));
                guess
            }
        }
    }

    /// Whether the title gets a clock: `requested`, else whether the game uses
    /// one. `warn` is told when `save_type` rules out a clock the game uses.
    ///
    /// # Errors
    /// Returns [`GbaToCiaError::ClockNeedsFlash`] when `requested` asks for a
    /// clock that `save_type` cannot have.
    pub fn resolve_clock(
        &self,
        requested: Option<bool>,
        save_type: GbaSaveType,
        warn: &dyn Fn(&str),
    ) -> GbaToCiaResult<bool> {
        if let Some(clock) = requested {
            if clock && !save_type.can_have_clock() {
                return Err(GbaToCiaError::ClockNeedsFlash(save_type));
            }
            return Ok(clock);
        }
        let uses_clock = self.uses_clock();
        if uses_clock && !save_type.can_have_clock() {
            warn(&format!(
                "the game uses a clock (RTC), which needs a flash save type, not {}; \
                 the clock is off",
                save_type.as_str()
            ));
            return Ok(false);
        }
        Ok(uses_clock)
    }

    fn uses_clock(&self) -> bool {
        CLOCK_GAME_CODES
            .into_iter()
            .any(|code| self.game_code.starts_with(code))
            || self
                .data
                .windows(CLOCK_TAG.len())
                .any(|window| window == CLOCK_TAG)
    }
}

/// The title ID made from the content of a ROM. Trailing padding does not
/// count, so trimming the ROM does not change it.
fn content_title_id(rom: &[u8]) -> u64 {
    let content_len = rom
        .iter()
        .rposition(|byte| !matches!(byte, 0x00 | 0xFF))
        .map_or(0, |last| last + 1);
    let digest = Sha256::digest(&rom[..content_len]);
    let unique_id = 0x1_0000 + u64::from(u32_be(&digest, 0) % 0xE_0000);
    TITLE_ID_BASE | (unique_id << 8)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::Cursor;

    use super::*;
    use crate::nintendo::agb::tests::fixture;
    use crate::trim::test_fixtures::footered;
    use crate::trim::trim_rom;
    use crate::util::{CancelToken, NoProgress};

    const KIB: usize = 1024;

    /// A cartridge image of `len` bytes that ends in data, not padding.
    fn cartridge(len: usize) -> Vec<u8> {
        let mut rom = fixture();
        rom.resize(len, 0x5A);
        rom
    }

    fn read(rom: &[u8]) -> GbaToCiaResult<GbaRom> {
        GbaRom::read(&mut Cursor::new(rom), &|_| {})
    }

    fn rom_with(game_code: &str, data: &str) -> GbaRom {
        GbaRom {
            data: format!("code {data}").into_bytes(),
            title_id: 0,
            game_code: game_code.to_string(),
            maker_code: String::new(),
        }
    }

    /// Runs `check` and returns its value with the warnings it gave.
    fn with_warnings<T>(check: impl FnOnce(&dyn Fn(&str)) -> T) -> (T, Vec<String>) {
        let warnings = RefCell::new(Vec::new());
        let value = check(&|message: &str| warnings.borrow_mut().push(message.to_string()));
        (value, warnings.into_inner())
    }

    #[test]
    fn save_type_follows_the_sdk_tag() {
        for (tag, expected, warns) in [
            ("FLASH1M_V103", GbaSaveType::Flash1m, false),
            ("FLASH512_V131", GbaSaveType::Flash512k, false),
            ("FLASH_V126", GbaSaveType::Flash512k, false),
            ("SRAM_V113", GbaSaveType::Sram, false),
            ("SRAM_F_V102", GbaSaveType::Sram, false),
            ("EEPROM_V121", GbaSaveType::Eeprom64k, true),
            ("EEPROM_V124", GbaSaveType::Eeprom64k, true),
            ("EEPROM_V122", GbaSaveType::Eeprom4k, true),
            // Cut off at the end of the ROM.
            ("EEPROM_V12", GbaSaveType::Eeprom4k, true),
            ("", GbaSaveType::None, true),
        ] {
            let rom = rom_with("TEST", tag);
            let (save_type, warnings) = with_warnings(|warn| rom.detect_save_type(warn));
            assert_eq!(save_type, expected, "{tag:?}");
            assert_eq!(warnings.len(), usize::from(warns), "{tag:?}");
            assert!(
                warnings.iter().all(|text| text.contains("--save-type")),
                "{warnings:?}"
            );
        }
    }

    #[test]
    fn nes_ports_save_to_small_eeprom_whatever_their_tag() {
        let rom = rom_with("FTST", "SRAM_V113");
        let (save_type, warnings) = with_warnings(|warn| rom.detect_save_type(warn));
        assert_eq!(save_type, GbaSaveType::Eeprom4k);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn the_minish_cap_saves_to_large_eeprom_without_a_guess() {
        let rom = rom_with("BZME", "EEPROM_V122");
        let (save_type, warnings) = with_warnings(|warn| rom.detect_save_type(warn));
        assert_eq!(save_type, GbaSaveType::Eeprom64k);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn the_clock_follows_the_sdk_tag_or_the_game_code() {
        for (game_code, data, expected) in [
            ("TEST", "SIIRTC_V001", true),
            ("BPRE", "", true),
            ("BPGE", "", true),
            ("BR4J", "", true),
            ("BKAJ", "", true),
            ("TEST", "", false),
        ] {
            let rom = rom_with(game_code, data);
            for save_type in [GbaSaveType::Flash512k, GbaSaveType::Flash1m] {
                let (clock, warnings) =
                    with_warnings(|warn| rom.resolve_clock(None, save_type, warn));
                assert_eq!(clock.unwrap(), expected, "{game_code} {data:?}");
                assert!(warnings.is_empty(), "{warnings:?}");
            }
        }
    }

    #[test]
    fn a_detected_clock_without_flash_is_off_with_a_warning() {
        let rom = rom_with("TEST", "SIIRTC_V001");
        let (clock, warnings) =
            with_warnings(|warn| rom.resolve_clock(None, GbaSaveType::Eeprom64k, warn));
        assert!(!clock.unwrap());
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn a_requested_clock_wins_over_detection_but_needs_flash() {
        let with_clock = rom_with("TEST", "SIIRTC_V001");
        let without_clock = rom_with("TEST", "");
        let resolve = |rom: &GbaRom, requested, save_type| {
            rom.resolve_clock(Some(requested), save_type, &|_| {})
        };
        assert!(!resolve(&with_clock, false, GbaSaveType::Flash1m).unwrap());
        assert!(resolve(&without_clock, true, GbaSaveType::Flash512k).unwrap());
        assert!(!resolve(&without_clock, false, GbaSaveType::Sram).unwrap());
        assert!(matches!(
            resolve(&with_clock, true, GbaSaveType::Sram),
            Err(GbaToCiaError::ClockNeedsFlash(GbaSaveType::Sram))
        ));
    }

    /// The console ties a save to this ID.
    #[tokio::test]
    async fn every_copy_of_a_rom_gets_one_title_id() {
        let trimmed = cartridge(3000);
        let padded = |fill: u8| {
            let mut rom = trimmed.clone();
            rom.resize(64 * KIB, fill);
            rom
        };
        let mut wrong_checksum = trimmed.clone();
        wrong_checksum[HEADER_CHECKSUM] ^= 0xFF;

        let mut copies = vec![trimmed.clone(), padded(0xFF), padded(0x00), wrong_checksum];
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("game.gba");
        let output = dir.path().join("game.trimmed.gba");
        for fill in [0xFF, 0x00] {
            std::fs::write(&input, padded(fill)).unwrap();
            trim_rom(
                &NoProgress,
                input.clone(),
                output.clone(),
                true,
                CancelToken::new(),
            )
            .await
            .unwrap();
            let copy = std::fs::read(&output).unwrap();
            assert!(copy.len() < 64 * KIB);
            copies.push(copy);
        }

        for (index, copy) in copies.iter().enumerate() {
            let title_id = read(copy).unwrap().title_id;
            assert_eq!(title_id, 0x0004_0000_0EF4_9500, "copy {index}");
        }
    }

    #[test]
    fn a_wrong_header_checksum_is_repaired_with_a_warning() {
        let good = cartridge(3000);
        let mut bad = good.clone();
        bad[HEADER_CHECKSUM] ^= 0xFF;
        for (source, warns) in [(&good, false), (&bad, true)] {
            let (rom, warnings) =
                with_warnings(|warn| GbaRom::read(&mut Cursor::new(source), warn));
            assert!(rom.unwrap().data[..3000] == good[..]);
            assert_eq!(warnings.len(), usize::from(warns), "{warnings:?}");
        }
    }

    #[test]
    fn a_restore_footer_gives_way_to_the_padding_it_records() {
        let trimmed = cartridge(3072);
        let restored_len = 64 * KIB;
        let rom = read(&footered(&trimmed, 0x00, (restored_len - 3072) as u64)).unwrap();
        let data = &rom.data[..1024 * KIB];
        assert!(data[..3072] == trimmed[..]);
        assert!(data[3072..restored_len].iter().all(|&byte| byte == 0));
        assert!(data[restored_len..].iter().all(|&byte| byte == 0xFF));
    }

    #[test]
    fn only_a_rom_of_the_smallest_size_is_repeated() {
        let mib = 1024 * KIB;
        let smallest = read(&cartridge(mib)).unwrap().data;
        assert_eq!(smallest.len(), 4 * mib);
        assert!(smallest.chunks(mib).all(|copy| copy == &smallest[..mib]));

        let larger = read(&cartridge(mib + 1)).unwrap().data;
        assert_eq!(larger.len(), 2 * mib);
        assert!(larger[mib + 1..].iter().all(|&byte| byte == 0xFF));
    }

    #[test]
    fn roms_outside_the_cartridge_sizes_are_refused() {
        let max = MAX_ROM_LEN as usize;
        let trimmed = cartridge(3000);
        let largest = read(&footered(&trimmed, 0xFF, MAX_ROM_LEN - 3000)).unwrap();
        assert_eq!(largest.data.len(), max);
        for rom in [
            footered(&trimmed, 0xFF, MAX_ROM_LEN - 2999),
            cartridge(max + 1),
        ] {
            assert!(matches!(read(&rom), Err(GbaToCiaError::TooLarge(_))));
        }

        let short = &fixture()[..0xBF];
        for rom in [short.to_vec(), footered(short, 0xFF, 1000), Vec::new()] {
            assert!(matches!(read(&rom), Err(GbaToCiaError::TooShort(_))));
        }
    }

    #[test]
    fn a_rom_needs_the_fixed_header_byte_but_no_logo() {
        let mut rom = cartridge(3000);
        rom[0x04..0xA0].fill(0);
        assert!(read(&rom).is_ok());
        rom[0xB2] = 0;
        assert!(matches!(read(&rom), Err(GbaToCiaError::InvalidHeader(_))));
    }

    #[test]
    fn the_size_in_the_title_is_a_power_of_two() {
        const MIB: u64 = 1024 * 1024;
        for (len, in_title) in [
            (HEADER_LEN, 4 * MIB),
            (MIB, 4 * MIB),
            (MIB + 1, 2 * MIB),
            (16 * MIB + 1, 32 * MIB),
            (32 * MIB, 32 * MIB),
        ] {
            assert_eq!(image_len(len), in_title, "{len}");
        }
    }

    #[test]
    fn save_type_names_parse_back() {
        for save_type in GbaSaveType::ALL {
            assert_eq!(
                save_type.as_str().parse::<GbaSaveType>().unwrap(),
                save_type
            );
        }
        for name in ["", "flash", "SRAM"] {
            assert!(matches!(
                name.parse::<GbaSaveType>(),
                Err(GbaToCiaError::UnknownSaveType(_))
            ));
        }
    }

    #[test]
    fn title_ids_parse_only_in_the_allowed_range() {
        for (text, id) in [
            ("0004000000030000", 0x0004_0000_0003_0000),
            ("0004000000123400", 0x0004_0000_0012_3400),
            ("000400000fffFF00", 0x0004_0000_0FFF_FF00),
        ] {
            assert_eq!(parse_title_id(text).unwrap(), id);
        }
        for text in [
            "",
            "0004000000123",
            "00040000001234000",
            "000400000012340g",
            "+004000000123400",
            "0x04000000123400",
            "0004000E00123400",
            "0004000000123401",
            // Unique IDs 0x2FF and 0x100000.
            "000400000002FF00",
            "0004000010000000",
        ] {
            assert!(
                matches!(parse_title_id(text), Err(GbaToCiaError::InvalidTitleId(_))),
                "{text:?}"
            );
        }
    }
}
