//! The app's own colours (ADR-0015), which the toolkit has no token for: a theme sets them under
//! `colors` with the `adamantine.` prefix, and each one it omits takes the default derived from
//! a toolkit colour of the theme shown.

use std::collections::BTreeMap;

use adamantine_app::theme_store::{APP_COLOURS, SEARCH_HIT_COLOUR, SPEAKER_COLOURS};
use gpui::{App, Global, Hsla, Rgba};
use gpui_component::{ActiveTheme as _, ThemeColor, try_parse_color};
use serde_json::{Map, Value};

use super::contrast::{WCAG_AA_TEXT_CONTRAST, contrast_ratio};
use super::install::ThemeError;

const COLORS_KEY: &str = "colors";

/// The app colours a theme sets itself, by key. The installed theme's are a global.
#[derive(Clone, Debug, Default)]
pub(crate) struct AppColours(BTreeMap<&'static str, Hsla>);

impl Global for AppColours {}

impl AppColours {
    /// The app colours `theme`, a theme object, sets. A `null` colour counts as absent. Returns
    /// [`ThemeError::Colour`] naming the key and value of a colour that does not fit the
    /// toolkit's plain colour grammar.
    pub(super) fn of(theme: &Map<String, Value>) -> Result<Self, ThemeError> {
        let Some(Value::Object(colors)) = theme.get(COLORS_KEY) else {
            return Ok(Self::default());
        };
        let mut set = BTreeMap::new();
        for &key in APP_COLOURS {
            match colors.get(key) {
                None | Some(Value::Null) => {}
                Some(value) => {
                    let colour = value
                        .as_str()
                        .and_then(|colour| try_parse_color(colour).ok())
                        .ok_or_else(|| ThemeError::Colour {
                            key: key.to_owned(),
                            value: value.clone(),
                        })?;
                    set.insert(key, colour);
                }
            }
        }
        Ok(Self(set))
    }
}

/// The colour of a speaker's name for the member at `position` in a group's cast, counting from
/// 0, in the installed theme.
pub(crate) fn speaker_colour(position: usize, cx: &App) -> Hsla {
    // A cast holds at most eight members; one stored beyond that reuses the palette from the top.
    let slot = position % SPEAKER_COLOURS.len();
    app_colour(SPEAKER_COLOURS[slot], SPEAKER_DEFAULTS[slot], cx)
}

/// What the matched pieces of a message search hit's snippet are drawn on, in the installed
/// theme.
pub(crate) fn search_hit_colour(cx: &App) -> Hsla {
    app_colour(SEARCH_HIT_COLOUR, SEARCH_HIT_DEFAULT, cx)
}

/// The app colour `key` as the installed theme sets it, or else its `default`.
fn app_colour(key: &str, default: DefaultColour, cx: &App) -> Hsla {
    cx.try_global::<AppColours>()
        .and_then(|installed| installed.0.get(key).copied())
        .unwrap_or_else(|| default(&cx.theme().colors))
}

/// Where an app colour takes its default from in the toolkit colours of the theme shown.
pub(crate) type DefaultColour = fn(&ThemeColor) -> Hsla;

/// The default of each speaker colour, in [`SPEAKER_COLOURS`] order: a toolkit hue, its
/// lightness moved only as far as WCAG AA text contrast over the theme's background needs (see
/// [`contrasting`]).
const SPEAKER_DEFAULTS: [DefaultColour; SPEAKER_COLOURS.len()] = [
    |colours| contrasting(colours.blue, colours.background),
    |colours| contrasting(colours.magenta, colours.background),
    |colours| contrasting(colours.green, colours.background),
    |colours| contrasting(colours.cyan, colours.background),
    |colours| contrasting(colours.yellow, colours.background),
    |colours| contrasting(colours.red, colours.background),
    |colours| contrasting(colours.blue_light, colours.background),
    |colours| contrasting(colours.magenta_light, colours.background),
];

/// The default of [`SEARCH_HIT_COLOUR`]: the toolkit's yellow, a highlighter pen's hue, its
/// lightness moved only as far as WCAG AA text contrast with `foreground`, the colour matched
/// text is drawn in, needs (see [`contrasting`]). The bundled Light's foreground reads on the
/// yellow as it is; Dark's needs it darkened to a deep gold.
const SEARCH_HIT_DEFAULT: DefaultColour = |colours| contrasting(colours.yellow, colours.foreground);

/// Every app colour's key with where it takes its default from, in [`APP_COLOURS`] order.
pub(crate) fn app_colour_defaults() -> impl Iterator<Item = (&'static str, DefaultColour)> {
    SPEAKER_COLOURS
        .into_iter()
        .zip(SPEAKER_DEFAULTS)
        .chain([(SEARCH_HIT_COLOUR, SEARCH_HIT_DEFAULT)])
}

/// How many halvings the search for a legible lightness makes: 2^-16 of the lightness range.
const LIGHTNESS_STEPS: u32 = 16;

/// `colour` at WCAG AA text contrast with `other`, either one the text and the other what it is
/// drawn on: unchanged when it reaches it already, otherwise with its hue and saturation kept
/// and its lightness moved toward black or white, whichever stands further from `other`, just
/// far enough to reach it. One of black and white always reaches it, so the result always does.
/// A moved colour lies on the 8-bit levels the window draws (see [`on_drawn_levels`]), so the
/// colour measured is the colour shown.
fn contrasting(colour: Hsla, other: Hsla) -> Hsla {
    let reaches =
        |candidate: Hsla| contrast_ratio(candidate.into(), other.into()) >= WCAG_AA_TEXT_CONTRAST;
    if reaches(colour) {
        return colour;
    }
    let lightness = |l: f32| Hsla { l, ..colour };
    let black_contrast = contrast_ratio(lightness(0.0).into(), other.into());
    let white_contrast = contrast_ratio(lightness(1.0).into(), other.into());
    let toward = if white_contrast > black_contrast {
        Toward::White
    } else {
        Toward::Black
    };
    let at = |l: f32| on_drawn_levels(lightness(l), toward);
    let end = match toward {
        Toward::White => 1.0,
        Toward::Black => 0.0,
    };
    let (mut legible, mut illegible) = (end, colour.l);
    for _ in 0..LIGHTNESS_STEPS {
        let middle = (legible + illegible) / 2.0;
        if reaches(at(middle)) {
            legible = middle;
        } else {
            illegible = middle;
        }
    }
    at(legible)
}

/// The levels of each channel the window's 8-bit surface draws, the top one full intensity.
const DRAWN_LEVELS: f32 = 255.0;

/// Which end of the lightness range a colour moves toward.
#[derive(Clone, Copy)]
enum Toward {
    Black,
    White,
}

/// `colour` with each channel on one of the window's 8-bit levels, the next one `toward` that
/// end. A colour between levels is drawn at the nearest, which can fall on the illegible side
/// of a threshold it was measured to reach; moving toward the legible side only ever adds
/// contrast.
fn on_drawn_levels(colour: Hsla, toward: Toward) -> Hsla {
    let rgba = Rgba::from(colour);
    let snap = |channel: f32| {
        let level = channel * DRAWN_LEVELS;
        let level = match toward {
            Toward::White => level.ceil(),
            Toward::Black => level.floor(),
        };
        level.clamp(0.0, DRAWN_LEVELS) / DRAWN_LEVELS
    };
    Rgba {
        r: snap(rgba.r),
        g: snap(rgba.g),
        b: snap(rgba.b),
        a: rgba.a,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, rgb};
    use serde_json::json;

    use super::super::install::{build, install};
    use super::super::{BuiltInThemes, Mode, load_built_ins};
    use super::*;

    #[gpui::test]
    fn every_default_speaker_colour_is_legible_on_the_built_in_themes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::theme::init(cx);
            load_built_ins(cx).expect("the bundled themes build");

            let mut failures = Vec::new();
            for mode in [Mode::Light, Mode::Dark] {
                let built = cx.global::<BuiltInThemes>().get(mode).built.clone();
                install(&built, cx);
                let background = Rgba::from(cx.theme().colors.background);
                for position in 0..SPEAKER_COLOURS.len() {
                    let ratio = contrast_ratio(speaker_colour(position, cx).into(), background);
                    if ratio < WCAG_AA_TEXT_CONTRAST {
                        failures.push(format!("{mode:?} slot {}: {ratio:.2}:1", position + 1));
                    }
                }
            }
            assert!(failures.is_empty(), "{failures:?}");
        });
    }

    #[gpui::test]
    fn a_speaker_colour_a_theme_sets_is_shown_as_set(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::theme::init(cx);
            let theme = json!({
                "name": "Pale",
                "mode": "light",
                "colors": { "background": "#ffffff", "adamantine.speaker.1": "#ffff00" }
            });
            let Value::Object(theme) = theme else {
                unreachable!("the theme is an object")
            };
            install(&build(&theme).expect("the theme builds"), cx);

            assert_eq!(
                speaker_colour(0, cx),
                try_parse_color("#ffff00").expect("a colour")
            );
        });
    }

    #[test]
    fn a_colour_moved_to_contrast_lands_on_the_8_bit_levels_the_window_draws() {
        let grey = Hsla::from(rgb(0x737373));
        let moved = Rgba::from(contrasting(Hsla::from(rgb(0xca8a04)), grey));

        let levels = [moved.r, moved.g, moved.b].map(|channel| f64::from(channel) * 255.0);
        for level in levels {
            assert!((level - level.round()).abs() < 1e-3, "{levels:?}");
        }
        let drawn = levels.map(|level| (level.round() / 255.0) as f32);
        let drawn = Rgba {
            r: drawn[0],
            g: drawn[1],
            b: drawn[2],
            a: 1.0,
        };
        assert!(contrast_ratio(drawn, grey.into()) >= WCAG_AA_TEXT_CONTRAST);
    }

    #[test]
    fn every_app_colour_has_a_default() {
        let keys: Vec<&str> = app_colour_defaults().map(|(key, _)| key).collect();

        assert_eq!(keys, APP_COLOURS);
    }
}
