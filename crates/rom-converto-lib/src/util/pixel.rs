//! Pixel-format decoders and encoders shared by the per-console modules.
//!
//! Console icons live in unusual tiled / swizzled layouts. Decoders here turn
//! those raw bytes into linear RGBA8888 buffers; [`encode_png`] turns an RGBA8
//! buffer into a PNG byte vector suitable for embedding in [`crate::info`].
//! The Morton encoders write 3DS textures.

use anyhow::{Context, Result, anyhow};
use image::RgbaImage;
use std::io::Cursor;

/// Decode RGB565 pixels stored in 8x8 Morton-tiled order.
///
/// This is the layout the 3DS GPU uses (and therefore what SMDH icons sit in).
/// Within each 8x8 tile pixel bytes follow a Z-order curve; tiles themselves
/// are row-major.
///
/// `width` and `height` must both be multiples of 8.
pub fn decode_rgb565_morton_tiled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    if !width.is_multiple_of(8) || !height.is_multiple_of(8) {
        return Err(anyhow!(
            "rgb565 morton dimensions must be multiples of 8 (got {}x{})",
            width,
            height
        ));
    }
    let expected = (width as usize) * (height as usize) * 2;
    if data.len() < expected {
        return Err(anyhow!(
            "rgb565 morton input too short: {} bytes for {}x{}",
            data.len(),
            width,
            height
        ));
    }

    let tiles_x = width / 8;
    let mut out = vec![0u8; (width * height * 4) as usize];

    for y in 0..height {
        for x in 0..width {
            let tile_x = x / 8;
            let tile_y = y / 8;
            let lx = x & 7;
            let ly = y & 7;

            let tile_idx = tile_y * tiles_x + tile_x;
            let in_tile = morton_index_8x8(lx, ly);
            let byte_off = ((tile_idx * 64) + in_tile) * 2;

            let lo = data[byte_off as usize] as u16;
            let hi = data[byte_off as usize + 1] as u16;
            let pixel = lo | (hi << 8);

            let (r, g, b) = rgb565_to_rgb8(pixel);
            let out_off = ((y * width + x) * 4) as usize;
            out[out_off] = r;
            out[out_off + 1] = g;
            out[out_off + 2] = b;
            out[out_off + 3] = 0xFF;
        }
    }

    Ok(out)
}

/// Encode `image` as little-endian RGB565 in the layout
/// [`decode_rgb565_morton_tiled`] reads. Alpha is dropped.
///
/// The width and height must both be multiples of 8.
pub(crate) fn encode_rgb565_morton_tiled(image: &RgbaImage) -> Vec<u8> {
    encode_morton_tiled(image, |[r, g, b, _]| {
        (u16::from(r >> 3) << 11) | (u16::from(g >> 2) << 5) | u16::from(b >> 3)
    })
}

/// Encode `image` as little-endian RGBA4444 in 8x8 Morton-tiled order, red in
/// the top bits and alpha in the lowest.
///
/// The width and height must both be multiples of 8.
pub(crate) fn encode_rgba4444_morton_tiled(image: &RgbaImage) -> Vec<u8> {
    encode_morton_tiled(image, |[r, g, b, a]| {
        (u16::from(r >> 4) << 12)
            | (u16::from(g >> 4) << 8)
            | (u16::from(b >> 4) << 4)
            | u16::from(a >> 4)
    })
}

fn encode_morton_tiled(image: &RgbaImage, pack: impl Fn([u8; 4]) -> u16) -> Vec<u8> {
    let (width, height) = image.dimensions();
    let tiles_x = width / 8;
    let mut out = vec![0u8; (width * height * 2) as usize];
    for (x, y, pixel) in image.enumerate_pixels() {
        let tile_idx = (y / 8) * tiles_x + x / 8;
        let byte_off = ((tile_idx * 64 + morton_index_8x8(x & 7, y & 7)) * 2) as usize;
        out[byte_off..byte_off + 2].copy_from_slice(&pack(pixel.0).to_le_bytes());
    }
    out
}

/// Decode RGB5A3 pixels stored in 4x4-tiled order.
///
/// Layout used by GameCube `opening.bnr` (96x32) and Wii `banner.bin` /
/// `icon.bin` (192x64 / 48x48). Pixels are 16-bit big-endian; if the top
/// bit is set the remaining 15 bits are 5R/5G/5B opaque, otherwise they
/// are 3A/4R/4G/4B translucent.
///
/// `width` and `height` must both be multiples of 4.
pub fn decode_rgb5a3_tiled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    if !width.is_multiple_of(4) || !height.is_multiple_of(4) {
        return Err(anyhow!(
            "rgb5a3 dimensions must be multiples of 4 (got {}x{})",
            width,
            height
        ));
    }
    let expected = (width as usize) * (height as usize) * 2;
    if data.len() < expected {
        return Err(anyhow!(
            "rgb5a3 input too short: {} bytes for {}x{}",
            data.len(),
            width,
            height
        ));
    }

    let tiles_x = width / 4;
    let mut out = vec![0u8; (width * height * 4) as usize];

    for y in 0..height {
        for x in 0..width {
            let tile_x = x / 4;
            let tile_y = y / 4;
            let lx = x & 3;
            let ly = y & 3;

            let tile_idx = tile_y * tiles_x + tile_x;
            let in_tile = ly * 4 + lx;
            let byte_off = ((tile_idx * 16) + in_tile) * 2;

            let hi = data[byte_off as usize] as u16;
            let lo = data[byte_off as usize + 1] as u16;
            let pixel = (hi << 8) | lo;

            let (r, g, b, a) = rgb5a3_to_rgba8(pixel);
            let out_off = ((y * width + x) * 4) as usize;
            out[out_off] = r;
            out[out_off + 1] = g;
            out[out_off + 2] = b;
            out[out_off + 3] = a;
        }
    }

    Ok(out)
}

/// Decode GameCube/Wii TPL format 6 (RGBA32) tiled pixel data into RGBA8.
///
/// Each 4x4 tile is 64 bytes split into two planes: bytes 0..32 hold
/// (A, R) pairs for the 16 pixels in raster order, bytes 32..64 hold
/// the matching (G, B) pairs.
pub fn decode_rgba32_tiled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    if !width.is_multiple_of(4) || !height.is_multiple_of(4) {
        return Err(anyhow!(
            "decode_rgba32_tiled: dimensions must be multiples of 4 (got {}x{})",
            width,
            height
        ));
    }
    let expected = (width as usize) * (height as usize) * 4;
    if data.len() < expected {
        return Err(anyhow!(
            "decode_rgba32_tiled: buffer is {} bytes, expected at least {} ({}x{} RGBA32)",
            data.len(),
            expected,
            width,
            height
        ));
    }

    let tiles_x = (width / 4) as usize;
    let tiles_y = (height / 4) as usize;
    let mut out = vec![0u8; expected];

    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            let tile_off = (ty * tiles_x + tx) * 64;
            for py in 0..4usize {
                for px in 0..4usize {
                    let in_tile = py * 4 + px;
                    let ar_off = tile_off + in_tile * 2;
                    let gb_off = tile_off + 32 + in_tile * 2;
                    let a = data[ar_off];
                    let r = data[ar_off + 1];
                    let g = data[gb_off];
                    let b = data[gb_off + 1];
                    let x = tx * 4 + px;
                    let y = ty * 4 + py;
                    let out_off = ((y * width as usize) + x) * 4;
                    out[out_off] = r;
                    out[out_off + 1] = g;
                    out[out_off + 2] = b;
                    out[out_off + 3] = a;
                }
            }
        }
    }
    Ok(out)
}

/// Decode GameCube/Wii TPL format 0 (I4) tiled pixel data into RGBA8.
///
/// Pixels are 4-bit intensity stored in 8x8 tiles, tiles row-major. Each
/// tile row is 4 bytes holding 8 pixels; the high nibble is the left
/// texel. Each nibble is replicated into all three color channels with
/// full opacity.
///
/// The stored image is padded up to a multiple of 8 in each axis; padding
/// texels are decoded but never written past `width`/`height`.
pub fn decode_i4_tiled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let padded_w = width.next_multiple_of(8) as usize;
    let padded_h = height.next_multiple_of(8) as usize;
    let expected = padded_w * padded_h / 2;
    if data.len() < expected {
        return Err(anyhow!(
            "i4 input too short: {} bytes for {}x{} (padded {}x{})",
            data.len(),
            width,
            height,
            padded_w,
            padded_h
        ));
    }

    let w = width as usize;
    let h = height as usize;
    let tiles_x = padded_w / 8;
    let tiles_y = padded_h / 8;
    let mut out = vec![0u8; w * h * 4];

    for ty in 0..tiles_y {
        for tx in 0..tiles_x {
            let tile_off = (ty * tiles_x + tx) * 32;
            for py in 0..8usize {
                for px in 0..8usize {
                    let byte = data[tile_off + py * 4 + px / 2];
                    let n = if px % 2 == 0 { byte >> 4 } else { byte & 0x0F };
                    let v = (n << 4) | n;
                    let x = tx * 8 + px;
                    let y = ty * 8 + py;
                    if x < w && y < h {
                        let out_off = ((y * w) + x) * 4;
                        out[out_off] = v;
                        out[out_off + 1] = v;
                        out[out_off + 2] = v;
                        out[out_off + 3] = v;
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Decode GameCube/Wii TPL format 1 (I8) tiled pixel data into RGBA8.
///
/// 8x4 tiles of one intensity byte per texel; GX replicates the intensity
/// into all four channels including alpha.
pub fn decode_i8_tiled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    decode_gx_tiled("i8", data, width, height, (8, 4, 32), |tile, i| {
        let v = tile[i];
        [v, v, v, v]
    })
}

/// Decode GameCube/Wii TPL format 2 (IA4) tiled pixel data into RGBA8.
///
/// 8x4 tiles of one byte per texel: the high nibble is alpha, the low nibble
/// intensity, each scaled by 17 to fill a byte.
pub fn decode_ia4_tiled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    decode_gx_tiled("ia4", data, width, height, (8, 4, 32), |tile, i| {
        let b = tile[i];
        let a = (b >> 4) * 17;
        let v = (b & 0x0F) * 17;
        [v, v, v, a]
    })
}

/// Decode GameCube/Wii TPL format 3 (IA8) tiled pixel data into RGBA8.
///
/// 4x4 tiles of one big-endian halfword per texel: high byte alpha, low byte
/// intensity.
pub fn decode_ia8_tiled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    decode_gx_tiled("ia8", data, width, height, (4, 4, 32), |tile, i| {
        let a = tile[i * 2];
        let v = tile[i * 2 + 1];
        [v, v, v, a]
    })
}

/// Decode GameCube/Wii TPL format 4 (RGB565) tiled pixel data into RGBA8.
///
/// 4x4 tiles of big-endian RGB565 halfwords in raster order. This is the GX
/// block layout, not the 3DS Z-order one that
/// [`decode_rgb565_morton_tiled`] handles.
pub fn decode_rgb565_gx_tiled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    decode_gx_tiled("rgb565", data, width, height, (4, 4, 32), |tile, i| {
        let (r, g, b) = rgb565_to_rgb8(u16::from_be_bytes([tile[i * 2], tile[i * 2 + 1]]));
        [r, g, b, 0xFF]
    })
}

/// Decode GameCube/Wii TPL format 8 (CI4) tiled pixel data into RGBA8.
///
/// 8x8 tiles of 4-bit palette indices, high nibble first. Indices past the
/// end of `palette` decode as transparent black.
pub fn decode_ci4_tiled(
    data: &[u8],
    width: u32,
    height: u32,
    palette: &[[u8; 4]],
) -> Result<Vec<u8>> {
    decode_gx_tiled("ci4", data, width, height, (8, 8, 32), |tile, i| {
        let byte = tile[i / 2];
        let idx = if i.is_multiple_of(2) {
            byte >> 4
        } else {
            byte & 0x0F
        };
        palette.get(idx as usize).copied().unwrap_or([0, 0, 0, 0])
    })
}

/// Decode GameCube/Wii TPL format 9 (CI8) tiled pixel data into RGBA8.
///
/// 8x4 tiles of one palette index byte per texel. Indices past the end of
/// `palette` decode as transparent black.
pub fn decode_ci8_tiled(
    data: &[u8],
    width: u32,
    height: u32,
    palette: &[[u8; 4]],
) -> Result<Vec<u8>> {
    decode_gx_tiled("ci8", data, width, height, (8, 4, 32), |tile, i| {
        palette
            .get(tile[i] as usize)
            .copied()
            .unwrap_or([0, 0, 0, 0])
    })
}

/// Walk a GX-tiled surface, calling `texel` with the tile's bytes and the
/// texel's raster index inside that tile.
///
/// `tile` is (width, height, bytes) of one block; `width` and `height` must
/// be whole multiples of the block dimensions.
fn decode_gx_tiled(
    label: &str,
    data: &[u8],
    width: u32,
    height: u32,
    tile: (usize, usize, usize),
    texel: impl Fn(&[u8], usize) -> [u8; 4],
) -> Result<Vec<u8>> {
    let (tile_w, tile_h, tile_bytes) = tile;
    let w = width as usize;
    let h = height as usize;
    if !w.is_multiple_of(tile_w) || !h.is_multiple_of(tile_h) {
        return Err(anyhow!(
            "{} dimensions must be multiples of {}x{} (got {}x{})",
            label,
            tile_w,
            tile_h,
            width,
            height
        ));
    }
    let tiles_x = w / tile_w;
    let expected = tiles_x * (h / tile_h) * tile_bytes;
    if data.len() < expected {
        return Err(anyhow!(
            "{} input too short: {} bytes for {}x{}, need {}",
            label,
            data.len(),
            width,
            height,
            expected
        ));
    }

    let mut out = vec![0u8; w * h * 4];
    for ty in 0..h / tile_h {
        for tx in 0..tiles_x {
            let tile_off = (ty * tiles_x + tx) * tile_bytes;
            let bytes = &data[tile_off..tile_off + tile_bytes];
            for py in 0..tile_h {
                for px in 0..tile_w {
                    let out_off = ((ty * tile_h + py) * w + tx * tile_w + px) * 4;
                    out[out_off..out_off + 4].copy_from_slice(&texel(bytes, py * tile_w + px));
                }
            }
        }
    }
    Ok(out)
}

/// Decode GameCube/Wii TPL format 14 (CMPR) into RGBA8.
///
/// CMPR is DXT1/S3TC with GameCube quirks: the two RGB565 endpoints are
/// big-endian, the 2-bit selector for each texel is packed most significant
/// first, and blocks are stored as 8x8 macro-tiles that each hold four 4x4
/// DXT sub-blocks in top-left, top-right, bottom-left, bottom-right order.
/// The stored image is padded up to a multiple of 8 in each axis; padding
/// texels are decoded but never written past `width`/`height`.
pub fn decode_cmpr_tiled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let padded_w = width.next_multiple_of(8) as usize;
    let padded_h = height.next_multiple_of(8) as usize;
    let expected = padded_w * padded_h / 2;
    if data.len() < expected {
        return Err(anyhow!(
            "cmpr input too short: {} bytes for {}x{} (padded {}x{})",
            data.len(),
            width,
            height,
            padded_w,
            padded_h
        ));
    }

    let w = width as usize;
    let h = height as usize;
    let mut out = vec![0u8; w * h * 4];
    let mut src = 0usize;

    for ty in (0..padded_h).step_by(8) {
        for tx in (0..padded_w).step_by(8) {
            for sy in (0..8).step_by(4) {
                for sx in (0..8).step_by(4) {
                    let block = &data[src..src + 8];
                    src += 8;
                    let palette = cmpr_block_palette(block);
                    for py in 0..4usize {
                        let mut bits = block[4 + py];
                        for px in 0..4usize {
                            let idx = (bits >> 6) & 0x3;
                            bits <<= 2;
                            let x = tx + sx + px;
                            let y = ty + sy + py;
                            if x < w && y < h {
                                let out_off = (y * w + x) * 4;
                                out[out_off..out_off + 4].copy_from_slice(&palette[idx as usize]);
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Decode DXT1 (BC1) pixel data into RGBA8.
///
/// 4x4 blocks are 8 bytes each and stored row-major over the surface. The
/// two RGB565 endpoints are little-endian and the 2-bit selector for each
/// texel is packed least significant first, which is where this differs from
/// the GameCube's [`decode_cmpr_tiled`].
///
/// `width` and `height` must both be multiples of 4.
pub fn decode_dxt1(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    if !width.is_multiple_of(4) || !height.is_multiple_of(4) {
        return Err(anyhow!(
            "dxt1 dimensions must be multiples of 4 (got {}x{})",
            width,
            height
        ));
    }
    let expected = (width as usize / 4) * (height as usize / 4) * 8;
    if data.len() < expected {
        return Err(anyhow!(
            "dxt1 input too short: {} bytes for {}x{}",
            data.len(),
            width,
            height
        ));
    }

    let w = width as usize;
    let mut out = vec![0u8; w * height as usize * 4];
    let mut src = 0usize;

    for by in (0..height as usize).step_by(4) {
        for bx in (0..w).step_by(4) {
            let block = &data[src..src + 8];
            src += 8;
            let palette = dxt_palette(
                u16::from_le_bytes([block[0], block[1]]),
                u16::from_le_bytes([block[2], block[3]]),
            );
            for py in 0..4usize {
                let mut bits = block[4 + py];
                for px in 0..4usize {
                    let idx = bits & 0x3;
                    bits >>= 2;
                    let out_off = ((by + py) * w + bx + px) * 4;
                    out[out_off..out_off + 4].copy_from_slice(&palette[idx as usize]);
                }
            }
        }
    }
    Ok(out)
}

/// Decode swizzled A8R8G8B8 pixel data into RGBA8.
///
/// The Xbox GPU stores a texture in Morton (Z-order) layout across the whole
/// surface rather than in fixed tiles: a texel's offset interleaves the bits
/// of its x and y coordinates, and once one axis runs out of bits the
/// remaining bits of the other follow directly.
///
/// `width` and `height` must both be powers of two.
pub fn decode_a8r8g8b8_swizzled(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    if !width.is_power_of_two() || !height.is_power_of_two() {
        return Err(anyhow!(
            "swizzled dimensions must be powers of two (got {}x{})",
            width,
            height
        ));
    }
    let expected = (width as usize) * (height as usize) * 4;
    if data.len() < expected {
        return Err(anyhow!(
            "swizzled a8r8g8b8 input too short: {} bytes for {}x{}",
            data.len(),
            width,
            height
        ));
    }

    let mut out = vec![0u8; expected];
    for y in 0..height {
        for x in 0..width {
            let src = swizzled_offset(x, y, width, height) as usize * 4;
            let dst = ((y * width + x) as usize) * 4;
            // Stored as a little-endian ARGB dword: B, G, R, A.
            out[dst] = data[src + 2];
            out[dst + 1] = data[src + 1];
            out[dst + 2] = data[src];
            out[dst + 3] = data[src + 3];
        }
    }
    Ok(out)
}

#[inline]
fn swizzled_offset(x: u32, y: u32, width: u32, height: u32) -> u32 {
    let mut offset = 0;
    let mut bit = 0;
    let mut i = 0;
    while (1 << i) < width || (1 << i) < height {
        if (1 << i) < width {
            offset |= ((x >> i) & 1) << bit;
            bit += 1;
        }
        if (1 << i) < height {
            offset |= ((y >> i) & 1) << bit;
            bit += 1;
        }
        i += 1;
    }
    offset
}

fn cmpr_block_palette(block: &[u8]) -> [[u8; 4]; 4] {
    dxt_palette(
        u16::from_be_bytes([block[0], block[1]]),
        u16::from_be_bytes([block[2], block[3]]),
    )
}

fn dxt_palette(c0: u16, c1: u16) -> [[u8; 4]; 4] {
    let (r0, g0, b0) = rgb565_to_rgb8(c0);
    let (r1, g1, b1) = rgb565_to_rgb8(c1);

    let mut palette = [[r0, g0, b0, 0xFF], [r1, g1, b1, 0xFF], [0; 4], [0; 4]];
    // DXT1 rule: c0 > c1 selects the 4-color opaque mode with two blended
    // in-between colors; c0 <= c1 selects the 3-color mode, where the fourth
    // palette entry is transparent black instead of a second blend.
    if c0 > c1 {
        palette[2] = [
            mix_third(r0, r1),
            mix_third(g0, g1),
            mix_third(b0, b1),
            0xFF,
        ];
        palette[3] = [
            mix_third(r1, r0),
            mix_third(g1, g0),
            mix_third(b1, b0),
            0xFF,
        ];
    } else {
        palette[2] = [mix_half(r0, r1), mix_half(g0, g1), mix_half(b0, b1), 0xFF];
        palette[3] = [0, 0, 0, 0];
    }
    palette
}

#[inline]
fn mix_third(a: u8, b: u8) -> u8 {
    ((2 * a as u16 + b as u16) / 3) as u8
}

#[inline]
fn mix_half(a: u8, b: u8) -> u8 {
    ((a as u16 + b as u16) / 2) as u8
}

/// Encodes `rgba` (tightly packed RGBA8, `width` x `height`) as a PNG byte
/// stream.
///
/// # Errors
/// Returns an error if `rgba`'s length does not match `width * height * 4`,
/// or if the PNG encoder fails.
pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let expected = (width as usize) * (height as usize) * 4;
    if rgba.len() != expected {
        return Err(anyhow!(
            "encode_png: buffer is {} bytes, expected {} ({}x{} RGBA8)",
            rgba.len(),
            expected,
            width,
            height
        ));
    }

    let mut out = Vec::with_capacity(rgba.len() / 4);
    {
        let cursor = Cursor::new(&mut out);
        let mut encoder = png::Encoder::new(cursor, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().context("png: write header")?;
        writer.write_image_data(rgba).context("png: write data")?;
    }
    Ok(out)
}

#[inline]
fn morton_index_8x8(x: u32, y: u32) -> u32 {
    // 3-bit interleave for an 8x8 tile, 3DS convention. Bit layout
    // (lsb to msb): x0 y0 x1 y1 x2 y2.
    (x & 1) | ((y & 1) << 1) | ((x & 2) << 1) | ((y & 2) << 2) | ((x & 4) << 2) | ((y & 4) << 3)
}

/// Expands one big-endian RGB5A3 halfword to RGBA8.
#[inline]
pub fn rgb5a3_to_rgba8(pixel: u16) -> (u8, u8, u8, u8) {
    if pixel & 0x8000 != 0 {
        // Opaque branch: 0 _ rrrrr ggggg bbbbb
        let r5 = ((pixel >> 10) & 0x1F) as u8;
        let g5 = ((pixel >> 5) & 0x1F) as u8;
        let b5 = (pixel & 0x1F) as u8;
        let r = (r5 << 3) | (r5 >> 2);
        let g = (g5 << 3) | (g5 >> 2);
        let b = (b5 << 3) | (b5 >> 2);
        (r, g, b, 0xFF)
    } else {
        // Translucent branch: 0 aaa rrrr gggg bbbb
        let a3 = ((pixel >> 12) & 0x7) as u8;
        let r4 = ((pixel >> 8) & 0xF) as u8;
        let g4 = ((pixel >> 4) & 0xF) as u8;
        let b4 = (pixel & 0xF) as u8;
        let a = (a3 << 5) | (a3 << 2) | (a3 >> 1);
        let r = (r4 << 4) | r4;
        let g = (g4 << 4) | g4;
        let b = (b4 << 4) | b4;
        (r, g, b, a)
    }
}

/// Expands one RGB565 halfword to RGB8.
#[inline]
pub fn rgb565_to_rgb8(pixel: u16) -> (u8, u8, u8) {
    let r5 = ((pixel >> 11) & 0x1F) as u8;
    let g6 = ((pixel >> 5) & 0x3F) as u8;
    let b5 = (pixel & 0x1F) as u8;
    let r = (r5 << 3) | (r5 >> 2);
    let g = (g6 << 2) | (g6 >> 4);
    let b = (b5 << 3) | (b5 >> 2);
    (r, g, b)
}

/// Expands one BGR555 halfword (NDS palette order) to RGB8.
#[inline]
pub fn bgr555_to_rgb8(pixel: u16) -> (u8, u8, u8) {
    let r5 = (pixel & 0x1F) as u8;
    let g5 = ((pixel >> 5) & 0x1F) as u8;
    let b5 = ((pixel >> 10) & 0x1F) as u8;
    let expand = |v: u8| (v << 3) | (v >> 2);
    (expand(r5), expand(g5), expand(b5))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn morton_index_walks_z_order() {
        // First 2x2 sub-block yields 0,1,2,3.
        assert_eq!(morton_index_8x8(0, 0), 0);
        assert_eq!(morton_index_8x8(1, 0), 1);
        assert_eq!(morton_index_8x8(0, 1), 2);
        assert_eq!(morton_index_8x8(1, 1), 3);
        // Next 2x2 sub-block (right of first) starts at 4.
        assert_eq!(morton_index_8x8(2, 0), 4);
        assert_eq!(morton_index_8x8(3, 0), 5);
        assert_eq!(morton_index_8x8(2, 1), 6);
        assert_eq!(morton_index_8x8(3, 1), 7);
        // Far corner of the 8x8 tile is 63.
        assert_eq!(morton_index_8x8(7, 7), 63);
    }

    #[test]
    fn rgb565_round_trips_known_pixels() {
        // RGB565 white = 0xFFFF
        assert_eq!(rgb565_to_rgb8(0xFFFF), (0xFF, 0xFF, 0xFF));
        // RGB565 black = 0x0000
        assert_eq!(rgb565_to_rgb8(0x0000), (0x00, 0x00, 0x00));
        // RGB565 pure red = 0xF800 -> (0xFF, 0x00, 0x00)
        assert_eq!(rgb565_to_rgb8(0xF800), (0xFF, 0x00, 0x00));
        // RGB565 pure green = 0x07E0 -> (0x00, 0xFF, 0x00)
        assert_eq!(rgb565_to_rgb8(0x07E0), (0x00, 0xFF, 0x00));
        // RGB565 pure blue = 0x001F -> (0x00, 0x00, 0xFF)
        assert_eq!(rgb565_to_rgb8(0x001F), (0x00, 0x00, 0xFF));
    }

    #[test]
    fn decode_cmpr_solid_and_gradient_block() {
        // One 8x8 macro-tile, four identical 4x4 DXT sub-blocks. Endpoints
        // c0=red (0xF800) > c1=blue (0x001F), so index 2 is the 2/3-red mix
        // and index 3 is the 2/3-blue mix. Selector bytes 0b00_01_10_11 map
        // the four texels of every row to indices 0,1,2,3 (MSB first).
        let mut block = Vec::new();
        block.extend_from_slice(&0xF800u16.to_be_bytes());
        block.extend_from_slice(&0x001Fu16.to_be_bytes());
        block.extend_from_slice(&[0b00_01_10_11u8; 4]);
        let data: Vec<u8> = block.iter().cloned().cycle().take(8 * 8 / 2).collect();

        let rgba = decode_cmpr_tiled(&data, 8, 8).unwrap();
        assert_eq!(rgba.len(), 8 * 8 * 4);

        let px = |x: usize, y: usize| {
            let o = (y * 8 + x) * 4;
            [rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]]
        };
        assert_eq!(px(0, 0), [0xFF, 0x00, 0x00, 0xFF], "index 0 = red endpoint");
        assert_eq!(
            px(1, 0),
            [0x00, 0x00, 0xFF, 0xFF],
            "index 1 = blue endpoint"
        );
        assert_eq!(
            px(2, 0),
            [mix_third(0xFF, 0x00), 0x00, mix_third(0x00, 0xFF), 0xFF],
            "index 2 = 2/3 red mix"
        );
        assert_eq!(
            px(3, 0),
            [mix_third(0x00, 0xFF), 0x00, mix_third(0xFF, 0x00), 0xFF],
            "index 3 = 2/3 blue mix"
        );
    }

    #[test]
    fn decode_cmpr_transparent_index_when_c0_le_c1() {
        // c0 (blue, 0x001F) <= c1 (red, 0xF800): index 3 must be transparent.
        let mut block = Vec::new();
        block.extend_from_slice(&0x001Fu16.to_be_bytes());
        block.extend_from_slice(&0xF800u16.to_be_bytes());
        block.extend_from_slice(&[0b11_11_11_11u8; 4]);
        let data: Vec<u8> = block.iter().cloned().cycle().take(8 * 8 / 2).collect();

        let rgba = decode_cmpr_tiled(&data, 8, 8).unwrap();
        assert!(
            rgba.as_chunks::<4>().0.iter().all(|c| *c == [0, 0, 0, 0]),
            "all-index-3 block with c0<=c1 must be fully transparent"
        );
    }

    #[test]
    fn decode_cmpr_pads_odd_dimensions() {
        // 12x4 is padded to 16x8; decoding must succeed and only emit the
        // requested 12x4 region.
        let mut block = Vec::new();
        block.extend_from_slice(&0xF800u16.to_be_bytes());
        block.extend_from_slice(&0x001Fu16.to_be_bytes());
        block.extend_from_slice(&[0u8; 4]);
        let data: Vec<u8> = block.iter().cloned().cycle().take(16 * 8 / 2).collect();

        let rgba = decode_cmpr_tiled(&data, 12, 4).unwrap();
        assert_eq!(rgba.len(), 12 * 4 * 4);
        assert_eq!(&rgba[0..4], &[0xFF, 0x00, 0x00, 0xFF]);
    }

    #[test]
    fn decode_rgb565_single_tile_solid_color() {
        // One 8x8 tile filled with pure red (0xF800 -> RGB 0xFF0000).
        let mut data = Vec::with_capacity(8 * 8 * 2);
        for _ in 0..64 {
            data.push(0x00);
            data.push(0xF8);
        }
        let rgba = decode_rgb565_morton_tiled(&data, 8, 8).unwrap();
        assert_eq!(rgba.len(), 8 * 8 * 4);
        for chunk in rgba.as_chunks::<4>().0 {
            assert_eq!(chunk, &[0xFF, 0x00, 0x00, 0xFF]);
        }
    }

    #[test]
    fn decode_rgb565_morton_first_pixel_lookup() {
        // Position the bytes so that linear (x=0, y=0) reads back red and
        // (x=1, y=0) reads back green. In Morton-tiled order these are at
        // byte offsets 0 and 2 respectively, since morton_index(0,0)=0 and
        // morton_index(1,0)=1.
        let mut data = vec![0u8; 8 * 8 * 2];
        data[0] = 0x00;
        data[1] = 0xF8; // red at morton idx 0
        data[2] = 0xE0;
        data[3] = 0x07; // green at morton idx 1
        let rgba = decode_rgb565_morton_tiled(&data, 8, 8).unwrap();
        assert_eq!(&rgba[0..4], &[0xFF, 0x00, 0x00, 0xFF]);
        assert_eq!(&rgba[4..8], &[0x00, 0xFF, 0x00, 0xFF]);
    }

    #[test]
    fn decode_rgb565_rejects_non_multiple_of_8() {
        assert!(decode_rgb565_morton_tiled(&[0u8; 100], 7, 8).is_err());
        assert!(decode_rgb565_morton_tiled(&[0u8; 100], 8, 7).is_err());
    }

    #[test]
    fn decode_rgb565_rejects_short_input() {
        assert!(decode_rgb565_morton_tiled(&[0u8; 10], 8, 8).is_err());
    }

    #[test]
    fn encode_rgb565_round_trips_via_decode() {
        let image = RgbaImage::from_fn(24, 16, |x, y| {
            let (r, g, b) = rgb565_to_rgb8(((y * 24 + x) * 170) as u16);
            image::Rgba([r, g, b, 0xFF])
        });
        let encoded = encode_rgb565_morton_tiled(&image);
        let decoded = decode_rgb565_morton_tiled(&encoded, 24, 16).unwrap();
        assert_eq!(&decoded, image.as_raw());
    }

    #[test]
    fn encode_png_round_trips_via_decode() {
        // 2x2 RGBA -> PNG -> decode -> same RGBA
        let rgba = vec![
            0xFF, 0x00, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF,
            0xFF, 0xFF,
        ];
        let png_bytes = encode_png(&rgba, 2, 2).unwrap();

        let decoder = png::Decoder::new(Cursor::new(&png_bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size().expect("png output buffer size")];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(info.width, 2);
        assert_eq!(info.height, 2);
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(&buf[..info.buffer_size()], &rgba[..]);
    }

    #[test]
    fn encode_png_rejects_wrong_size_buffer() {
        assert!(encode_png(&[0u8; 10], 2, 2).is_err());
    }

    #[test]
    fn rgb5a3_opaque_known_pixels() {
        // 0xFFFF top bit set, 5R/5G/5B all 1 -> white opaque
        assert_eq!(rgb5a3_to_rgba8(0xFFFF), (0xFF, 0xFF, 0xFF, 0xFF));
        // 0x8000 top bit set, all color bits zero -> black opaque
        assert_eq!(rgb5a3_to_rgba8(0x8000), (0x00, 0x00, 0x00, 0xFF));
        // Pure red opaque: 0_11111_00000_00000 = 0xFC00 | 0x8000 = 0xFC00
        assert_eq!(rgb5a3_to_rgba8(0xFC00), (0xFF, 0x00, 0x00, 0xFF));
    }

    #[test]
    fn rgb5a3_translucent_known_pixels() {
        // 0x0000 top bit clear, alpha 0 -> fully transparent
        assert_eq!(rgb5a3_to_rgba8(0x0000), (0x00, 0x00, 0x00, 0x00));
        // 0x7FFF top bit clear, alpha 7 (max), all color 0xF -> white fully opaque-ish
        // alpha: 7 -> 0b111<<5 | 0b111<<2 | 0b111>>1 = 0xE0 | 0x1C | 0x3 = 0xFF
        // color: 0xF -> (0xF << 4) | 0xF = 0xFF
        assert_eq!(rgb5a3_to_rgba8(0x7FFF), (0xFF, 0xFF, 0xFF, 0xFF));
    }

    #[test]
    fn decode_rgb5a3_solid_red_tile() {
        // One 4x4 tile filled with opaque red (0xFC00 big-endian = bytes [0xFC, 0x00]).
        let mut data = Vec::with_capacity(4 * 4 * 2);
        for _ in 0..16 {
            data.push(0xFC);
            data.push(0x00);
        }
        let rgba = decode_rgb5a3_tiled(&data, 4, 4).unwrap();
        assert_eq!(rgba.len(), 4 * 4 * 4);
        for chunk in rgba.as_chunks::<4>().0 {
            assert_eq!(chunk, &[0xFF, 0x00, 0x00, 0xFF]);
        }
    }

    #[test]
    fn decode_rgb5a3_tiles_are_row_major() {
        // 8x4 image = 2 tiles horizontally, 1 vertically. First tile red, second tile blue.
        let mut data = Vec::with_capacity(8 * 4 * 2);
        for _ in 0..16 {
            data.push(0xFC);
            data.push(0x00);
        }
        for _ in 0..16 {
            data.push(0x80);
            data.push(0x1F);
        }
        let rgba = decode_rgb5a3_tiled(&data, 8, 4).unwrap();

        // Pixel (0,0) is in the first tile -> red
        assert_eq!(&rgba[0..4], &[0xFF, 0x00, 0x00, 0xFF]);
        // Pixel (4,0) is in the second tile -> blue
        let off = 4 * 4;
        assert_eq!(&rgba[off..off + 4], &[0x00, 0x00, 0xFF, 0xFF]);
    }

    #[test]
    fn decode_rgb5a3_rejects_non_multiple_of_4() {
        assert!(decode_rgb5a3_tiled(&[0u8; 200], 3, 4).is_err());
        assert!(decode_rgb5a3_tiled(&[0u8; 200], 4, 3).is_err());
    }

    #[test]
    fn decode_rgb5a3_rejects_short_input() {
        assert!(decode_rgb5a3_tiled(&[0u8; 10], 4, 4).is_err());
    }

    #[test]
    fn i4_tile_decodes_intensity_nibbles() {
        // One 8x8 tile (32 bytes) filled with 0x0F: even pixels take the
        // high nibble (0x0 -> black), odd pixels the low nibble (0xF -> white).
        let rgba = decode_i4_tiled(&[0x0Fu8; 32], 8, 8).unwrap();
        assert_eq!(&rgba[0..4], &[0, 0, 0, 0]);
        assert_eq!(&rgba[4..8], &[0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn decode_i4_pads_odd_dimensions() {
        // 220x22 (PokePark 2 banner) pads to 224x24; decoding must succeed
        // and only emit the requested 220x22 region.
        let padded = 224usize * 24 / 2;
        let rgba = decode_i4_tiled(&vec![0xFFu8; padded], 220, 22).unwrap();
        assert_eq!(rgba.len(), 220 * 22 * 4);
        assert!(rgba.iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn decode_i4_rejects_short_input() {
        assert!(decode_i4_tiled(&[0u8; 10], 8, 8).is_err());
    }

    #[test]
    fn i8_tile_is_raster_order_within_an_8x4_block() {
        // One 8x4 tile whose bytes count up, so texel (x, y) holds y*8 + x.
        let data: Vec<u8> = (0..32u8).collect();
        let rgba = decode_i8_tiled(&data, 8, 4).unwrap();
        assert_eq!(&rgba[0..4], &[0, 0, 0, 0]);
        // (1, 0) -> byte 1, (0, 1) -> byte 8.
        assert_eq!(&rgba[4..8], &[1, 1, 1, 1]);
        let off = 8 * 4;
        assert_eq!(&rgba[off..off + 4], &[8, 8, 8, 8]);
    }

    #[test]
    fn i8_tiles_are_row_major() {
        // 16x4 = two tiles side by side; first all 0x11, second all 0x22.
        let mut data = vec![0x11u8; 32];
        data.extend_from_slice(&[0x22u8; 32]);
        let rgba = decode_i8_tiled(&data, 16, 4).unwrap();
        assert_eq!(&rgba[0..4], &[0x11, 0x11, 0x11, 0x11]);
        let off = 8 * 4;
        assert_eq!(&rgba[off..off + 4], &[0x22, 0x22, 0x22, 0x22]);
    }

    #[test]
    fn ia4_splits_alpha_and_intensity_nibbles() {
        let mut data = vec![0u8; 32];
        data[0] = 0xF0; // A = 15*17 = 255, I = 0
        data[1] = 0x0F; // A = 0, I = 255
        data[2] = 0x88; // both 8*17 = 136
        let rgba = decode_ia4_tiled(&data, 8, 4).unwrap();
        assert_eq!(&rgba[0..4], &[0, 0, 0, 0xFF]);
        assert_eq!(&rgba[4..8], &[0xFF, 0xFF, 0xFF, 0]);
        assert_eq!(&rgba[8..12], &[136, 136, 136, 136]);
    }

    #[test]
    fn ia8_reads_alpha_from_the_high_byte() {
        let mut data = vec![0u8; 32];
        data[0] = 0x80;
        data[1] = 0x40;
        let rgba = decode_ia8_tiled(&data, 4, 4).unwrap();
        assert_eq!(&rgba[0..4], &[0x40, 0x40, 0x40, 0x80]);
    }

    #[test]
    fn rgb565_gx_tiles_are_raster_order() {
        // 8x4 = two 4x4 tiles; first tile red, second tile blue.
        let mut data = Vec::new();
        data.extend(std::iter::repeat_n(0xF800u16.to_be_bytes(), 16).flatten());
        data.extend(std::iter::repeat_n(0x001Fu16.to_be_bytes(), 16).flatten());
        let rgba = decode_rgb565_gx_tiled(&data, 8, 4).unwrap();
        assert_eq!(&rgba[0..4], &[0xFF, 0x00, 0x00, 0xFF]);
        let off = 4 * 4;
        assert_eq!(&rgba[off..off + 4], &[0x00, 0x00, 0xFF, 0xFF]);
    }

    #[test]
    fn ci8_looks_up_the_palette() {
        let palette = [[1, 2, 3, 4], [5, 6, 7, 8]];
        let mut data = vec![0u8; 32];
        data[1] = 1;
        data[2] = 9; // out of range -> transparent black
        let rgba = decode_ci8_tiled(&data, 8, 4, &palette).unwrap();
        assert_eq!(&rgba[0..4], &[1, 2, 3, 4]);
        assert_eq!(&rgba[4..8], &[5, 6, 7, 8]);
        assert_eq!(&rgba[8..12], &[0, 0, 0, 0]);
    }

    #[test]
    fn ci4_reads_the_high_nibble_first() {
        let palette = [[1, 2, 3, 4], [5, 6, 7, 8]];
        let data = vec![0x01u8; 32];
        let rgba = decode_ci4_tiled(&data, 8, 8, &palette).unwrap();
        assert_eq!(&rgba[0..4], &[1, 2, 3, 4]);
        assert_eq!(&rgba[4..8], &[5, 6, 7, 8]);
    }

    #[test]
    fn gx_tiled_rejects_unaligned_dimensions_and_short_input() {
        assert!(decode_i8_tiled(&[0u8; 64], 7, 4).is_err());
        assert!(decode_i8_tiled(&[0u8; 64], 8, 3).is_err());
        assert!(decode_i8_tiled(&[0u8; 8], 8, 4).is_err());
    }

    #[test]
    fn swizzled_offset_walks_z_order() {
        // 4x4: bits interleave x0 y0 x1 y1, so the first 2x2 quad is 0..3
        // and the quad to its right starts at 4.
        let offsets: Vec<u32> = (0..4)
            .flat_map(|y| (0..4).map(move |x| swizzled_offset(x, y, 4, 4)))
            .collect();
        assert_eq!(
            offsets,
            vec![0, 1, 4, 5, 2, 3, 6, 7, 8, 9, 12, 13, 10, 11, 14, 15]
        );
        // Non-square: once y runs out of bits the remaining x bits follow
        // directly, so an 8x2 surface interleaves only x0 with y0.
        assert_eq!(swizzled_offset(2, 0, 8, 2), 4);
        assert_eq!(swizzled_offset(0, 1, 8, 2), 2);
    }

    #[test]
    fn decode_swizzled_a8r8g8b8_unswizzles_and_reorders_channels() {
        // Store a distinct blue value per texel at its swizzled offset, so a
        // correct unswizzle yields the raster index back in the B channel.
        let mut data = vec![0u8; 4 * 4 * 4];
        for y in 0..4u32 {
            for x in 0..4u32 {
                let off = swizzled_offset(x, y, 4, 4) as usize * 4;
                data[off] = (y * 4 + x) as u8; // B
                data[off + 1] = 0x40; // G
                data[off + 2] = 0x80; // R
                data[off + 3] = 0xFF; // A
            }
        }

        let rgba = decode_a8r8g8b8_swizzled(&data, 4, 4).unwrap();
        for i in 0..16usize {
            assert_eq!(&rgba[i * 4..i * 4 + 4], &[0x80, 0x40, i as u8, 0xFF]);
        }
    }

    #[test]
    fn decode_dxt1_solid_block_fills_every_texel() {
        // Equal endpoints (3-color mode) with all-zero selectors: every
        // texel takes endpoint 0.
        let mut block = Vec::new();
        block.extend_from_slice(&0x001Fu16.to_le_bytes());
        block.extend_from_slice(&0x001Fu16.to_le_bytes());
        block.extend_from_slice(&[0u8; 4]);

        let rgba = decode_dxt1(&block, 4, 4).unwrap();
        assert_eq!(rgba.len(), 4 * 4 * 4);
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0x00, 0x00, 0xFF, 0xFF])
        );
    }

    #[test]
    fn decode_dxt1_selectors_are_least_significant_first() {
        // c0 (red) > c1 (blue) selects the opaque 4-color mode; selector byte
        // 0b11_10_01_00 maps the first row's texels to indices 0,1,2,3.
        let mut block = Vec::new();
        block.extend_from_slice(&0xF800u16.to_le_bytes());
        block.extend_from_slice(&0x001Fu16.to_le_bytes());
        block.extend_from_slice(&[0b11_10_01_00u8; 4]);

        let rgba = decode_dxt1(&block, 4, 4).unwrap();
        assert_eq!(&rgba[0..4], &[0xFF, 0x00, 0x00, 0xFF]);
        assert_eq!(&rgba[4..8], &[0x00, 0x00, 0xFF, 0xFF]);
        assert_eq!(
            &rgba[8..12],
            &[mix_third(0xFF, 0x00), 0x00, mix_third(0x00, 0xFF), 0xFF]
        );
    }

    #[test]
    fn decode_dxt1_rejects_short_input() {
        assert!(decode_dxt1(&[0u8; 4], 4, 4).is_err());
    }
}
