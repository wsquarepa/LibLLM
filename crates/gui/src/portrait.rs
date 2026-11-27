//! Shared portraits for characters and personas.

use std::sync::Arc;

use gpui::{
    Div, Image, ObjectFit, ParentElement, Pixels, Rgba, Styled, StyledImage, div, img, rgb,
};
use gpui_component::StyledExt as _;

const MONOGRAM_COLORS: [u32; 8] = [
    0x5a345e, 0x214d4a, 0x794228, 0x32466d, 0x67354c, 0x4d5130, 0x4d3f70, 0x2d4b65,
];

/// Draws a 2:3 portrait at the requested width. Pictures use a centered cover crop, and missing
/// pictures use initials and a background color derived from the display name.
///
/// Construct the image once from the stored PNG bytes with [`Image::from_bytes`] and reuse its
/// shared handle across renders so GPUI can reuse the decoded asset.
pub fn portrait(name: &str, picture: Option<Arc<Image>>, width: Pixels) -> Div {
    let tile = div()
        .w(width)
        .h(width * 1.5)
        .flex_shrink_0()
        .overflow_hidden();
    match picture {
        Some(picture) => tile.child(img(picture).size_full().object_fit(ObjectFit::Cover)),
        None => tile
            .flex()
            .items_center()
            .justify_center()
            .bg(monogram_color(name))
            .text_color(rgb(0xffffff))
            .text_size(width * 0.45)
            .font_medium()
            .child(monogram(name)),
    }
}

fn monogram(name: &str) -> String {
    let initials: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|ch| ch.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    if initials.is_empty() {
        "?".to_owned()
    } else {
        initials
    }
}

fn monogram_color(name: &str) -> Rgba {
    let hash = blake3::hash(name.as_bytes());
    rgb(MONOGRAM_COLORS[usize::from(hash.as_bytes()[0]) % MONOGRAM_COLORS.len()])
}

#[cfg(test)]
mod tests {
    use super::monogram_color;

    #[test]
    fn portrait_monogram_color_is_determined_by_the_name() {
        let ada = String::from("Ada Lovelace");
        let ada_color = monogram_color("Ada Lovelace");
        assert_eq!(monogram_color(&ada), ada_color);
        assert!(
            [
                "Charles Babbage",
                "Emmy Noether",
                "Grace Hopper",
                "Katherine Johnson"
            ]
            .into_iter()
            .any(|name| monogram_color(name) != ada_color)
        );
        assert_eq!(monogram_color(&ada), ada_color);
    }
}
