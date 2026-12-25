//! Validation and normalization of pictures chosen for cards and personas.

use std::io::Cursor;

use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, Rgba};

/// The longest side in pixels of a picture chosen in the app (ADR-0014).
const MAX_PICTURE_SIDE: u32 = 2048;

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

/// Re-encodes PNG, JPEG, or WebP bytes as the uncropped PNG a picture is stored as, scaled down
/// to a longest side of `MAX_PICTURE_SIDE` when it is larger.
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
    within_max_side(picture)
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

fn within_max_side(picture: DynamicImage) -> DynamicImage {
    if picture.width().max(picture.height()) <= MAX_PICTURE_SIDE {
        return picture;
    }
    let scaled_down = |picture: DynamicImage| {
        picture.resize(MAX_PICTURE_SIDE, MAX_PICTURE_SIDE, FilterType::CatmullRom)
    };
    if !picture.color().has_alpha() {
        return scaled_down(picture);
    }
    // Resizing averages channels without regard to alpha, so the hidden colour of transparent
    // pixels would tint the edges beside them unless each colour is weighted by its alpha first.
    let mut weighted = picture.into_rgba8();
    weighted.pixels_mut().for_each(premultiply);
    let mut scaled = scaled_down(weighted.into()).into_rgba8();
    scaled.pixels_mut().for_each(unpremultiply);
    scaled.into()
}

fn premultiply(Rgba([colour @ .., alpha]): &mut Rgba<u8>) {
    let alpha = u16::from(*alpha);
    for channel in colour {
        *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
    }
}

fn unpremultiply(Rgba([colour @ .., alpha]): &mut Rgba<u8>) {
    let alpha = u16::from(*alpha);
    for channel in colour {
        *channel = (u16::from(*channel) * 255 + alpha / 2)
            .checked_div(alpha)
            .map_or(0, |value| value.min(255) as u8);
    }
}

#[cfg(test)]
mod tests {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder, RgbImage, RgbaImage};

    use super::*;

    /// The PNG of a black `width` by `height` picture whose EXIF block holds only `orientation`.
    fn png_with_orientation(orientation: u8, (width, height): (u32, u32)) -> Vec<u8> {
        let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        exif.extend([orientation, 0, 0, 0, 0, 0, 0, 0]);
        let mut png = Vec::new();
        let mut encoder = PngEncoder::new(&mut png);
        encoder.set_exif_metadata(exif).unwrap();
        encoder
            .write_image(
                &RgbImage::new(width, height),
                width,
                height,
                ExtendedColorType::Rgb8,
            )
            .unwrap();
        png
    }

    #[test]
    fn the_dimensions_read_from_the_header_are_those_of_the_decoded_picture() {
        for orientation in 1..=8 {
            let png = png_with_orientation(orientation, (4, 2));
            let decoded = decode_oriented(&png, ImageFormat::Png).unwrap();

            assert_eq!(
                picture_dimensions(&png).unwrap(),
                (decoded.width(), decoded.height()),
                "orientation {orientation}"
            );
        }
        assert_eq!(
            picture_dimensions(&png_with_orientation(6, (4, 2))).unwrap(),
            (2, 4)
        );
    }

    #[test]
    fn a_chosen_picture_is_scaled_down_to_the_longest_side_and_never_enlarged() {
        for (orientation, chosen, stored) in [
            (1, (4000, 30), (2048, 15)),
            (6, (4000, 30), (15, 2048)),
            (1, (2048, 100), (2048, 100)),
            (1, (4, 2), (4, 2)),
        ] {
            let png = encode_picture(&png_with_orientation(orientation, chosen)).unwrap();

            assert_eq!(
                picture_dimensions(&png).unwrap(),
                stored,
                "{chosen:?} with orientation {orientation}"
            );
        }
    }

    #[test]
    fn scaling_down_keeps_the_hidden_colour_of_transparent_pixels_out_of_the_edges() {
        let half_transparent = RgbaImage::from_fn(3000, 4, |x, _| {
            if x < 1500 {
                Rgba([0, 0, 0, 0])
            } else {
                Rgba([200, 100, 50, 255])
            }
        });
        let mut input = Cursor::new(Vec::new());
        half_transparent
            .write_to(&mut input, ImageFormat::Png)
            .unwrap();

        let png = encode_picture(&input.into_inner()).unwrap();

        let stored = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(stored.width(), MAX_PICTURE_SIDE);
        assert!(stored.pixels().any(|pixel| pixel[3] == 0));
        for pixel in stored.pixels().filter(|pixel| pixel[3] > 16) {
            for (channel, expected) in [200_u8, 100, 50].into_iter().enumerate() {
                assert!(pixel[channel].abs_diff(expected) <= 8, "{pixel:?}");
            }
        }
    }
}
