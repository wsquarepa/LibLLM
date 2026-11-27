//! Validation and normalization of pictures chosen for cards and personas.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits};

use crate::sessions_store::SessionStoreError;

#[derive(Debug, thiserror::Error)]
pub enum PictureError {
    #[error("unsupported picture format {format:?}; expected PNG, JPEG, or WebP")]
    UnsupportedFormat { format: Option<ImageFormat> },
    #[error("failed to decode {format:?} picture: {source}")]
    Decode {
        format: ImageFormat,
        #[source]
        source: ImageError,
    },
    #[error("failed to encode PNG picture: {0}")]
    Encode(#[source] ImageError),
    #[error(transparent)]
    Storage(#[from] SessionStoreError),
}

pub(crate) fn encode_png(bytes: &[u8]) -> Result<Vec<u8>, PictureError> {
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
