//! Synthetic GBA and DS cartridge images for the trim tests.

#![cfg(test)]

use super::DS_LOGO_CHECKSUM;
use crate::nintendo::agb::NINTENDO_LOGO;

/// Byte the fixtures use as cartridge data; never a padding byte.
const DATA: u8 = 0x5A;

/// Builds a `len`-byte GBA image with data up to `data_end` and `fill` after
/// it.
pub fn gba_rom(len: usize, data_end: usize, fill: u8) -> Vec<u8> {
    let mut rom = vec![fill; len];
    rom[..data_end].fill(DATA);
    rom[0x04..0xA0].copy_from_slice(&NINTENDO_LOGO);
    rom
}

/// Appends a restore footer to `rom` that records `pad_len` removed bytes of
/// `fill`.
pub fn footered(rom: &[u8], fill: u8, pad_len: u64) -> Vec<u8> {
    [rom, &super::footer(fill, pad_len)].concat()
}

/// Builds a `len`-byte DS image with data up to `data_end` and `fill` after
/// it, whose header gives `used` as the data size and `capacity` as the chip
/// size code.
pub fn ds_rom(len: usize, data_end: usize, fill: u8, used: u32, capacity: u8) -> Vec<u8> {
    let mut rom = vec![fill; len];
    rom[..data_end].fill(DATA);
    rom[..0x214].fill(0);
    rom[0x14] = capacity;
    rom[0x80..0x84].copy_from_slice(&used.to_le_bytes());
    rom[0xC0..0x15C].copy_from_slice(&NINTENDO_LOGO);
    rom[0x15C..0x15E].copy_from_slice(&DS_LOGO_CHECKSUM);
    rom
}
