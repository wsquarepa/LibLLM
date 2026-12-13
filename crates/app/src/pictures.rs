//! Validation and normalization of pictures chosen for cards and personas.

use std::io::Cursor;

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
