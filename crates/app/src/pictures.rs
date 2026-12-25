//! Validation and normalization of pictures chosen for cards and personas.

use std::io::Cursor;

use image::imageops::{self, FilterType};
use image::metadata::Orientation;
use image::{
    DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, Rgba, RgbaImage,
};

/// The longest side in pixels of a picture chosen in the app (ADR-0014).
const MAX_PICTURE_SIDE: u32 = 2048;

/// Below this alpha, rounding a premultiplied colour to 8 bits shifts it by more than 8 levels.
const LEAST_ALPHA_KEEPING_COLOUR: u8 = 16;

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
    let longest_side = picture.width().max(picture.height());
    let scale = f64::from(MAX_PICTURE_SIDE) / f64::from(longest_side);
    let mut png = Cursor::new(Vec::new());
    scaled_down(picture, scale, FilterType::CatmullRom)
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

/// Decodes a PNG picture, with its EXIF orientation applied, and shrinks it to the smallest size of
/// the same shape that still covers `width` by `height`. Nothing is cropped, and a picture that
/// does not cover that size already keeps its own.
///
/// Errors when the bytes are not a readable PNG or its pixels take more than the 512 MiB that
/// [`Limits`] allows by default.
pub fn picture_thumbnail(png: &[u8], width: u32, height: u32) -> Result<RgbaImage, PictureError> {
    let picture =
        decode_oriented(png, ImageFormat::Png).map_err(|source| PictureError::Decode {
            format: ImageFormat::Png,
            source,
        })?;
    let scale = (f64::from(width) / f64::from(picture.width()))
        .max(f64::from(height) / f64::from(picture.height()));
    let thumbnail = scaled_down(picture, scale, FilterType::Triangle).into_rgba8();
    Ok(with_colour_around_edges(&thumbnail))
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

/// Shrinks `picture` to `scale` of its size, or returns it as it is when `scale` is 1 or more.
fn scaled_down(picture: DynamicImage, scale: f64, filter: FilterType) -> DynamicImage {
    if scale >= 1. {
        return picture;
    }
    let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    let (width, height) = (scaled(picture.width()), scaled(picture.height()));
    if !picture.color().has_alpha() {
        return picture.resize_exact(width, height, filter);
    }
    // Resizing averages channels without regard to alpha, so the hidden colour of transparent
    // pixels would tint the edges beside them unless each colour is weighted by its alpha first.
    let mut weighted = picture.into_rgba8();
    weighted.pixels_mut().for_each(premultiply);
    let mut scaled = imageops::resize(&weighted, width, height, filter);
    scaled.pixels_mut().for_each(unpremultiply);
    scaled.into()
}

/// Gives pixels too faint to hold their own colour that of the visible pixels beside them. The GPU
/// blends neighbouring pixels without regard to alpha, so an edge beside black, unseen pixels
/// would get a dark fringe.
fn with_colour_around_edges(picture: &RgbaImage) -> RgbaImage {
    let (width, height) = picture.dimensions();
    RgbaImage::from_fn(width, height, |x, y| {
        let own = *picture.get_pixel(x, y);
        if own[3] >= LEAST_ALPHA_KEEPING_COLOUR {
            return own;
        }
        let mut colours = [0_u32; 3];
        let mut alphas = 0_u32;
        for beside_y in y.saturating_sub(1)..=(y + 1).min(height - 1) {
            for beside_x in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                let Rgba([colour @ .., alpha]) = *picture.get_pixel(beside_x, beside_y);
                let alpha = u32::from(alpha);
                alphas += alpha;
                for (sum, channel) in colours.iter_mut().zip(colour) {
                    *sum += u32::from(channel) * alpha;
                }
            }
        }
        if alphas == 0 {
            return own;
        }
        let [red, green, blue] = colours.map(|sum| ((sum + alphas / 2) / alphas) as u8);
        Rgba([red, green, blue, own[3]])
    })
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
    use image::{ExtendedColorType, ImageEncoder, RgbImage};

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

    fn png_of(picture: &RgbaImage) -> Vec<u8> {
        let mut png = Cursor::new(Vec::new());
        picture.write_to(&mut png, ImageFormat::Png).unwrap();
        png.into_inner()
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

        let png = encode_picture(&png_of(&half_transparent)).unwrap();

        let stored = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(stored.width(), MAX_PICTURE_SIDE);
        assert!(stored.pixels().any(|pixel| pixel[3] == 0));
        for pixel in stored.pixels().filter(|pixel| pixel[3] > 16) {
            for (channel, expected) in [200_u8, 100, 50].into_iter().enumerate() {
                assert!(pixel[channel].abs_diff(expected) <= 8, "{pixel:?}");
            }
        }
    }

    #[test]
    fn a_thumbnail_keeps_the_shape_and_just_covers_the_size_without_enlarging() {
        for (original, expected) in [
            ((1024, 1536), (240, 360)),
            ((900, 600), (540, 360)),
            ((300, 1200), (240, 960)),
            ((200, 900), (200, 900)),
            ((40, 60), (40, 60)),
        ] {
            let png = png_of(&RgbaImage::new(original.0, original.1));

            assert_eq!(
                picture_thumbnail(&png, 240, 360).unwrap().dimensions(),
                expected,
                "{original:?}"
            );
        }
        let turned = picture_thumbnail(&png_with_orientation(6, (4, 2)), 1, 2).unwrap();
        assert_eq!(turned.dimensions(), (1, 2));
    }

    #[test]
    fn a_cut_out_drawn_from_its_thumbnail_has_no_dark_fringe() {
        let white_beside_unseen_black =
            RgbaImage::from_fn(16, 8, |x, _| Rgba(if x < 6 { [255; 4] } else { [0; 4] }));

        let thumbnail = picture_thumbnail(&png_of(&white_beside_unseen_black), 8, 4).unwrap();

        assert_eq!(thumbnail.width(), 8);
        let row: Vec<_> = thumbnail.rows().next().unwrap().collect();
        assert!(row.iter().any(|pixel| pixel[3] == 0));
        for beside in row.windows(2) {
            // Halfway between two pixels, as the GPU samples and blends them over white.
            let halfway = |channel: usize| {
                f32::midpoint(beside[0][channel].into(), beside[1][channel].into())
            };
            let alpha = halfway(3) / 255.;
            let drawn = halfway(0) * alpha + 255. * (1. - alpha);
            assert!(drawn > 254., "{drawn} between {beside:?}");
        }
    }

    #[test]
    fn a_picture_with_too_many_pixels_is_refused_before_they_are_decoded() {
        const SIDE: u32 = 20_000;
        const CHECKSUM: u32 = 0xe370_4639;
        let mut png = png_of(&RgbaImage::new(1, 1));
        let header = png.windows(4).position(|tag| tag == b"IHDR").unwrap();
        for (offset, value) in [(4, SIDE), (8, SIDE), (17, CHECKSUM)] {
            png[header + offset..][..4].copy_from_slice(&value.to_be_bytes());
        }

        let refused = picture_thumbnail(&png, 240, 360).unwrap_err();

        assert!(
            matches!(
                refused,
                PictureError::Decode {
                    source: ImageError::Limits(_),
                    ..
                }
            ),
            "{refused:?}"
        );
    }
}
