//! VCDIFF decoder for the delta file format of RFC 3284.
//!
//! The header magic is `D6 C3 C4 00` followed by a header indicator. With
//! indicator bit 0 set, one byte naming the secondary compressor follows
//! right away: 1 is DJW (see [`super::djw`]) and 2 is LZMA; FGK (16) and
//! any other id are rejected, as are application-defined code tables
//! (indicator bit 1). An application header (indicator bit 2) of up to
//! 64 KiB is read for BLAKE3 digests of the source and the target (see
//! [`armor_digests`]); a longer one is skipped. A source digest is checked
//! against the whole source before any window is decoded, and a target
//! digest against the output after the last window, hashed as each window
//! is read back for its Adler32.
//!
//! Each window declares its source segment (`VCD_SOURCE` from the source
//! file, `VCD_TARGET` from the output written so far, never both), a target
//! window size capped at 1 GiB with the total output capped at the source
//! size plus 1 GiB, three length-delimited sections (data for ADDs and
//! RUNs, instructions, COPY addresses), and an optional Adler32 of the
//! decoded window, which sits right after the section lengths. Instructions
//! come from the RFC's default code table; COPY addresses go through the
//! near/same address caches. A COPY may read target bytes written earlier
//! in the same window, including overlapping forward copies, and a match
//! that starts in the source segment may run on into the target window.
//!
//! The window's delta indicator flags which of the three sections are
//! compressed, which only a header that names a compressor allows, and only
//! in target windows of at most 64 MiB. A compressed section is its decoded
//! size followed by the compressed bytes, which must decode to exactly that
//! size and be used up. The data section may decode to at most the target
//! window size, the instruction and address sections to at most twice it
//! each, and the three together to at most three times it. DJW sections
//! decode on their own. LZMA sections continue one xz stream per section
//! type across all windows: the first compressed section of a type carries
//! the stream header, each later one carries the next flushed part, and a
//! section must end where its stream reaches a chunk boundary.
//!
//! Every declared size is bounded by its section, the window, or the
//! output written so far before it is used. Uncompressed sections stream
//! from the file; compressed ones decode into memory, into buffers that
//! grow as bytes decode and never past the declared size. The worst case
//! is a crafted patch: up to 192 MiB of decoded sections for one 64 MiB
//! window, plus a dictionary of up to 64 MiB for each of the three LZMA
//! streams, about 400 MiB in all.

use super::djw;
use super::io::{self, Range};
use crate::util::{CancelToken, Cancelled};
use anyhow::{Context, Result, bail, ensure};
use lzma_rust2::XzReader;
use std::fs::File;
use std::path::Path;

const VCD_SOURCE: u8 = 0x01;
const VCD_TARGET: u8 = 0x02;
/// Extension bit carried in the window indicator: four big-endian bytes of
/// Adler32 over the decoded window follow the section lengths.
const VCD_CHECKSUM: u8 = 0x04;

const DJW_ID: u8 = 1;
const LZMA_ID: u8 = 2;
const FGK_ID: u8 = 16;

/// Largest target window whose sections may be compressed, the reference
/// implementation's hard window cap. It also bounds every decoded section
/// to twice that.
const MAX_COMPRESSED_WINDOW: u64 = 64 << 20;
/// Memory cap for one LZMA section stream: the largest compression preset
/// uses a 64 MiB dictionary, which the xz decoder counts as 65640 KiB.
const LZMA_MEM_LIMIT_KIB: u32 = 65 * 1024;
/// Application headers up to this size are read for digests; longer ones
/// are skipped unread.
const MAX_APP_HEADER: u64 = 64 << 10;

const NOOP: u8 = 0;
const ADD: u8 = 1;
const RUN: u8 = 2;
const COPY: u8 = 3;

#[derive(Clone, Copy)]
struct Instruction {
    inst: u8,
    size: u8,
    mode: u8,
}

pub(super) fn apply(
    patch_path: &Path,
    source_path: &Path,
    out: &File,
    buf: &mut [u8],
    cancel: &CancelToken,
) -> Result<()> {
    let patch = File::open(patch_path).context("opening the VCDIFF patch")?;
    let patch_len = patch.metadata()?.len();
    ensure!(patch_len >= 5, "not a VCDIFF patch: too short");
    let mut head = [0u8; 5];
    io::read_at(&patch, &mut head, 0, "reading the VCDIFF header")?;
    ensure!(
        head[0] == 0xD6 && head[1] == 0xC3 && head[2] == 0xC4 && head[3] == 0x00,
        "not a VCDIFF patch: bad magic"
    );
    let indicator = head[4];
    ensure!(
        indicator & 0x02 == 0,
        "VCDIFF patch carries an application-defined code table, which is not supported"
    );

    let mut r = Range::new(&patch, 5, patch_len);
    let mut secondary = if indicator & 0x01 != 0 {
        let compressor = match r.byte()? {
            DJW_ID => Compressor::Djw,
            LZMA_ID => Compressor::Lzma,
            FGK_ID => bail!("VCDIFF patch uses FGK secondary compression, which is not supported"),
            other => bail!("VCDIFF patch uses unknown secondary compression id {other}"),
        };
        Some(Secondary {
            compressor,
            xz: [None, None, None],
        })
    } else {
        None
    };
    let (target_digest, source_digest) = if indicator & 0x04 != 0 {
        let len = r.varint_rfc()?;
        if len <= MAX_APP_HEADER {
            let mut header = vec![0; len as usize];
            r.take(&mut header)?;
            armor_digests(&header)
        } else {
            r.skip(len)?;
            (None, None)
        }
    } else {
        (None, None)
    };

    let source = File::open(source_path).context("opening the source")?;
    let source_len = source.metadata()?.len();
    if let Some(expected) = source_digest {
        let mut hasher = blake3::Hasher::new();
        io::for_chunks(&source, 0, source_len, buf, cancel, |chunk| {
            hasher.update(chunk);
        })?;
        let actual = hasher.finalize();
        ensure!(
            actual == expected,
            "source does not match the patch: expected BLAKE3 {expected}, source has {actual}"
        );
    }
    let mut target = target_digest.map(|_| blake3::Hasher::new());
    let table = default_code_table();
    let mut written = 0u64;
    while r.remaining() > 0 {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        decode_window(
            &mut r,
            &mut secondary,
            &source,
            source_len,
            out,
            &mut written,
            target.as_mut(),
            &table,
            buf,
            cancel,
        )?;
    }
    if let (Some(expected), Some(hasher)) = (target_digest, &target) {
        let actual = hasher.finalize();
        ensure!(
            actual == expected,
            "patched output does not match the patch: expected BLAKE3 {expected}, output has {actual}"
        );
    }
    Ok(())
}

/// Reads the BLAKE3 digests, as `(target, source)`, that an application
/// header may carry. The header is text up to its first NUL, split on `/`
/// into at most four fields: target name, target compression, source name,
/// source compression. A name carries a digest when it ends in `#` and
/// exactly 64 lowercase hex digits after its last `#`. The target name
/// counts only with two or four fields, the source name only with four.
fn armor_digests(header: &[u8]) -> (Option<blake3::Hash>, Option<blake3::Hash>) {
    fn digest(name: &[u8]) -> Option<blake3::Hash> {
        let hex = &name[name.iter().rposition(|&byte| byte == b'#')? + 1..];
        let lowercase_hex = hex.len() == 64
            && hex
                .iter()
                .all(|&byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        lowercase_hex.then(|| blake3::Hash::from_hex(hex).ok())?
    }
    let end = header
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(header.len());
    let fields: Vec<&[u8]> = header[..end].splitn(4, |&byte| byte == b'/').collect();
    match fields[..] {
        [target, _] => (digest(target), None),
        [target, _, source, _] => (digest(target), digest(source)),
        _ => (None, None),
    }
}

#[derive(Clone, Copy)]
enum Compressor {
    Djw,
    Lzma,
}

/// The secondary compressor a patch header names, with the LZMA decoder
/// state that carries over from window to window.
struct Secondary<'a> {
    compressor: Compressor,
    /// One xz stream per section type (data, instructions, addresses),
    /// opened by the first compressed section of that type.
    xz: [Option<XzReader<Range<'a>>>; 3],
}

impl<'a> Secondary<'a> {
    /// Decodes the compressed section `section` of type `kind` (0 data,
    /// 1 instructions, 2 addresses), using it up.
    fn decode(&mut self, kind: usize, section: &mut Range<'a>, max: u64) -> Result<Vec<u8>> {
        let size = section.varint_rfc()?;
        ensure!(
            (1..=max).contains(&size),
            "a compressed section declares {size} decoded bytes, outside 1..={max}"
        );
        let size = size as usize;
        let decoded = match self.compressor {
            Compressor::Djw => {
                let decoded = djw::decode(section, size)?;
                ensure!(
                    section.remaining() == 0,
                    "a DJW section has bytes left after its data"
                );
                decoded
            }
            Compressor::Lzma => {
                // Scoped here: in scope elsewhere, `Read::take` would shadow
                // `Range::take`.
                use std::io::Read;
                let rest = section.split(section.remaining())?;
                // Taken out so a reader that failed is dropped, never reused.
                let mut xz = match self.xz[kind].take() {
                    Some(mut xz) => {
                        *xz.inner_mut() = rest;
                        xz
                    }
                    None => XzReader::new_mem_limit(rest, false, LZMA_MEM_LIMIT_KIB),
                };
                let mut decoded = Vec::new();
                while decoded.len() < size {
                    let start = decoded.len();
                    let stretch = (size - start).min(io::COPY_CHUNK_BYTES);
                    io::reserve_within(&mut decoded, stretch, size);
                    decoded.resize(start + stretch, 0);
                    xz.read_exact(&mut decoded[start..])
                        .context("decoding an LZMA section")?;
                }
                ensure!(
                    xz.inner().remaining() == 0,
                    "an LZMA section has bytes left after its data"
                );
                // The decoder buffers a whole LZMA2 chunk, so an empty input
                // alone does not prove the chunk ended with the section. One
                // more byte must find nothing: at a chunk boundary the
                // decoder asks the empty section for the next chunk header
                // and fails before changing any state, so it can carry on
                // with the next window's section.
                match xz.read(&mut [0]) {
                    Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {}
                    Ok(_) => bail!("an LZMA section does not end where its declared data ends"),
                    Err(error) => {
                        return Err(anyhow::Error::new(error).context("decoding an LZMA section"));
                    }
                }
                self.xz[kind] = Some(xz);
                decoded
            }
        };
        ensure!(
            decoded.len() == size,
            "a compressed section decodes to {} bytes but declares {size}",
            decoded.len()
        );
        Ok(decoded)
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_window<'a>(
    r: &mut Range<'a>,
    secondary: &mut Option<Secondary<'a>>,
    source: &File,
    source_len: u64,
    out: &File,
    written: &mut u64,
    mut target: Option<&mut blake3::Hasher>,
    table: &[(Instruction, Instruction); 256],
    buf: &mut [u8],
    cancel: &CancelToken,
) -> Result<()> {
    let indicator = r.byte()?;
    ensure!(
        indicator & !(VCD_SOURCE | VCD_TARGET | VCD_CHECKSUM) == 0,
        "unknown window indicator bits {indicator:#04x}"
    );
    ensure!(
        indicator & (VCD_SOURCE | VCD_TARGET) != (VCD_SOURCE | VCD_TARGET),
        "VCD_SOURCE and VCD_TARGET cannot both be set"
    );
    let (seg_len, seg_pos) = if indicator & (VCD_SOURCE | VCD_TARGET) != 0 {
        (r.varint_rfc()?, r.varint_rfc()?)
    } else {
        (0, 0)
    };
    let segment_in_target = indicator & VCD_TARGET != 0;
    if segment_in_target {
        ensure!(
            seg_pos
                .checked_add(seg_len)
                .is_some_and(|end| end <= *written),
            "the target source segment reaches past the output written so far"
        );
    } else {
        ensure!(
            seg_pos
                .checked_add(seg_len)
                .is_some_and(|end| end <= source_len),
            "the source segment reaches past the source file"
        );
    }

    let delta_len = r.varint_rfc()?;
    let mut body = r.split(delta_len)?;
    let target_size = body.varint_rfc()?;
    ensure!(
        target_size <= io::MAX_GROWTH,
        "target window of {target_size} bytes exceeds the {} MiB cap",
        io::MAX_GROWTH >> 20
    );
    ensure!(
        written
            .checked_add(target_size)
            .is_some_and(|total| total <= source_len.saturating_add(io::MAX_GROWTH)),
        "the total output exceeds the source size plus the {} MiB cap",
        io::MAX_GROWTH >> 20
    );
    let delta_indicator = body.byte()?;
    ensure!(
        delta_indicator & !0x07 == 0,
        "unknown delta indicator bits {delta_indicator:#04x}"
    );
    let data_len = body.varint_rfc()?;
    let inst_len = body.varint_rfc()?;
    let addr_len = body.varint_rfc()?;
    let sections = data_len
        .checked_add(inst_len)
        .and_then(|total| total.checked_add(addr_len))
        .context("window section lengths overflow")?;
    // The optional Adler32 sits right after the section lengths, before the
    // data section.
    let expected_checksum = if indicator & VCD_CHECKSUM != 0 {
        Some(u32::from_be_bytes(body.read_array::<4>()?))
    } else {
        None
    };
    ensure!(
        sections == body.remaining(),
        "window section lengths disagree with the delta encoding"
    );
    let mut sections = [
        body.split(data_len)?,
        body.split(inst_len)?,
        body.split(addr_len)?,
    ];
    let mut decoded: [Vec<u8>; 3] = Default::default();
    if delta_indicator != 0 {
        let secondary = secondary
            .as_mut()
            .context("window sections are compressed, but the header names no compressor")?;
        ensure!(
            target_size <= MAX_COMPRESSED_WINDOW,
            "target window of {target_size} bytes exceeds the {} MiB cap for compressed sections",
            MAX_COMPRESSED_WINDOW >> 20
        );
        let mut budget = 3 * target_size;
        for (kind, (section, bytes)) in sections.iter_mut().zip(&mut decoded).enumerate() {
            if delta_indicator & (1 << kind) != 0 {
                // ADD and RUN turn every data byte into output, so data
                // never outgrows the window.
                let cap = if kind == 0 {
                    target_size
                } else {
                    2 * target_size
                };
                *bytes = secondary.decode(kind, section, cap.min(budget))?;
                budget -= bytes.len() as u64;
            }
        }
    }
    let [data, inst, addr] = sections;
    let pick = |kind: usize, raw: Range<'a>| {
        if delta_indicator & (1 << kind) != 0 {
            Range::from_bytes(&decoded[kind])
        } else {
            raw
        }
    };
    let mut data = pick(0, data);
    let mut inst = pick(1, inst);
    let mut addr = pick(2, addr);

    let mut near = [0u64; 4];
    let mut same = [0u64; 3 * 256];
    let mut next_slot = 0usize;
    let window_start = *written;
    let mut wpos = 0u64;
    while inst.remaining() > 0 {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        let index = inst.byte()? as usize;
        let (first, second) = table[index];
        for instruction in [first, second] {
            if instruction.inst == NOOP {
                continue;
            }
            let size = if instruction.size == 0 {
                inst.varint_rfc()?
            } else {
                instruction.size as u64
            };
            let target_end = wpos
                .checked_add(size)
                .filter(|end| *end <= target_size)
                .context("an instruction writes past the target window")?;
            match instruction.inst {
                ADD => {
                    io::transfer(&mut data, out, window_start + wpos, size, buf, cancel)?;
                    wpos = target_end;
                }
                RUN => {
                    let fill = data.byte()?;
                    io::write_fill(out, window_start + wpos, fill, size, buf, cancel)?;
                    wpos = target_end;
                }
                COPY => {
                    let here = seg_len + wpos;
                    let address = decode_address(
                        &mut addr,
                        &mut near,
                        &mut same,
                        &mut next_slot,
                        instruction.mode,
                        here,
                    )?;
                    // The cursor must sit inside the address space built so
                    // far: the source segment plus the target bytes already
                    // written. A copy may run past `here` into bytes this
                    // same instruction is still writing.
                    ensure!(
                        address < here,
                        "COPY reads target bytes that are not written yet"
                    );
                    let dest = window_start + wpos;
                    if address < seg_len {
                        // The match starts in the source segment and may run
                        // on into the target window being constructed.
                        let from_seg = (seg_len - address).min(size);
                        if segment_in_target {
                            io::copy_within_file(
                                out,
                                seg_pos + address,
                                dest,
                                from_seg,
                                buf,
                                cancel,
                            )?;
                        } else {
                            io::copy_range(
                                source,
                                Some(source_len),
                                seg_pos + address,
                                out,
                                dest,
                                from_seg,
                                buf,
                                cancel,
                            )?;
                        }
                        if from_seg < size {
                            io::copy_within_file(
                                out,
                                window_start,
                                dest + from_seg,
                                size - from_seg,
                                buf,
                                cancel,
                            )?;
                        }
                    } else {
                        io::copy_within_file(
                            out,
                            window_start + (address - seg_len),
                            dest,
                            size,
                            buf,
                            cancel,
                        )?;
                    }
                    wpos = target_end;
                }
                other => bail!("unknown instruction {other}"),
            }
        }
    }
    ensure!(
        wpos == target_size,
        "window produced {wpos} bytes but declares {target_size}"
    );
    *written += wpos;
    // A finished window never changes again, so one read-back feeds both
    // its Adler32 and the running target digest.
    let mut adler = expected_checksum.map(|_| Adler32::new());
    if adler.is_some() || target.is_some() {
        io::for_chunks(out, window_start, wpos, buf, cancel, |chunk| {
            if let Some(adler) = adler.as_mut() {
                adler.update(chunk);
            }
            if let Some(target) = target.as_deref_mut() {
                target.update(chunk);
            }
        })?;
    }
    if let (Some(expected), Some(adler)) = (expected_checksum, adler) {
        let actual = adler.finish();
        ensure!(
            actual == expected,
            "window Adler32 checksum mismatch: expected {expected:#010x}, got {actual:#010x}"
        );
    }
    Ok(())
}

/// Decodes a COPY address per RFC 3284 section 5.3 and updates the caches.
fn decode_address(
    addr: &mut Range,
    near: &mut [u64; 4],
    same: &mut [u64; 3 * 256],
    next_slot: &mut usize,
    mode: u8,
    here: u64,
) -> Result<u64> {
    let address = match mode {
        0 => addr.varint_rfc()?,
        1 => here
            .checked_sub(addr.varint_rfc()?)
            .context("a HERE-mode COPY address is negative")?,
        2..=5 => near[mode as usize - 2]
            .checked_add(addr.varint_rfc()?)
            .context("a NEAR-mode COPY address overflows")?,
        6..=8 => {
            let slot = (mode as usize - 6) * 256 + addr.byte()? as usize;
            same[slot]
        }
        _ => bail!("invalid COPY address mode {mode}"),
    };
    near[*next_slot] = address;
    *next_slot = (*next_slot + 1) % near.len();
    same[(address % same.len() as u64) as usize] = address;
    Ok(address)
}

/// Builds the default code table of RFC 3284 section 5.4: a RUN, 18 ADDs,
/// 9 modes of 16 COPYs, ADD+COPY pairs, and COPY+ADD pairs.
fn default_code_table() -> [(Instruction, Instruction); 256] {
    fn put(
        table: &mut [(Instruction, Instruction); 256],
        index: &mut usize,
        first: Instruction,
        second: Instruction,
    ) {
        table[*index] = (first, second);
        *index += 1;
    }
    let noop = Instruction {
        inst: NOOP,
        size: 0,
        mode: 0,
    };
    let mut table = [(noop, noop); 256];
    let mut index = 0usize;
    put(
        &mut table,
        &mut index,
        Instruction {
            inst: RUN,
            size: 0,
            mode: 0,
        },
        noop,
    );
    for size in 0..=17u8 {
        put(
            &mut table,
            &mut index,
            Instruction {
                inst: ADD,
                size,
                mode: 0,
            },
            noop,
        );
    }
    for mode in 0..=8u8 {
        put(
            &mut table,
            &mut index,
            Instruction {
                inst: COPY,
                size: 0,
                mode,
            },
            noop,
        );
        for size in 4..=18u8 {
            put(
                &mut table,
                &mut index,
                Instruction {
                    inst: COPY,
                    size,
                    mode,
                },
                noop,
            );
        }
    }
    for mode in 0..=5u8 {
        for add in 1..=4u8 {
            for size in 4..=6u8 {
                put(
                    &mut table,
                    &mut index,
                    Instruction {
                        inst: ADD,
                        size: add,
                        mode: 0,
                    },
                    Instruction {
                        inst: COPY,
                        size,
                        mode,
                    },
                );
            }
        }
    }
    for mode in 6..=8u8 {
        for add in 1..=4u8 {
            put(
                &mut table,
                &mut index,
                Instruction {
                    inst: ADD,
                    size: add,
                    mode: 0,
                },
                Instruction {
                    inst: COPY,
                    size: 4,
                    mode,
                },
            );
        }
    }
    for mode in 0..=8u8 {
        put(
            &mut table,
            &mut index,
            Instruction {
                inst: COPY,
                size: 4,
                mode,
            },
            Instruction {
                inst: ADD,
                size: 1,
                mode: 0,
            },
        );
    }
    debug_assert_eq!(index, 256);
    table
}

/// Running Adler32, fed chunk by chunk.
struct Adler32 {
    a: u32,
    b: u32,
}

impl Adler32 {
    fn new() -> Self {
        Self { a: 1, b: 0 }
    }

    fn update(&mut self, chunk: &[u8]) {
        // 5552 bytes is the longest run that cannot overflow the 32-bit
        // accumulators, so fold the modulo once per sub-slice.
        for sub in chunk.chunks(5552) {
            for &byte in sub {
                self.a += byte as u32;
                self.b += self.a;
            }
            self.a %= 65_521;
            self.b %= 65_521;
        }
    }

    fn finish(&self) -> u32 {
        (self.b << 16) | self.a
    }
}

#[cfg(test)]
mod tests {
    use super::super::io::test_support::rfc_varint;
    use super::super::test_support::{apply_err, apply_ok};
    use super::super::{CancelToken, Patch};

    const MAGIC: &[u8] = &[0xD6, 0xC3, 0xC4, 0x00];

    fn adler32(data: &[u8]) -> u32 {
        let mut a: u32 = 1;
        let mut b: u32 = 0;
        for &byte in data {
            a = (a + byte as u32) % 65_521;
            b = (b + a) % 65_521;
        }
        (b << 16) | a
    }

    /// Assembles a window: an indicator, an optional source segment, and
    /// (target size, data, instructions, addresses, [checksum]). The
    /// checksum, when present, sits right after the section lengths.
    fn window(
        indicator: u8,
        seg: Option<(u64, u64)>,
        target: u64,
        data: &[u8],
        inst: &[u8],
        addr: &[u8],
        checksum: Option<u32>,
    ) -> Vec<u8> {
        let mut body = rfc_varint(target);
        body.push(0); // delta indicator: no compressed sections
        body.extend(rfc_varint(data.len() as u64));
        body.extend(rfc_varint(inst.len() as u64));
        body.extend(rfc_varint(addr.len() as u64));
        if let Some(checksum) = checksum {
            body.extend(checksum.to_be_bytes());
        }
        body.extend_from_slice(data);
        body.extend_from_slice(inst);
        body.extend_from_slice(addr);
        let mut out = vec![indicator];
        if let Some((seg_len, seg_pos)) = seg {
            out.extend(rfc_varint(seg_len));
            out.extend(rfc_varint(seg_pos));
        }
        out.extend(rfc_varint(body.len() as u64));
        out.extend(body);
        out
    }

    #[test]
    fn round_trips_add_run_copy_and_overlapping_copy() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let source = b"abcdef";
        let mut patch = MAGIC.to_vec();
        patch.push(0); // header indicator
        // Window 1 from the source segment: ADD "wx", RUN 'q' x2,
        // COPY 4 from address 0 -> "wxqqabcd".
        patch.extend(window(
            0x01,
            Some((6, 0)),
            8,
            b"wxq",
            &[3, 0, 2, 20],
            &[0],
            None,
        ));
        // Window 2 with no segment: ADD "A", COPY 3 from address 0 with a
        // one-byte forward overlap -> "AAAA".
        patch.extend(window(0x00, None, 4, b"A", &[2, 19, 3], &[0], None));
        let output = apply_ok(dir.path(), "delta.vcdiff", &patch, source, &cancel);
        assert_eq!(output, b"wxqqabcdAAAA");
        let parsed = Patch::open(&dir.path().join("delta.vcdiff"), &CancelToken::new()).unwrap();
        assert_eq!(parsed.format(), "vcdiff");
    }

    #[test]
    fn copy_crossing_from_the_segment_into_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        // Segment "abcd" (4 bytes): ADD "XY", then COPY 6 from address 2.
        // The match covers segment bytes 2..4 and continues into the target
        // window's first two bytes: target "XY" + "cd" + "XY" (8 bytes).
        let patch_bytes = window(0x01, Some((4, 0)), 8, b"XY", &[3, 19, 6], &[2], None);
        let mut patch = MAGIC.to_vec();
        patch.push(0);
        patch.extend(patch_bytes);
        let output = apply_ok(dir.path(), "cross.vcdiff", &patch, b"abcd", &cancel);
        // Six copied bytes: segment "cd", the window's "XY", then the
        // copy's own output repeats with period four: "cdXYcd".
        assert_eq!(output, b"XYcdXYcd");
    }

    #[test]
    fn a_target_side_copy_cannot_read_unwritten_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        // No segment: every address is target-side, and address 0 with
        // nothing written yet must fail.
        let patch_bytes = window(0x00, None, 3, &[], &[19, 3], &[0], None);
        let mut patch = MAGIC.to_vec();
        patch.push(0);
        patch.extend(patch_bytes);
        let err = apply_err(dir.path(), "future.vcdiff", &patch, b"abc", &cancel);
        assert!(err.to_string().contains("not written yet"), "{err}");
    }

    #[test]
    fn verifies_the_window_adler32() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let decoded = b"wxqqabcd";
        let mut patch = MAGIC.to_vec();
        patch.push(0);
        patch.extend(window(
            0x01 | 0x04,
            Some((6, 0)),
            8,
            b"wxq",
            &[3, 0, 2, 20],
            &[0],
            Some(adler32(decoded)),
        ));
        let output = apply_ok(dir.path(), "sum.vcdiff", &patch, b"abcdef", &cancel);
        assert_eq!(output, decoded);

        let mut bad = MAGIC.to_vec();
        bad.push(0);
        bad.extend(window(
            0x01 | 0x04,
            Some((6, 0)),
            8,
            b"wxq",
            &[3, 0, 2, 20],
            &[0],
            Some(adler32(b"wrong!!!")),
        ));
        let err = apply_err(dir.path(), "badsum.vcdiff", &bad, b"abcdef", &cancel);
        assert!(err.to_string().contains("Adler32"), "{err}");
    }

    #[test]
    fn rejects_secondary_compression() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        // FGK (16) and an id no compressor uses.
        for id in [16, 3] {
            let mut patch = MAGIC.to_vec();
            patch.extend([0x01, id]);
            patch.extend(window(0x00, None, 1, &[], &[2], &[], None));
            let err = apply_err(dir.path(), "second.vcdiff", &patch, b"abc", &cancel);
            assert!(err.to_string().contains("secondary compression"), "{err}");
        }
    }

    /// Assembles a window with no source segment and no checksum whose
    /// delta indicator is `delta`; compressed sections come encoded.
    fn compressed_window(delta: u8, target: u64, sections: [&[u8]; 3]) -> Vec<u8> {
        let mut body = rfc_varint(target);
        body.push(delta);
        for section in sections {
            body.extend(rfc_varint(section.len() as u64));
        }
        for section in sections {
            body.extend_from_slice(section);
        }
        let mut out = vec![0x00];
        out.extend(rfc_varint(body.len() as u64));
        out.extend(body);
        out
    }

    /// A header naming secondary compressor `id`, then `window`.
    fn secondary_patch(id: u8, window: Vec<u8>) -> Vec<u8> {
        let mut patch = MAGIC.to_vec();
        patch.extend([0x01, id]);
        patch.extend(window);
        patch
    }

    #[test]
    fn compressed_sections_need_a_header_compressor() {
        let dir = tempfile::tempdir().unwrap();
        let mut patch = MAGIC.to_vec();
        patch.push(0);
        patch.extend(compressed_window(0x01, 1, [&[1, 0], &[2], &[]]));
        let err = apply_err(
            dir.path(),
            "none.vcdiff",
            &patch,
            b"abc",
            &CancelToken::new(),
        );
        assert!(err.to_string().contains("names no compressor"), "{err}");
    }

    #[test]
    fn rejects_unknown_delta_indicator_bits() {
        let dir = tempfile::tempdir().unwrap();
        let patch = secondary_patch(1, compressed_window(0x08, 1, [&[b'x'], &[2], &[]]));
        let err = apply_err(
            dir.path(),
            "bits.vcdiff",
            &patch,
            b"abc",
            &CancelToken::new(),
        );
        assert!(err.to_string().contains("delta indicator"), "{err}");
    }

    #[test]
    fn rejects_decoded_section_sizes_outside_the_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        // A two-byte target allows a data section of 1 to 2 decoded bytes
        // and an instruction section of 1 to 4.
        for (delta, size) in [(0x01, 0), (0x01, 3), (0x02, 5)] {
            let mut section = rfc_varint(size);
            section.extend([0xFF; 8]);
            let sections: [&[u8]; 3] = if delta == 0x01 {
                [&section, &[3], &[]]
            } else {
                [&[], &section, &[]]
            };
            let patch = secondary_patch(1, compressed_window(delta, 2, sections));
            let err = apply_err(dir.path(), "size.vcdiff", &patch, b"abc", &cancel);
            assert!(err.to_string().contains("outside"), "{size}: {err}");
        }
    }

    /// An xz stream of `data` cut right after its first LZMA2 chunk, where
    /// a section ends at a flush: no end marker, index or footer follow.
    /// Also returns the chunk's control byte.
    fn xz_flushed(data: &[u8]) -> (Vec<u8>, u8) {
        use std::io::Write;
        let mut writer =
            lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::default()).unwrap();
        writer.write_all(data).unwrap();
        let stream = writer.finish().unwrap();
        let chunk = 12 + (stream[12] as usize + 1) * 4;
        let control = stream[chunk];
        let be16 = |at: usize| u16::from_be_bytes([stream[at], stream[at + 1]]) as usize + 1;
        let len = if control >= 0xC0 {
            6 + be16(chunk + 3)
        } else if control >= 0x80 {
            5 + be16(chunk + 3)
        } else {
            3 + be16(chunk + 1)
        };
        (stream[..chunk + len].to_vec(), control)
    }

    /// A compressed section: the decoded size, then `stream`.
    fn section(size: usize, stream: &[u8]) -> Vec<u8> {
        let mut out = rfc_varint(size as u64);
        out.extend_from_slice(stream);
        out
    }

    #[test]
    fn the_decoded_sections_of_a_window_share_one_budget() {
        let dir = tempfile::tempdir().unwrap();
        // A four-byte target: data takes its cap of 4 and instructions
        // theirs of 8, which uses up the budget of 12 before the addresses.
        let (data, _) = xz_flushed(b"wxyz");
        let (inst, _) = xz_flushed(&[0; 8]);
        let addr = section(1, &[0]);
        let patch = secondary_patch(
            2,
            compressed_window(0x07, 4, [&section(4, &data), &section(8, &inst), &addr]),
        );
        let err = apply_err(
            dir.path(),
            "budget.vcdiff",
            &patch,
            b"abc",
            &CancelToken::new(),
        );
        assert!(err.to_string().contains("outside 1..=0"), "{err}");
    }

    #[test]
    fn an_lzma_section_must_end_at_a_chunk_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let added = b"chunk boundary ".repeat(20);
        let (stream, control) = xz_flushed(&added);
        assert!(control >= 0x80, "the fixture needs a compressed chunk");
        // Declaring the whole chunk decodes it.
        let inst = [1, 0x82, 0x2C];
        let patch = secondary_patch(
            2,
            compressed_window(0x01, 300, [&section(300, &stream), &inst, &[]]),
        );
        assert_eq!(
            apply_ok(dir.path(), "whole.vcdiff", &patch, b"abc", &cancel),
            added
        );
        // Declaring one byte less leaves that byte in the chunk, which
        // would otherwise leak into the next window's data section.
        let inst = [1, 0x82, 0x2B];
        let patch = secondary_patch(
            2,
            compressed_window(0x01, 299, [&section(299, &stream), &inst, &[]]),
        );
        let err = apply_err(dir.path(), "short.vcdiff", &patch, b"abc", &cancel);
        assert!(err.to_string().contains("does not end"), "{err}");
    }

    #[test]
    fn rejects_an_lzma_dictionary_over_64_mib() {
        let dir = tempfile::tempdir().unwrap();
        let added = b"dictionary";
        let (mut stream, _) = xz_flushed(added);
        // Set the LZMA2 filter's dictionary property (id 0x21, one property
        // byte) to 29, a 96 MiB dictionary, and fix the header's CRC32.
        let header = 12..12 + (stream[12] as usize + 1) * 4;
        let filter = stream[header.clone()]
            .windows(2)
            .position(|pair| pair == [0x21, 0x01])
            .unwrap();
        stream[header.start + filter + 2] = 29;
        let crc_at = header.end - 4;
        let crc = crate::util::hash::CRC32.checksum(&stream[header.start..crc_at]);
        stream[crc_at..header.end].copy_from_slice(&crc.to_le_bytes());
        let inst = [1, added.len() as u8];
        let patch = secondary_patch(
            2,
            compressed_window(
                0x01,
                added.len() as u64,
                [&section(added.len(), &stream), &inst, &[]],
            ),
        );
        let err = apply_err(
            dir.path(),
            "dict.vcdiff",
            &patch,
            b"abc",
            &CancelToken::new(),
        );
        // The decoder refuses on its memory limit, before it allocates.
        let refused = err.chain().any(|cause| {
            cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::OutOfMemory)
        });
        assert!(refused, "{err:#}");
    }

    #[test]
    fn rejects_compressed_sections_in_a_window_over_64_mib() {
        let dir = tempfile::tempdir().unwrap();
        let patch = secondary_patch(1, compressed_window(0x02, (64 << 20) + 1, [&[], &[1], &[]]));
        let err = apply_err(
            dir.path(),
            "wide.vcdiff",
            &patch,
            b"abc",
            &CancelToken::new(),
        );
        assert!(err.to_string().contains("cap"), "{err}");
    }

    #[test]
    fn rejects_bytes_after_a_compressed_section() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let added = b"compressed section payload";
        // A finished xz stream decodes the declared bytes and then still
        // holds its end marker, index and footer.
        let mut writer =
            lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::default()).unwrap();
        writer.write_all(added).unwrap();
        let mut data = rfc_varint(added.len() as u64);
        data.extend(writer.finish().unwrap());
        let inst = [1, added.len() as u8];
        let patch = secondary_patch(
            2,
            compressed_window(0x01, added.len() as u64, [&data, &inst, &[]]),
        );
        let err = apply_err(
            dir.path(),
            "tail.vcdiff",
            &patch,
            b"abc",
            &CancelToken::new(),
        );
        assert!(err.to_string().contains("bytes left"), "{err}");
    }

    #[test]
    fn reads_armor_digests_from_the_application_header() {
        use super::armor_digests;
        let t = "ab".repeat(32);
        let s = "cd".repeat(32);
        let hash = |hex: &str| Some(blake3::Hash::from_hex(hex).unwrap());
        let parse = |header: String| armor_digests(header.as_bytes());
        assert_eq!(
            parse(format!("a#b.bin#{t}//src.bin#{s}/")),
            (hash(&t), hash(&s))
        );
        // Two fields carry only a target; three carry nothing.
        assert_eq!(parse(format!("out#{t}/")), (hash(&t), None));
        assert_eq!(parse(format!("out#{t}//src#{s}")), (None, None));
        // A fourth field keeps any further slashes.
        assert_eq!(parse(format!("out#{t}//src#{s}/x/y")), (hash(&t), hash(&s)));
        // Uppercase, short, or suffixed hex is a plain name.
        let upper = t.to_uppercase();
        assert_eq!(parse(format!("out#{upper}//src#{s}0/")), (None, None));
        // The header ends at its first NUL.
        assert_eq!(parse(format!("out#{t}/\0/src#{s}/")), (hash(&t), None));
    }

    #[test]
    fn applies_a_djw_patch_with_two_code_tables() {
        let dir = tempfile::tempdir().unwrap();
        // The target the fixture encodes: 1200 letters picked by a linear
        // congruential generator.
        let alphabet = b"eeeettaoinshrdlu";
        let mut x: u32 = 1;
        let target: Vec<u8> = (0..1200)
            .map(|_| {
                x = x.wrapping_mul(1103515245).wrapping_add(12345);
                alphabet[(x >> 16) as usize % alphabet.len()]
            })
            .collect();
        let output = apply_ok(
            dir.path(),
            "djw9.xd3",
            DJW_TWO_TABLES,
            b"source",
            &CancelToken::new(),
        );
        assert_eq!(output, target);
    }

    /// Reference encoder output for the target above with `-S djw9 -A`. Its
    /// data section starts with the bits `001`: two code tables, so sectors
    /// switch between tables through the selector code.
    const DJW_TWO_TABLES: &[u8] = &[
        0xd6, 0xc3, 0xc4, 0x00, 0x01, 0x01, 0x04, 0x84, 0x6c, 0x89, 0x30, 0x03, 0x83, 0x5e, 0x58,
        0x2b, 0x59, 0x27, 0xf6, 0x5e, 0x88, 0x14, 0x84, 0x8a, 0x42, 0x0c, 0x06, 0x00, 0xa0, 0xe6,
        0x70, 0xa5, 0x7f, 0x26, 0x95, 0xe4, 0x35, 0xe7, 0xb0, 0xf9, 0x6a, 0x26, 0x12, 0x27, 0x39,
        0x2a, 0x7e, 0x8a, 0xa9, 0x24, 0x28, 0xa1, 0x89, 0xa6, 0x08, 0x8a, 0xad, 0x88, 0x08, 0x42,
        0xe6, 0xbf, 0xcb, 0xf0, 0x14, 0x3a, 0x12, 0xc4, 0x9b, 0xed, 0x33, 0x02, 0x91, 0x2b, 0xfd,
        0x94, 0xe2, 0xe0, 0x6c, 0x1f, 0x7e, 0xc8, 0x24, 0xf8, 0x3d, 0x55, 0x57, 0x76, 0xb2, 0xda,
        0xf6, 0x7a, 0x03, 0xe2, 0x49, 0xa1, 0x5e, 0xfc, 0x22, 0x1b, 0x70, 0xfb, 0x13, 0x46, 0x2d,
        0xc9, 0x62, 0x6a, 0x44, 0x60, 0xe1, 0x46, 0xca, 0x9d, 0x25, 0x9c, 0x7a, 0x7a, 0x1c, 0x5c,
        0xee, 0x81, 0x57, 0x7d, 0x59, 0xca, 0x0e, 0x20, 0x35, 0xf1, 0xcd, 0x80, 0x80, 0x11, 0xca,
        0xaf, 0xea, 0xd0, 0xe3, 0x5d, 0x17, 0xc6, 0x9a, 0x2e, 0x37, 0x78, 0xe2, 0xb4, 0x21, 0x6b,
        0x16, 0x19, 0x8b, 0xba, 0xee, 0xc0, 0x83, 0xaa, 0xde, 0x69, 0xb8, 0xd2, 0xb1, 0x89, 0x11,
        0x1a, 0x5d, 0xbf, 0x23, 0x26, 0x50, 0xbd, 0x5b, 0x2e, 0x1e, 0x62, 0x63, 0x34, 0x38, 0xc8,
        0x72, 0x1e, 0xb9, 0x82, 0x47, 0xea, 0xdc, 0x37, 0x8e, 0x51, 0x00, 0x98, 0x9c, 0x5b, 0x37,
        0x3e, 0xce, 0x96, 0x25, 0xc3, 0x05, 0x3a, 0xec, 0x2c, 0x7d, 0x51, 0xfd, 0x22, 0x02, 0xe4,
        0x65, 0x00, 0xce, 0x27, 0x99, 0xdf, 0x74, 0x04, 0xfe, 0x5f, 0x92, 0xc2, 0x17, 0xdd, 0xa7,
        0x0d, 0x56, 0x4e, 0xf1, 0x68, 0xf6, 0x60, 0xbb, 0x35, 0x57, 0x53, 0xef, 0x8e, 0x59, 0x26,
        0x05, 0xeb, 0xec, 0x24, 0x0c, 0xe9, 0x7d, 0xe3, 0xae, 0x9c, 0x83, 0x26, 0x14, 0xff, 0x4b,
        0xe7, 0x3e, 0x47, 0xa1, 0xb4, 0x7e, 0xbf, 0x24, 0x58, 0xc0, 0x07, 0x15, 0xb1, 0x30, 0xf8,
        0xa8, 0x40, 0x65, 0x2f, 0xd5, 0xad, 0x44, 0xff, 0x12, 0x2f, 0xd3, 0x6d, 0xcb, 0xb7, 0xcc,
        0x16, 0x34, 0xf6, 0x4f, 0x85, 0x52, 0xe5, 0xdd, 0xaa, 0x4c, 0xd2, 0xf7, 0x5b, 0x7e, 0xf5,
        0x5c, 0xc4, 0xcb, 0x8e, 0xc7, 0x4f, 0xbf, 0x3f, 0x2d, 0xaa, 0xb5, 0xe1, 0x51, 0xb1, 0xc4,
        0xa8, 0x67, 0x2c, 0x35, 0x1d, 0xd2, 0xa2, 0x24, 0x42, 0xe1, 0xa1, 0x84, 0x7e, 0x68, 0x08,
        0xe1, 0x17, 0xb6, 0x9e, 0xd8, 0x23, 0xc0, 0x62, 0x46, 0xd5, 0xd6, 0x4b, 0x3b, 0x9c, 0x2c,
        0xa7, 0x67, 0xb3, 0x2d, 0x68, 0x96, 0xa7, 0x8b, 0xf6, 0x59, 0x82, 0xfd, 0x41, 0x54, 0xc2,
        0x55, 0x68, 0x27, 0xc8, 0xaa, 0x40, 0x50, 0xae, 0x13, 0xdc, 0x00, 0xbc, 0xce, 0xe5, 0x60,
        0xda, 0xfc, 0x57, 0x79, 0x3d, 0x11, 0x77, 0x40, 0xa5, 0xa2, 0xcf, 0x99, 0x68, 0xc9, 0x32,
        0xc2, 0x27, 0x7e, 0x0c, 0xef, 0x15, 0x00, 0xc6, 0x3a, 0xf8, 0x14, 0x56, 0x38, 0x65, 0x5c,
        0x07, 0xde, 0x59, 0xa4, 0x5d, 0xc4, 0x71, 0x98, 0x43, 0xbd, 0xf6, 0x7c, 0x44, 0x4b, 0x24,
        0x5e, 0xc1, 0x08, 0xd7, 0x6d, 0x7f, 0x87, 0xe1, 0x38, 0xc9, 0x0e, 0x99, 0xa0, 0x4b, 0x2e,
        0x7e, 0xcf, 0xf8, 0x6e, 0x72, 0x23, 0x78, 0x28, 0xc2, 0x6f, 0x89, 0xc1, 0xa6, 0x6f, 0x73,
        0x9a, 0xfc, 0x33, 0x50, 0xcb, 0x70, 0x62, 0x3b, 0xcb, 0x58, 0x17, 0x99, 0x8b, 0x17, 0x6d,
        0x59, 0x6f, 0x8f, 0x0a, 0xb0, 0xbe, 0x71, 0x60, 0x47, 0xda, 0x12, 0x93, 0x88, 0x47, 0xa7,
        0xf8, 0x84, 0x6f, 0x8f, 0xa2, 0x0a, 0x9b, 0x4e, 0xef, 0x80, 0x3d, 0x41, 0x17, 0x6f, 0xd5,
        0x2a, 0xa9, 0x01, 0x60, 0x50, 0x62, 0x62, 0x16, 0x05, 0x00, 0x33, 0x7e, 0xe1, 0xbd, 0xa6,
        0x6f, 0x71, 0xf9, 0xa4, 0x8e, 0xf6, 0x46, 0xa9, 0x77, 0x9d, 0x27, 0x9a, 0x4c, 0xa0, 0x92,
        0xca, 0x84, 0x64, 0x6d, 0xa0, 0x02, 0x01, 0x4d, 0x80, 0x9a, 0x00, 0x5c, 0xe2, 0x2d, 0x72,
        0x61, 0x51, 0x70, 0x10, 0x1f, 0xb1, 0x14, 0xb2, 0x9e, 0x62, 0x76, 0x34, 0xc9, 0xac, 0x1e,
        0xdc, 0x9b, 0xc9, 0x6c, 0xea, 0xcc, 0x7e, 0x0e, 0x8d, 0xfd, 0xc7, 0x5a, 0x2b, 0x6a, 0x1c,
        0x8e, 0x75, 0x34, 0x59, 0xff, 0xfb, 0x61, 0xbe, 0x2e, 0x51, 0x6c, 0xe6, 0x10, 0xa9, 0xf2,
        0x02, 0x62, 0x54, 0x09, 0x7c, 0x27, 0x23, 0x50, 0x5c, 0x77, 0x63, 0x4c, 0x12, 0x2b, 0x0c,
        0x63, 0x81, 0x10, 0x1d, 0x7f, 0x32, 0x25, 0x81, 0x41, 0x6b, 0x60, 0x3e, 0x48, 0x42, 0x23,
        0x21, 0x55, 0x81, 0x06, 0x74, 0x38, 0x5b, 0x82, 0x2e, 0x2c, 0x3f, 0x4b, 0x82, 0x0b,
    ];

    #[test]
    fn rejects_a_custom_code_table() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let mut patch = MAGIC.to_vec();
        patch.push(0x02);
        patch.extend(window(0x00, None, 1, &[], &[2], &[], None));
        let err = apply_err(dir.path(), "table.vcdiff", &patch, b"abc", &cancel);
        assert!(err.to_string().contains("code table"), "{err}");
    }

    #[test]
    fn rejects_a_huge_target_window_without_materialising_it() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let mut patch = MAGIC.to_vec();
        patch.push(0);
        patch.extend(window(0x00, None, (1 << 30) + 1, &[], &[], &[], None));
        let err = apply_err(dir.path(), "huge.vcdiff", &patch, b"abc", &cancel);
        assert!(err.to_string().contains("cap"), "{err}");
    }

    #[test]
    fn the_total_output_cannot_outgrow_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        // A small first window writes 10 bytes; the second window's target
        // of exactly 1 GiB passes the per-window cap but breaks the total
        // cap over the 3-byte source.
        let mut patch = MAGIC.to_vec();
        patch.push(0);
        patch.extend(window(0x00, None, 10, b"0", &[0, 10], &[], None));
        patch.extend(window(0x00, None, 1 << 30, &[], &[], &[], None));
        let err = apply_err(dir.path(), "total.vcdiff", &patch, b"abc", &cancel);
        assert!(err.to_string().contains("cap"), "{err}");
    }

    #[test]
    fn an_add_beyond_the_data_section_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        // Opcode 1: ADD with a separately coded size of 5, but no data.
        let patch_bytes = window(0x00, None, 5, &[], &[1, 5], &[], None);
        let mut patch = MAGIC.to_vec();
        patch.push(0);
        patch.extend(patch_bytes);
        let err = apply_err(dir.path(), "short.vcdiff", &patch, b"abc", &cancel);
        assert!(err.to_string().contains("unexpected end"), "{err}");
    }
}
