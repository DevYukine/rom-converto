//! The boot screen and XMB images, fitted to the sizes the PSP shows them at.

use std::io::Read;
use std::path::Path;

use image::{GenericImageView, Rgba};

use super::error::{PsxPbpError, PsxPbpResult};
use crate::util::image_fit::{self, Frame, ImageFitError, fit_image};
use crate::util::pixel::encode_png;

const TRANSPARENT: Rgba<u8> = Rgba([0, 0, 0, 0]);
const BLACK: Rgba<u8> = Rgba([0, 0, 0, 0xFF]);

/// A frame-sized PNG up to this size is used as is. Anything larger carries
/// data the PSP never shows and is encoded again.
const MAX_PASS_THROUGH: u64 = 1 << 20;

/// The XMB icon. Transparent around the image, as the XMB draws icons over
/// its own background.
pub(crate) const ICON0: Frame = Frame {
    width: 144,
    height: 80,
    background: TRANSPARENT,
};

/// The full-screen picture behind the game's XMB entry.
pub(crate) const PIC1: Frame = Frame {
    width: 480,
    height: 272,
    background: BLACK,
};

/// The full-screen image shown while the emulator starts.
pub(crate) const SPLASH: Frame = PIC1;

/// Reads the image at `path` as a PNG that fills `frame`.
///
/// # Errors
/// Returns [`PsxPbpError::InvalidImage`] when the file is not a PNG or JPEG
/// the decoder can read, and [`PsxPbpError::ReadImage`] when it cannot be
/// read.
pub(crate) fn fit(path: &Path, frame: Frame) -> PsxPbpResult<Vec<u8>> {
    let read_error = |source| PsxPbpError::ReadImage {
        path: path.to_path_buf(),
        source,
    };
    let decoded = image_fit::decode(path).map_err(|error| match error {
        ImageFitError::Read(source) => read_error(source),
        ImageFitError::Decode(source) => PsxPbpError::InvalidImage {
            path: path.to_path_buf(),
            source,
        },
    })?;
    if decoded.is_png && decoded.image.dimensions() == (frame.width, frame.height) {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(MAX_PASS_THROUGH + 1).read_to_end(&mut bytes))
            .map_err(read_error)?;
        if bytes.len() as u64 <= MAX_PASS_THROUGH {
            return Ok(bytes);
        }
    }
    let fitted = fit_image(&decoded.image.into_rgba8(), frame);
    encode_png(fitted.as_raw(), frame.width, frame.height).map_err(|source| {
        PsxPbpError::ImageEncode {
            path: path.to_path_buf(),
            source,
        }
    })
}

/// The width and height a PNG's IHDR declares, or `None` for anything
/// that is not a PNG.
#[cfg(test)]
pub(crate) fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    crate::info::image::Image::from_png(bytes.to_vec()).map(|image| (image.width, image.height))
}

#[cfg(test)]
pub(crate) mod test_fixtures {
    use std::io::Cursor;

    use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

    /// A `width` by `height` PNG of one colour.
    pub fn png(width: u32, height: u32, colour: Rgba<u8>) -> Vec<u8> {
        encode(
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(width, height, colour)),
            ImageFormat::Png,
        )
    }

    /// A `width` by `height` JPEG of one colour.
    pub fn jpeg(width: u32, height: u32, colour: Rgb<u8>) -> Vec<u8> {
        encode(
            DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, colour)),
            ImageFormat::Jpeg,
        )
    }

    fn encode(image: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), format)
            .unwrap();
        bytes
    }
}

#[cfg(test)]
mod tests {
    use image::{ImageFormat, Rgb, RgbaImage};

    use super::test_fixtures::{jpeg, png};
    use super::*;

    const RED: Rgba<u8> = Rgba([0xFF, 0, 0, 0xFF]);

    fn fit_bytes(name: &str, bytes: &[u8], frame: Frame) -> RgbaImage {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let fitted = fit(&path, frame).unwrap();
        assert_eq!(
            png_dimensions(&fitted),
            Some((frame.width, frame.height)),
            "{name}: fitted size"
        );
        image::load_from_memory(&fitted).unwrap().into_rgba8()
    }

    /// Channels after resampling, or a lossy JPEG round trip, land near the
    /// source rather than on it.
    fn near(actual: Rgba<u8>, expected: Rgba<u8>) -> bool {
        actual
            .0
            .iter()
            .zip(expected.0)
            .all(|(&a, e)| a.abs_diff(e) <= 8)
    }

    #[test]
    fn keeps_a_png_of_the_right_size_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("icon.png");
        let original = png(144, 80, RED);
        std::fs::write(&path, &original).unwrap();
        assert_eq!(fit(&path, ICON0).unwrap(), original);
    }

    #[test]
    fn encodes_again_a_frame_sized_png_with_megabytes_after_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("icon.png");
        let mut padded = png(144, 80, RED);
        padded.resize(padded.len() + (2 << 20), 0);
        std::fs::write(&path, &padded).unwrap();
        let fitted = fit(&path, ICON0).unwrap();
        assert!((fitted.len() as u64) < MAX_PASS_THROUGH, "{}", fitted.len());
        assert_eq!(png_dimensions(&fitted), Some((144, 80)));
    }

    #[test]
    fn rejects_a_tga_whatever_it_is_named() {
        let mut tga = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(RgbaImage::from_pixel(144, 80, RED))
            .write_to(&mut tga, ImageFormat::Tga)
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.tga");
        std::fs::write(&path, tga.into_inner()).unwrap();
        let err = fit(&path, ICON0).unwrap_err();
        assert!(matches!(err, PsxPbpError::InvalidImage { .. }), "{err}");
    }

    #[test]
    fn centres_a_square_cover_on_a_transparent_icon() {
        let icon = fit_bytes("cover.jpg", &jpeg(500, 500, Rgb([0xFF, 0, 0])), ICON0);
        // 500x500 scales to 80x80, leaving 32 transparent columns each side.
        assert!(
            near(*icon.get_pixel(72, 40), RED),
            "centre {:?}",
            icon.get_pixel(72, 40)
        );
        assert!(near(*icon.get_pixel(32, 0), RED), "left edge of the cover");
        assert_eq!(*icon.get_pixel(31, 40), TRANSPARENT, "left margin");
        assert_eq!(*icon.get_pixel(112, 40), TRANSPARENT, "right margin");
    }

    #[test]
    fn letterboxes_a_wide_background_in_black() {
        let background = fit_bytes("wide.png", &png(960, 272, RED), PIC1);
        // 960x272 scales to 480x136, leaving 68 black rows above and below.
        assert_eq!(*background.get_pixel(240, 67), BLACK, "top band");
        assert!(near(*background.get_pixel(240, 68), RED), "first image row");
        assert!(near(*background.get_pixel(240, 203), RED), "last image row");
        assert_eq!(*background.get_pixel(240, 204), BLACK, "bottom band");
    }

    #[test]
    fn scales_a_small_image_up() {
        let splash = fit_bytes("small.png", &png(48, 27, RED), SPLASH);
        // 48x27 scales ten times to 480x270: one black row above and below.
        assert_eq!(*splash.get_pixel(0, 0), BLACK, "top band");
        assert!(near(*splash.get_pixel(0, 1), RED), "first image row");
        assert!(near(*splash.get_pixel(479, 270), RED), "last image row");
        assert_eq!(*splash.get_pixel(479, 271), BLACK, "bottom band");
    }

    #[test]
    fn rejects_a_file_that_is_not_an_image() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.png");
        std::fs::write(&path, b"not an image").unwrap();
        let err = fit(&path, ICON0).unwrap_err();
        assert!(matches!(err, PsxPbpError::InvalidImage { .. }), "{err}");
    }

    #[test]
    fn rejects_a_png_header_with_no_image_behind_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("icon.png");
        let mut truncated = png(144, 80, RED);
        truncated.truncate(33);
        assert_eq!(png_dimensions(&truncated), Some((144, 80)));
        std::fs::write(&path, &truncated).unwrap();
        let err = fit(&path, ICON0).unwrap_err();
        assert!(matches!(err, PsxPbpError::InvalidImage { .. }), "{err}");
    }

    #[test]
    fn refuses_an_image_taller_than_the_decoder_limit_naming_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tall.png");
        std::fs::write(&path, png(1, 9000, RED)).unwrap();
        let err = fit(&path, ICON0).unwrap_err();
        assert!(matches!(err, PsxPbpError::InvalidImage { .. }), "{err}");
        assert!(err.to_string().contains("tall.png"), "{err}");
    }

    #[test]
    fn reads_png_dimensions_from_the_header() {
        assert_eq!(png_dimensions(&png(144, 80, RED)), Some((144, 80)));
        assert_eq!(png_dimensions(&jpeg(8, 8, Rgb([0, 0, 0]))), None);
        assert_eq!(png_dimensions(b"\x89PNG\r\n\x1a\n"), None);
    }
}
