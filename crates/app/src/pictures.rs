//! Validation and normalization of pictures chosen for cards and personas.

use std::io::Cursor;

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits};

#[derive(Debug, thiserror::Error)]
pub enum PictureError {
    #[error("this is not a PNG, JPEG, or WebP picture")]
    UnsupportedFormat { format: Option<ImageFormat> },
    #[error("the picture could not be read, as it may be damaged or too large")]
    Decode {
        format: ImageFormat,
        #[source]
        source: ImageError,
    },
    #[error("failed to encode PNG picture")]
    Encode(#[source] ImageError),
}

/// Re-encodes PNG, JPEG, or WebP bytes as the uncropped PNG a picture is stored as.
///
/// Errors when the bytes are not such a picture or cannot be converted.
pub fn encode_picture(bytes: &[u8]) -> Result<Vec<u8>, PictureError> {
    let format = match image::guess_format(bytes).ok() {
        Some(format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)) => format,
        format => return Err(PictureError::UnsupportedFormat { format }),
    };
    let picture =
        decode_oriented(bytes, format).map_err(|source| PictureError::Decode { format, source })?;
    let mut png = Cursor::new(Vec::new());
    picture
        .write_to(&mut png, ImageFormat::Png)
        .map_err(PictureError::Encode)?;
    Ok(png.into_inner())
}

/// The width and height in pixels at which a PNG picture is shown, with its EXIF orientation
/// applied. Reads only the metadata ahead of the pixels, so damage in the pixels goes unnoticed.
///
/// Errors when the bytes do not start with a readable PNG header.
pub fn picture_dimensions(png: &[u8]) -> Result<(u32, u32), PictureError> {
    oriented_dimensions(png).map_err(|source| PictureError::Decode {
        format: ImageFormat::Png,
        source,
    })
}

fn oriented_dimensions(png: &[u8]) -> Result<(u32, u32), ImageError> {
    let mut decoder =
        ImageReader::with_format(Cursor::new(png), ImageFormat::Png).into_decoder()?;
    let (width, height) = decoder.dimensions();
    Ok(match decoder.orientation()? {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        Orientation::NoTransforms
        | Orientation::Rotate180
        | Orientation::FlipHorizontal
        | Orientation::FlipVertical => (width, height),
    })
}

fn decode_oriented(bytes: &[u8], format: ImageFormat) -> Result<DynamicImage, ImageError> {
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?;
    // Match ImageReader::decode's buffer limit when taking the decoder directly for EXIF.
    let mut limits = Limits::default();
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

#[cfg(test)]
mod tests {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder};

    use super::*;

    /// The PNG of a 4 by 2 picture whose EXIF block holds only `orientation`.
    fn png_with_orientation(orientation: u8) -> Vec<u8> {
        let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        exif.extend([orientation, 0, 0, 0, 0, 0, 0, 0]);
        let mut png = Vec::new();
        let mut encoder = PngEncoder::new(&mut png);
        encoder.set_exif_metadata(exif).unwrap();
        encoder
            .write_image(&[0; 4 * 2 * 3], 4, 2, ExtendedColorType::Rgb8)
            .unwrap();
        png
    }

    #[test]
    fn the_dimensions_read_from_the_header_are_those_of_the_decoded_picture() {
        for orientation in 1..=8 {
            let png = png_with_orientation(orientation);
            let decoded = decode_oriented(&png, ImageFormat::Png).unwrap();

            assert_eq!(
                picture_dimensions(&png).unwrap(),
                (decoded.width(), decoded.height()),
                "orientation {orientation}"
            );
        }
        assert_eq!(
            picture_dimensions(&png_with_orientation(6)).unwrap(),
            (2, 4)
        );
    }
}
