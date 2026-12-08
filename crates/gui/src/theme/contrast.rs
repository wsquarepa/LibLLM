//! WCAG 2 contrast between two opaque colours.

use gpui::Rgba;

/// WCAG 2's level AA minimum contrast for normal-size text.
pub const WCAG_AA_TEXT_CONTRAST: f64 = 4.5;

/// The levels of each channel the window's 8-bit surface shows, the top one full intensity.
const DISPLAYED_LEVELS: f64 = 255.0;

/// The contrast ratio of `foreground` over `background` as the window shows them, each channel
/// rounded to its nearest 8-bit level, from 1 to 21. Alpha is ignored. Measuring the unrounded
/// channels would pass a colour found right at a threshold that the screen shows just under it.
pub fn contrast_ratio(foreground: Rgba, background: Rgba) -> f64 {
    let foreground = relative_luminance(foreground);
    let background = relative_luminance(background);
    (foreground.max(background) + 0.05) / (foreground.min(background) + 0.05)
}

fn relative_luminance(colour: Rgba) -> f64 {
    let [r, g, b] = [colour.r, colour.g, colour.b].map(|channel| {
        let channel = (f64::from(channel) * DISPLAYED_LEVELS).round() / DISPLAYED_LEVELS;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use gpui::rgb;

    use super::*;

    #[test]
    fn contrast_is_measured_on_the_8_bit_levels_the_window_shows() {
        let grey: Rgba = rgb(0x737373);
        let shown_as_fef8eb = Rgba {
            r: 254.4 / 255.0,
            g: 248.4 / 255.0,
            b: 235.4 / 255.0,
            a: 1.0,
        };

        let ratio = contrast_ratio(grey, shown_as_fef8eb);

        // #737373 on #fef8eb, from WCAG 2's formula worked by hand.
        assert!((ratio - 4.4799).abs() < 0.0001, "{ratio}");
    }
}
