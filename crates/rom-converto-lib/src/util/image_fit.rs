//! Decodes user pictures within fixed bounds and fits them to the size a
//! console shows them at.

use std::fs::File;
use std::io::{Cursor, Error, ErrorKind, Read};
use std::path::Path;

use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageError, ImageFormat, ImageReader, Limits, Rgba, RgbaImage};

/// Cover art never needs more; bounds what a decode can allocate.
const MAX_IMAGE_SIDE: u32 = 8192;

/// The JPEG decoder holds the whole file, so its size is bounded too.
const MAX_IMAGE_FILE_LEN: u64 = 64 * 1024 * 1024;

/// The size an image is shown at, and what fills the space a fitted image
/// leaves.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frame {
    pub width: u32,
    pub height: u32,
    pub background: Rgba<u8>,
}

/// Why [`decode`] failed. Callers add the path in their own error type.
pub(crate) enum ImageFitError {
    /// The file cannot be read, or is larger than 64 MiB.
    Read(std::io::Error),
    /// The file is not a PNG or JPEG the decoder can read.
    Decode(ImageError),
}

/// A decoded picture and whether its file was a PNG.
pub(crate) struct DecodedImage {
    pub image: DynamicImage,
    pub is_png: bool,
}

/// Decodes the PNG or JPEG at `path`.
///
/// # Errors
/// Returns [`ImageFitError::Read`] when the file cannot be opened or read or
/// is larger than 64 MiB, and [`ImageFitError::Decode`] when it is not a PNG or JPEG the decoder
/// accepts, or is larger than 8192 pixels on a side.
pub(crate) fn decode(path: &Path) -> Result<DecodedImage, ImageFitError> {
    let bytes = read_bounded(path).map_err(ImageFitError::Read)?;
    // The format comes from the content alone, so only the PNG and JPEG
    // decoders are reachable whatever the file is named.
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(ImageFitError::Read)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    reader.limits(limits);
    let is_png = reader.format() == Some(ImageFormat::Png);
    let image = reader.decode().map_err(ImageFitError::Decode)?;
    Ok(DecodedImage { image, is_png })
}

/// The file at `path`. The limit is on the bytes read, since a pipe reports no
/// length.
fn read_bounded(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_IMAGE_FILE_LEN + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IMAGE_FILE_LEN {
        return Err(Error::new(
            ErrorKind::FileTooLarge,
            "the file is larger than 64 MiB",
        ));
    }
    Ok(bytes)
}

/// `source` scaled to fit inside `frame` and centred on its background.
pub(crate) fn fit_image(source: &RgbaImage, frame: Frame) -> RgbaImage {
    let (width, height) = source.dimensions();
    let scale = f64::min(
        f64::from(frame.width) / f64::from(width),
        f64::from(frame.height) / f64::from(height),
    );
    let scaled_width = scaled(width, scale, frame.width);
    let scaled_height = scaled(height, scale, frame.height);
    let scaled = imageops::resize(source, scaled_width, scaled_height, FilterType::Lanczos3);

    let mut canvas = RgbaImage::from_pixel(frame.width, frame.height, frame.background);
    imageops::overlay(
        &mut canvas,
        &scaled,
        i64::from((frame.width - scaled_width) / 2),
        i64::from((frame.height - scaled_height) / 2),
    );
    canvas
}

/// `length * scale`, rounded, at least one pixel and at most `limit`.
fn scaled(length: u32, scale: f64, limit: u32) -> u32 {
    let pixels = (f64::from(length) * scale).round() as u32;
    pixels.clamp(1, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_oversized_file_is_refused_before_the_decoder_sees_it() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_IMAGE_FILE_LEN + 1).unwrap();
        let Err(ImageFitError::Read(error)) = decode(file.path()) else {
            panic!("an oversized image was not refused");
        };
        assert_eq!(error.kind(), ErrorKind::FileTooLarge);
    }

    #[test]
    fn keeps_every_pixel_of_an_image_that_fills_the_frame() {
        let source = RgbaImage::from_fn(16, 8, |x, y| {
            if x < 4 {
                Rgba([0, 0, 0, 0])
            } else {
                Rgba([x as u8 * 16, y as u8 * 32, 0x55, 0xFF])
            }
        });
        let frame = Frame {
            width: 16,
            height: 8,
            background: Rgba([0, 0, 0, 0]),
        };
        assert_eq!(fit_image(&source, frame), source);
    }
}
