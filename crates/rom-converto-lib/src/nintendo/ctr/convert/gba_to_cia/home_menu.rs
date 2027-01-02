//! What the HOME Menu shows for the title: the SMDH with its names and icons,
//! and the CBMD banner with its picture and sound.

use std::path::Path;

use image::imageops::{self, FilterType};
use image::{ImageFormat, Rgba, RgbaImage};

use super::error::{GbaToCiaError, GbaToCiaResult};
use crate::nintendo::ctr::models::smdh::{
    SMDH_AGE_RATINGS_OFFSET, SMDH_FLAGS_OFFSET, SMDH_LARGE_ICON_DIM, SMDH_LARGE_ICON_OFFSET,
    SMDH_MAGIC, SMDH_REGION_LOCK_OFFSET, SMDH_SMALL_ICON_DIM, SMDH_SMALL_ICON_OFFSET,
    SMDH_TITLE_ENTRY_SIZE, SMDH_TITLES_OFFSET, SMDH_TOTAL_SIZE,
};
use crate::util::image_fit::{self, Frame, ImageFitError, fit_image};
use crate::util::pixel::{encode_rgb565_morton_tiled, encode_rgba4444_morton_tiled};

/// The large icon. Its texels have no alpha, so a transparent picture is
/// drawn on white.
pub(super) const ICON: Frame = Frame {
    width: SMDH_LARGE_ICON_DIM,
    height: SMDH_LARGE_ICON_DIM,
    background: Rgba([0xFF; 4]),
};

/// The banner picture on the top screen. The model blends its alpha.
pub(super) const BANNER: Frame = Frame {
    width: 256,
    height: 128,
    background: Rgba([0; 4]),
};

const REGION_FREE: u32 = 0x7FFF_FFFF;

/// Visible (0x1), autosave (0x10), uses save data (0x80), and records usage
/// (0x100).
const SMDH_FLAGS: u32 = 0x191;

const CBMD_HEADER_LEN: usize = 0x88;
const CBMD_SOUND_OFFSET: usize = 0x84;

/// The banner model, which ends where its 256x128 texture starts.
const BANNER_CGFX: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../resources/ctr_gba_vc/banner_cgfx.bin"
));

const SOUND_RATE: u32 = 32728;
const SOUND_FRAMES: u32 = 8192;
const SOUND_CHANNEL_LEN: u32 = SOUND_FRAMES * 2;

const BCWAV_HEADER_LEN: u32 = 0x40;
const BCWAV_INFO_LEN: u32 = 0x60;
const BCWAV_DATA_LEN: u32 = 0x20 + 2 * SOUND_CHANNEL_LEN;

/// Reads the picture at `path`, or the `built_in` PNG without one, fitted to
/// `frame`.
///
/// # Errors
/// Returns [`GbaToCiaError::ReadImage`] when the file cannot be read, and
/// [`GbaToCiaError::InvalidImage`] when it is not a PNG or JPEG the decoder
/// accepts.
pub(super) fn load_picture(
    path: Option<&Path>,
    built_in: &[u8],
    frame: Frame,
) -> GbaToCiaResult<RgbaImage> {
    let picture = match path {
        Some(path) => {
            let decoded = image_fit::decode(path).map_err(|error| match error {
                ImageFitError::Read(source) => GbaToCiaError::ReadImage {
                    path: path.to_path_buf(),
                    source,
                },
                ImageFitError::Decode(source) => GbaToCiaError::InvalidImage {
                    path: path.to_path_buf(),
                    source,
                },
            })?;
            decoded.image
        }
        None => image::load_from_memory_with_format(built_in, ImageFormat::Png)
            .expect("the embedded pictures are valid PNG files"),
    };
    Ok(fit_image(&picture.into_rgba8(), frame))
}

/// Builds the SMDH with the same names in every language. `icon` has the size
/// of [`ICON`].
pub(super) fn build_smdh(title: &str, publisher: &str, icon: &RgbaImage) -> Vec<u8> {
    let mut smdh = vec![0u8; SMDH_TOTAL_SIZE];
    smdh[..4].copy_from_slice(&SMDH_MAGIC);
    let titles = &mut smdh[SMDH_TITLES_OFFSET..SMDH_AGE_RATINGS_OFFSET];
    for entry in titles.as_chunks_mut::<SMDH_TITLE_ENTRY_SIZE>().0 {
        put_utf16(&mut entry[..0x80], title);
        put_utf16(&mut entry[0x80..0x180], title);
        put_utf16(&mut entry[0x180..], publisher);
    }
    smdh[SMDH_REGION_LOCK_OFFSET..SMDH_REGION_LOCK_OFFSET + 4]
        .copy_from_slice(&REGION_FREE.to_le_bytes());
    smdh[SMDH_FLAGS_OFFSET..SMDH_FLAGS_OFFSET + 4].copy_from_slice(&SMDH_FLAGS.to_le_bytes());

    let small_icon = imageops::resize(
        icon,
        SMDH_SMALL_ICON_DIM,
        SMDH_SMALL_ICON_DIM,
        FilterType::Lanczos3,
    );
    smdh[SMDH_SMALL_ICON_OFFSET..SMDH_LARGE_ICON_OFFSET]
        .copy_from_slice(&encode_rgb565_morton_tiled(&small_icon));
    smdh[SMDH_LARGE_ICON_OFFSET..].copy_from_slice(&encode_rgb565_morton_tiled(icon));
    smdh
}

/// Writes `text` into the zeroed `field` as UTF-16LE, cut after the last whole
/// character that leaves room for the NUL terminator.
fn put_utf16(field: &mut [u8], text: &str) {
    let units = field.as_chunks_mut::<2>().0;
    let mut at = 0;
    for character in text.chars() {
        let mut buffer = [0u16; 2];
        let encoded = character.encode_utf16(&mut buffer);
        if at + encoded.len() >= units.len() {
            break;
        }
        for unit in encoded {
            units[at] = unit.to_le_bytes();
            at += 1;
        }
    }
}

/// Builds the CBMD banner: the model with `picture` as its texture, then a
/// silent sound. `picture` has the size of [`BANNER`].
pub(super) fn build_banner(picture: &RgbaImage) -> Vec<u8> {
    let mut cgfx = BANNER_CGFX.to_vec();
    cgfx.extend(encode_rgba4444_morton_tiled(picture));

    let mut banner = vec![0u8; CBMD_HEADER_LEN];
    banner[..4].copy_from_slice(b"CBMD");
    banner[0x8..0xC].copy_from_slice(&(CBMD_HEADER_LEN as u32).to_le_bytes());
    banner.extend(lz11_literals(&cgfx));
    banner.resize(banner.len().next_multiple_of(0x10), 0);
    let sound_offset = banner.len() as u32;
    banner[CBMD_SOUND_OFFSET..CBMD_HEADER_LEN].copy_from_slice(&sound_offset.to_le_bytes());
    banner.extend(silent_bcwav());
    banner
}

/// `data` as an LZ11 stream without back references. The banner is small next
/// to the ROM, so compressing it would save nothing that matters.
fn lz11_literals(data: &[u8]) -> Vec<u8> {
    let mut stream = vec![0x11];
    stream.extend_from_slice(&(data.len() as u32).to_le_bytes()[..3]);
    for literals in data.chunks(8) {
        stream.push(0);
        stream.extend_from_slice(literals);
    }
    stream
}

/// A quarter second of silent 16-bit stereo. The 16-bit fields come in pairs,
/// so each pair is written as one little-endian word.
fn silent_bcwav() -> Vec<u8> {
    let header = [
        u32::from_le_bytes(*b"CWAV"),
        (BCWAV_HEADER_LEN << 16) | 0xFEFF,
        0x0201_0000,
        BCWAV_HEADER_LEN + BCWAV_INFO_LEN + BCWAV_DATA_LEN,
        2,
        0x7000,
        BCWAV_HEADER_LEN,
        BCWAV_INFO_LEN,
        0x7001,
        BCWAV_HEADER_LEN + BCWAV_INFO_LEN,
        BCWAV_DATA_LEN,
    ];
    let info = [
        u32::from_le_bytes(*b"INFO"),
        BCWAV_INFO_LEN,
        // PCM16, not looped.
        1,
        SOUND_RATE,
        0,
        SOUND_FRAMES,
        0,
        // Two channels, each with a reference to its entry below.
        2,
        0x7100,
        0x14,
        0x7100,
        0x28,
        // Sample offsets count from the end of the 8-byte DATA header.
        0x1F00,
        0x18,
        0,
        u32::MAX,
        0,
        0x1F00,
        0x18 + SOUND_CHANNEL_LEN,
        0,
        u32::MAX,
        0,
    ];
    let data = [u32::from_le_bytes(*b"DATA"), BCWAV_DATA_LEN];
    [
        zero_padded(&header, BCWAV_HEADER_LEN),
        zero_padded(&info, BCWAV_INFO_LEN),
        zero_padded(&data, BCWAV_DATA_LEN),
    ]
    .concat()
}

fn zero_padded(words: &[u32], len: u32) -> Vec<u8> {
    let mut bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    bytes.resize(len as usize, 0);
    bytes
}

#[cfg(test)]
mod tests {
    use super::super::{BANNER_PNG, ICON_PNG};
    use super::*;
    use crate::util::bytes::{u16_le, u32_le};

    const RED: Rgba<u8> = Rgba([0xFF, 0, 0, 0xFF]);

    fn solid(frame: Frame, colour: Rgba<u8>) -> RgbaImage {
        RgbaImage::from_pixel(frame.width, frame.height, colour)
    }

    fn smdh_named(title: &str, publisher: &str) -> Vec<u8> {
        build_smdh(title, publisher, &solid(ICON, RED))
    }

    fn text(field: &[u8]) -> String {
        let units: Vec<u16> = field
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .take_while(|&unit| unit != 0)
            .collect();
        String::from_utf16(&units).unwrap()
    }

    /// Reads a stream whose flag bytes are all 0, so every group is up to
    /// eight literal bytes.
    fn unpack_literals(stream: &[u8]) -> Vec<u8> {
        assert_eq!(stream[0], 0x11);
        let len = (u32_le(stream, 0) >> 8) as usize;
        let mut data = Vec::new();
        let mut at = 4;
        while data.len() < len {
            assert_eq!(stream[at], 0, "flags at {at:#X}");
            let literals = (len - data.len()).min(8);
            data.extend_from_slice(&stream[at + 1..at + 1 + literals]);
            at += 1 + literals;
        }
        data
    }

    #[test]
    fn smdh_names_the_title_in_every_language() {
        let smdh = smdh_named("Synth Game", "Synth Maker");
        assert_eq!(smdh.len(), 0x36C0);
        assert_eq!(&smdh[..8], b"SMDH\0\0\0\0");
        for language in 0..16 {
            let entry = &smdh[0x8 + language * 0x200..][..0x200];
            assert_eq!(text(&entry[..0x80]), "Synth Game", "short {language}");
            assert_eq!(text(&entry[0x80..0x180]), "Synth Game", "long {language}");
            assert_eq!(text(&entry[0x180..]), "Synth Maker", "maker {language}");
        }
        assert_eq!(u32_le(&smdh, 0x2018), 0x7FFF_FFFF);
        assert_eq!(u32_le(&smdh, 0x2028), 0x191);
    }

    #[test]
    fn smdh_cuts_names_to_whole_characters_and_a_terminator() {
        let long = "b".repeat(300);
        let smdh = smdh_named(&long, &long);
        assert_eq!(text(&smdh[0x8..0x88]), "b".repeat(63));
        assert_eq!(text(&smdh[0x88..0x188]), "b".repeat(127));
        assert_eq!(text(&smdh[0x188..0x208]), "b".repeat(63));

        // The last character takes two units and ends at the limit.
        let fits = format!("{}\u{1F3AE}", "a".repeat(61));
        assert_eq!(text(&smdh_named(&fits, "")[0x8..0x88]), fits);

        // One unit is left for a character that needs two.
        let cut = format!("{}\u{1F3AE}z", "a".repeat(62));
        assert_eq!(text(&smdh_named(&cut, "")[0x8..0x88]), "a".repeat(62));
    }

    #[test]
    fn smdh_holds_both_icons_as_rgb565() {
        let smdh = smdh_named("Synth Game", "");
        assert_eq!(u16_le(&smdh, 0x2040), 0xF800, "24x24 icon");
        assert_eq!(u16_le(&smdh, 0x24C0), 0xF800, "48x48 icon");
    }

    #[test]
    fn banner_wraps_the_model_and_its_texture() {
        let mut picture = solid(BANNER, RED);
        picture.put_pixel(0, 0, Rgba([0x12, 0x34, 0x56, 0x78]));
        picture.put_pixel(0, 1, Rgba([0, 0xFF, 0, 0xFF]));
        picture.put_pixel(8, 0, Rgba([0, 0, 0xFF, 0xFF]));
        picture.put_pixel(0, 8, Rgba([0, 0, 0, 0]));
        let banner = build_banner(&picture);

        assert_eq!(&banner[..8], b"CBMD\0\0\0\0");
        assert_eq!(u32_le(&banner, 0x8), 0x88);
        assert!(banner[0xC..0x84].iter().all(|&byte| byte == 0));
        let sound = u32_le(&banner, 0x84) as usize;
        assert_eq!(sound % 0x10, 0);
        assert_eq!(&banner[sound..sound + 4], b"CWAV");

        let cgfx = unpack_literals(&banner[0x88..sound]);
        assert_eq!(cgfx.len(), 71040);
        let (model, texture) = cgfx.split_at(0x1580);
        assert_eq!(model, BANNER_CGFX);
        let texel = |index: usize| u16_le(texture, index * 2);
        assert_eq!(texel(0), 0x1357, "first texel");
        assert_eq!(texel(1), 0xF00F, "right of it");
        assert_eq!(texel(2), 0x0F0F, "below it");
        assert_eq!(texel(64), 0x00FF, "second tile");
        assert_eq!(texel(32 * 64), 0, "second row of tiles");
    }

    #[test]
    fn banner_ends_with_a_silent_stereo_sound() {
        let banner = build_banner(&solid(BANNER, RED));
        let sound = &banner[u32_le(&banner, 0x84) as usize..];
        assert_eq!(sound.len(), 0x80C0);
        assert_eq!(&sound[..4], b"CWAV");
        assert_eq!(u16_le(sound, 0x4), 0xFEFF);
        assert_eq!(u16_le(sound, 0x6), 0x40);
        assert_eq!(&sound[0x40..0x44], b"INFO");
        assert_eq!(&sound[0xA0..0xA4], b"DATA");
        let fields = [
            (0x8, 0x0201_0000),
            (0xC, 0x80C0),
            (0x10, 2),
            (0x14, 0x7000),
            (0x18, 0x40),
            (0x1C, 0x60),
            (0x20, 0x7001),
            (0x24, 0xA0),
            (0x28, 0x8020),
            (0x44, 0x60),
            (0x48, 1),
            (0x4C, 32728),
            (0x50, 0),
            (0x54, 8192),
            (0x58, 0),
            (0x5C, 2),
            (0x60, 0x7100),
            (0x64, 0x14),
            (0x68, 0x7100),
            (0x6C, 0x28),
            (0x70, 0x1F00),
            (0x74, 0x18),
            (0x78, 0),
            (0x7C, 0xFFFF_FFFF),
            (0x80, 0),
            (0x84, 0x1F00),
            (0x88, 0x4018),
            (0x8C, 0),
            (0x90, 0xFFFF_FFFF),
            (0x94, 0),
            (0xA4, 0x8020),
        ];
        for (at, value) in fields {
            assert_eq!(u32_le(sound, at), value, "field at {at:#X}");
        }
        assert!(sound[0xA8..].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn built_in_pictures_fill_their_frames() {
        for (png, frame) in [(ICON_PNG, ICON), (BANNER_PNG, BANNER)] {
            let size = (frame.width, frame.height);
            let drawn = image::load_from_memory(png).unwrap().into_rgba8();
            assert_eq!(drawn.dimensions(), size);
            let loaded = load_picture(None, png, frame).unwrap();
            assert_eq!(loaded.dimensions(), size);
        }
    }

    #[test]
    fn a_transparent_picture_is_white_as_an_icon_and_stays_clear_as_a_banner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clear.png");
        RgbaImage::new(96, 96).save(&path).unwrap();
        let icon = load_picture(Some(&path), ICON_PNG, ICON).unwrap();
        assert_eq!(icon, solid(ICON, Rgba([0xFF; 4])));
        let banner = load_picture(Some(&path), BANNER_PNG, BANNER).unwrap();
        assert_eq!(banner, solid(BANNER, Rgba([0; 4])));
    }

    #[test]
    fn refuses_a_file_that_is_not_an_image() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("icon.png");
        std::fs::write(&path, b"not an image").unwrap();
        let err = load_picture(Some(&path), ICON_PNG, ICON).unwrap_err();
        assert!(matches!(err, GbaToCiaError::InvalidImage { .. }), "{err}");
    }

    #[test]
    fn a_missing_image_is_a_read_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.png");
        let err = load_picture(Some(&path), ICON_PNG, ICON).unwrap_err();
        assert!(matches!(err, GbaToCiaError::ReadImage { .. }), "{err}");
    }
}
