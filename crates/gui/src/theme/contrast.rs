//! WCAG 2 contrast between two opaque colours.

use gpui::Rgba;

/// WCAG 2's level AA minimum contrast for normal-size text.
pub(crate) const WCAG_AA_TEXT_CONTRAST: f64 = 4.5;

/// The contrast ratio of `foreground` over `background`, from 1 to 21. Alpha is ignored.
pub(crate) fn contrast_ratio(foreground: Rgba, background: Rgba) -> f64 {
    let foreground = relative_luminance(foreground);
    let background = relative_luminance(background);
    (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05)
}

fn relative_luminance(colour: Rgba) -> f64 {
    let [r, g, b] = [colour.r, colour.g, colour.b].map(|channel| {
        let channel = f64::from(channel);
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
