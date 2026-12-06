//! Decoder for DJW, the static Huffman secondary compression of VCDIFF
//! sections (secondary compressor id 1, `xdelta3-djw.h` in the reference
//! implementation). Each section decodes on its own; nothing carries over
//! between sections or windows.
//!
//! Bits are taken from the least significant bit of each byte upward, and
//! fixed-width fields and Huffman codes are read most significant bit
//! first. A section opens with the number of code tables (1 to 8, 3 bits)
//! and, with more than one, the sector size in output bytes (5 bits, in
//! units of 5). A code-length code follows: a count of 7 to 22 lengths
//! (4 bits) and the lengths themselves (4 bits each). Through that code
//! come the 256 code lengths of every table, sent as move-to-front indices
//! in which runs of the front value are a bijective base-2 count spelled
//! with two run digits; a length already zero in the previous table is
//! zero again and takes no bits. With more than one table, each table's
//! selector code length follows (3 bits each, one more symbol than tables),
//! then the table chosen for every sector, coded the same way. The symbols
//! come last, sector by sector.
//!
//! Corrupt input fails with an error, never a panic: code lengths that
//! describe no code or more codes than their lengths allow, oversized run
//! counts, out-of-range symbols and selectors, and the end of the section
//! are all checked.

use super::io::{self, Range};
use anyhow::{Context, Result, bail, ensure};

const ALPHABET: usize = 256;
const MAX_CODE_LEN: usize = 20;
/// Symbols of the code-length code: the two run digits, then move-to-front
/// indices 1 through [`MAX_CODE_LEN`].
const LENGTH_SYMBOLS: usize = MAX_CODE_LEN + 2;
/// The code-length code always sends at least this many lengths.
const MIN_LENGTH_COUNT: usize = 7;
const MAX_GROUPS: usize = 8;
const SECTOR_UNIT: usize = 5;
/// Symbols 0 and 1 are run digits; symbol `k` above them selects
/// move-to-front index `k - 1`.
const RUN_1: usize = 1;
/// Starting move-to-front order of the code lengths, likeliest first.
const LENGTH_ORDER: [u8; LENGTH_SYMBOLS - 1] = [
    0, 4, 5, 6, 7, 8, 9, 10, 3, 11, 2, 12, 13, 1, 14, 15, 16, 17, 18, 19, 20,
];

/// Decodes one DJW section of `size` output bytes, reading only as many
/// bytes of `input` as the bitstream needs.
pub(super) fn decode(input: &mut Range, size: usize) -> Result<Vec<u8>> {
    let mut bits = Bits {
        input,
        byte: 0,
        left: 0,
    };
    let groups = bits.read(3)? + 1;
    let (sector_size, sectors) = if groups > 1 {
        let sector_size = (bits.read(5)? + 1) * SECTOR_UNIT;
        (sector_size, size.div_ceil(sector_size))
    } else {
        (size, 1)
    };

    let length_code = {
        let count = bits.read(4)? + MIN_LENGTH_COUNT;
        let mut lengths = [0u8; LENGTH_SYMBOLS];
        for length in &mut lengths[..count] {
            *length = bits.read(4)? as u8;
        }
        Code::new(&lengths)?
    };
    let mut order = LENGTH_ORDER;
    let lengths = decode_mtf_runs(
        &mut bits,
        &length_code,
        &mut order,
        ALPHABET * groups,
        ALPHABET,
    )?;
    let tables = lengths
        .as_chunks::<ALPHABET>()
        .0
        .iter()
        .map(|table| Code::new(table))
        .collect::<Result<Vec<_>>>()?;

    let selectors = if groups > 1 {
        let mut lengths = [0u8; MAX_GROUPS + 1];
        for length in &mut lengths[..=groups] {
            *length = bits.read(3)? as u8;
        }
        let code = Code::new(&lengths[..=groups])?;
        let mut order: [u8; MAX_GROUPS + 1] = std::array::from_fn(|group| group as u8);
        decode_mtf_runs(&mut bits, &code, &mut order[..=groups], sectors, 0)?
    } else {
        vec![0]
    };

    let mut out = Vec::new();
    for &selector in &selectors {
        let table = tables
            .get(selector as usize)
            .context("a DJW sector selects a missing code table")?;
        let n = sector_size.min(size - out.len());
        for _ in 0..n {
            let symbol = table.decode(&mut bits)? as u8;
            io::reserve_within(&mut out, 1, size);
            out.push(symbol);
        }
    }
    Ok(out)
}

/// Decodes `count` values sent as move-to-front indices into `order`, with
/// runs of the front value spelled in the two run digits. With a nonzero
/// `skip`, a value whose counterpart `skip` places earlier is zero is zero
/// as well and takes no code.
fn decode_mtf_runs(
    bits: &mut Bits,
    code: &Code,
    order: &mut [u8],
    count: usize,
    skip: usize,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut run = 0usize;
    let mut digit = 0u32;
    let mut pending = None;
    while out.len() < count {
        let n = out.len();
        if skip != 0 && n >= skip && out[n - skip] == 0 {
            out.push(0);
        } else if run > 0 {
            out.push(order[0]);
            run -= 1;
        } else if let Some(index) = pending.take() {
            let moved = order
                .get_mut(..=index)
                .context("a DJW move-to-front index is out of range")?;
            moved.rotate_right(1);
            out.push(moved[0]);
        } else {
            let symbol = code.decode(bits)?;
            if symbol <= RUN_1 {
                // Digit `d` of the run count is worth (symbol + 1) << d.
                run = 1usize
                    .checked_shl(digit)
                    .and_then(|unit| unit.checked_mul(symbol + 1))
                    .filter(|&run| run <= count - n)
                    .context("a DJW run is longer than its table")?;
                digit += 1;
            } else {
                pending = Some(symbol - 1);
                digit = 0;
            }
        }
    }
    ensure!(run == 0, "a DJW run is longer than its table");
    Ok(out)
}

/// Canonical Huffman decoder: codes of one length are consecutive values
/// handed out in symbol order, and each length's first code is twice one
/// past the last code of the length below.
struct Code {
    /// Coded symbols ordered by code length, then by value.
    symbols: Vec<u8>,
    /// Per code length: the first code, one past the last code, and where
    /// that length's symbols start in `symbols`.
    first: [usize; MAX_CODE_LEN + 1],
    end: [usize; MAX_CODE_LEN + 1],
    start: [usize; MAX_CODE_LEN + 1],
    min_len: usize,
    max_len: usize,
}

impl Code {
    /// Builds the decoder for per-symbol code lengths, where 0 means the
    /// symbol is unused.
    fn new(lengths: &[u8]) -> Result<Self> {
        let mut count = [0usize; MAX_CODE_LEN + 1];
        for &length in lengths {
            *count
                .get_mut(length as usize)
                .context("a DJW code length is out of range")? += 1;
        }
        let used = |&length: &usize| count[length] > 0;
        let min_len = (1..=MAX_CODE_LEN)
            .find(used)
            .context("a DJW code has no symbols")?;
        let max_len = (1..=MAX_CODE_LEN).rev().find(used).unwrap_or(min_len);

        let mut code = Self {
            symbols: Vec::new(),
            first: [0; MAX_CODE_LEN + 1],
            end: [0; MAX_CODE_LEN + 1],
            start: [0; MAX_CODE_LEN + 1],
            min_len,
            max_len,
        };
        let mut next = 0usize;
        let mut coded = 0usize;
        for length in min_len..=max_len {
            code.first[length] = next;
            code.start[length] = coded;
            next += count[length];
            ensure!(
                next <= 1 << length,
                "DJW code lengths describe more codes than they can hold"
            );
            code.end[length] = next;
            coded += count[length];
            next <<= 1;
        }

        let mut slot = code.start;
        code.symbols = vec![0; coded];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                code.symbols[slot[length as usize]] = symbol as u8;
                slot[length as usize] += 1;
            }
        }
        Ok(code)
    }

    fn decode(&self, bits: &mut Bits) -> Result<usize> {
        let mut value = 0usize;
        for length in 1..=self.max_len {
            value = (value << 1) | bits.bit()?;
            if length >= self.min_len && value < self.end[length] {
                return value
                    .checked_sub(self.first[length])
                    .and_then(|offset| self.symbols.get(self.start[length] + offset))
                    .map(|&symbol| symbol as usize)
                    .context("invalid DJW code");
            }
        }
        bail!("invalid DJW code")
    }
}

/// Bit reader over a section that loads each byte only when its first bit
/// is needed, so the bytes consumed are exactly the bytes the code uses.
struct Bits<'r, 'a> {
    input: &'r mut Range<'a>,
    byte: u8,
    left: u32,
}

impl Bits<'_, '_> {
    fn bit(&mut self) -> Result<usize> {
        if self.left == 0 {
            self.byte = self.input.byte().context("DJW section ends early")?;
            self.left = 8;
        }
        let bit = self.byte & 1;
        self.byte >>= 1;
        self.left -= 1;
        Ok(bit as usize)
    }

    fn read(&mut self, width: u32) -> Result<usize> {
        (0..width).try_fold(0, |value, _| Ok((value << 1) | self.bit()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packs fields the way a DJW section stores them: each value most
    /// significant bit first, bits filling each byte from its lowest bit.
    #[derive(Default)]
    struct BitWriter {
        bytes: Vec<u8>,
        bits: usize,
    }

    impl BitWriter {
        fn put(&mut self, width: u32, value: usize) -> &mut Self {
            for shift in (0..width).rev() {
                if self.bits % 8 == 0 {
                    self.bytes.push(0);
                }
                let bit = ((value >> shift) & 1) as u8;
                *self.bytes.last_mut().unwrap() |= bit << (self.bits % 8);
                self.bits += 1;
            }
            self
        }
    }

    /// Code-length code of the hand-built sections: run digit 0 is `0`, run
    /// digit 1 is `10`, move-to-front index 1 is `11`.
    const RUN_0: (u32, usize) = (1, 0b0);
    const RUN_1: (u32, usize) = (2, 0b10);
    const NEXT: (u32, usize) = (2, 0b11);

    /// Opens a one-table section whose code-length code has `lengths`.
    fn header(lengths: [usize; 7]) -> BitWriter {
        let mut w = BitWriter::default();
        w.put(3, 0).put(4, 0);
        for length in lengths {
            w.put(4, length);
        }
        w
    }

    /// One table coding `A` as `0000` and `B` as `0001`, then `ABBA`.
    fn abba() -> Vec<u8> {
        let mut w = header([1, 2, 2, 0, 0, 0, 0]);
        // Lengths: 65 zeros (bijective base-2 digits 1,2,1,1,1,1), a 4 at
        // index 1, the 4 again from the front, a 0 back from index 1, then
        // 188 zeros (digits 2,1,2,2,2,2,1).
        let codes = [RUN_0, RUN_1, RUN_0, RUN_0, RUN_0, RUN_0, NEXT, RUN_0, NEXT]
            .into_iter()
            .chain([RUN_1, RUN_0, RUN_1, RUN_1, RUN_1, RUN_1, RUN_0]);
        for (width, code) in codes {
            w.put(width, code);
        }
        for symbol in [0, 1, 1, 0] {
            w.put(4, symbol);
        }
        w.bytes
    }

    fn decode_bytes(bytes: &[u8], size: usize) -> Result<Vec<u8>> {
        let mut input = Range::from_bytes(bytes);
        let out = decode(&mut input, size)?;
        ensure!(input.remaining() == 0, "unused input");
        Ok(out)
    }

    #[test]
    fn decodes_a_hand_built_section() {
        assert_eq!(decode_bytes(&abba(), 4).unwrap(), b"ABBA");
    }

    #[test]
    fn a_truncated_section_is_an_error() {
        let bytes = abba();
        assert!(decode_bytes(&bytes[..bytes.len() - 1], 4).is_err());
        // Two more symbols need bits past the last byte.
        assert!(decode_bytes(&bytes, 6).is_err());
    }

    #[test]
    fn code_lengths_that_are_all_zero_are_an_error() {
        let w = header([0; 7]);
        let err = decode_bytes(&w.bytes, 4).unwrap_err();
        assert!(err.to_string().contains("no symbols"), "{err}");
    }

    #[test]
    fn over_subscribed_code_lengths_are_an_error() {
        // Three one-bit codes cannot exist.
        let w = header([1, 1, 1, 0, 0, 0, 0]);
        let err = decode_bytes(&w.bytes, 4).unwrap_err();
        assert!(err.to_string().contains("more codes"), "{err}");
    }

    #[test]
    fn a_run_longer_than_its_table_is_an_error() {
        // Nine run digits of 1 add up to 511 lengths, past the table's 256.
        let mut w = header([1, 2, 2, 0, 0, 0, 0]);
        for _ in 0..9 {
            w.put(RUN_0.0, RUN_0.1);
        }
        let err = decode_bytes(&w.bytes, 4).unwrap_err();
        assert!(err.to_string().contains("run"), "{err}");
    }
}
