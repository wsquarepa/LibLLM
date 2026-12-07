//! The app's own colours (ADR-0015), which the toolkit has no token for: a theme sets them under
//! `colors` with the `adamantine.` prefix, and each one it omits takes the default derived from
//! a toolkit colour of the theme shown.

use std::collections::BTreeMap;

use adamantine_app::theme_store::{APP_COLOURS, SPEAKER_COLOURS};
use gpui::{App, Global, Hsla};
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
    let key = SPEAKER_COLOURS[position % SPEAKER_COLOURS.len()];
    cx.try_global::<AppColours>()
        .and_then(|installed| installed.0.get(key).copied())
        .unwrap_or_else(|| default_colour(key)(&cx.theme().colors))
}

/// Where the app colour `key` takes its default from in the toolkit colours of the theme shown:
/// a toolkit hue, its lightness moved only as far as WCAG AA text contrast over the theme's
/// background needs (see [`legible_on`]).
///
/// # Panics
///
/// For a key that is not one of [`APP_COLOURS`]: every app colour needs a default.
pub(crate) fn default_colour(key: &str) -> fn(&ThemeColor) -> Hsla {
    match key {
        "adamantine.speaker.1" => |colours| legible_on(colours.blue, colours.background),
        "adamantine.speaker.2" => |colours| legible_on(colours.magenta, colours.background),
        "adamantine.speaker.3" => |colours| legible_on(colours.green, colours.background),
        "adamantine.speaker.4" => |colours| legible_on(colours.cyan, colours.background),
        "adamantine.speaker.5" => |colours| legible_on(colours.yellow, colours.background),
        "adamantine.speaker.6" => |colours| legible_on(colours.red, colours.background),
        "adamantine.speaker.7" => |colours| legible_on(colours.blue_light, colours.background),
        "adamantine.speaker.8" => |colours| legible_on(colours.magenta_light, colours.background),
        _ => panic!("App colour {key:?} has no default"),
    }
}

/// How many halvings the search for a legible lightness makes: 2^-16 of the lightness range.
const LIGHTNESS_STEPS: u32 = 16;

/// `colour` as text over `background` at WCAG AA contrast: unchanged when it reaches it already,
/// otherwise with its hue and saturation kept and its lightness moved toward black or white,
/// whichever stands further from `background`, just far enough to reach it. One of black and
/// white always reaches it, so the result always does.
fn legible_on(colour: Hsla, background: Hsla) -> Hsla {
    let at = |l: f32| Hsla { l, ..colour };
    let reaches = |l: f32| contrast_ratio(at(l).into(), background.into()) >= WCAG_AA_TEXT_CONTRAST;
    if reaches(colour.l) {
        return colour;
    }
    let black_contrast = contrast_ratio(at(0.0).into(), background.into());
    let white_contrast = contrast_ratio(at(1.0).into(), background.into());
    let (mut legible, mut illegible) = if black_contrast >= white_contrast {
        (0.0, colour.l)
    } else {
        (1.0, colour.l)
    };
    for _ in 0..LIGHTNESS_STEPS {
        let middle = (legible + illegible) / 2.0;
        if reaches(middle) {
            legible = middle;
        } else {
            illegible = middle;
        }
    }
    at(legible)
}

#[cfg(test)]
mod tests {
    use gpui::{Rgba, TestAppContext};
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
    fn every_app_colour_has_a_default() {
        let colours = ThemeColor::default();

        for &key in APP_COLOURS {
            default_colour(key)(&colours);
        }
    }
}
