//! The app's own colours (ADR-0015), which the toolkit has no token for: a theme sets them under
//! `colors` with the `adamantine.` prefix, and each one it omits takes the default derived from
//! a toolkit colour of the theme shown.

use std::collections::BTreeMap;

use adamantine_app::theme_store::{APP_COLOURS, SPEAKER_COLOURS};
use gpui::{App, Global, Hsla};
use gpui_component::{ActiveTheme as _, ThemeColor, try_parse_color};
use serde_json::{Map, Value};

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

/// Where the app colour `key` takes its default from in the toolkit colours of the theme shown.
///
/// # Panics
///
/// For a key that is not one of [`APP_COLOURS`]: every app colour needs a default.
pub(crate) fn default_colour(key: &str) -> fn(&ThemeColor) -> Hsla {
    match key {
        "adamantine.speaker.1" => |colours| colours.blue,
        "adamantine.speaker.2" => |colours| colours.magenta,
        "adamantine.speaker.3" => |colours| colours.green,
        "adamantine.speaker.4" => |colours| colours.cyan,
        "adamantine.speaker.5" => |colours| colours.yellow,
        "adamantine.speaker.6" => |colours| colours.red,
        "adamantine.speaker.7" => |colours| colours.blue_light,
        "adamantine.speaker.8" => |colours| colours.magenta_light,
        _ => panic!("App colour {key:?} has no default"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_app_colour_has_a_default() {
        let colours = ThemeColor::default();

        for &key in APP_COLOURS {
            default_colour(key)(&colours);
        }
    }
}
