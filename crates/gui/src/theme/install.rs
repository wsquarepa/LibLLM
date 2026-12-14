//! Builds a toolkit theme from its theme JSON and makes it the window's theme. This is the one
//! place a theme is applied.
//!
//! The toolkit's `Theme::apply_config` falls short in two ways that this module makes up for. It
//! replaces the whole highlight theme whenever a theme has a `highlight` block, so [`build`]
//! merges the block over the toolkit default for the theme's mode instead. It changes fonts,
//! radii and shadow only when a theme sets them, so [`install`] starts each of those from the
//! toolkit default and what the window shows never depends on the theme shown before it.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Hsla};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{
    Theme, ThemeColor, ThemeConfig, ThemeConfigColors, ThemeMode, ThemeToken, try_parse_background,
    try_parse_color,
};
use serde_json::{Map, Value};

use super::app_colours::AppColours;
use super::contrast::{WCAG_AA_TEXT_CONTRAST, contrast_ratio};

const MODE_KEY: &str = "mode";
const NAME_KEY: &str = "name";
const HIGHLIGHT_KEY: &str = "highlight";
const COLORS_KEY: &str = "colors";
/// The settings that are not colours, which a custom theme takes from the built-in of its mode
/// wherever it omits them.
const INHERITED_KEYS: [&str; 8] = [
    "font.family",
    "font.size",
    "mono_font.family",
    "mono_font.size",
    "radius",
    "radius.lg",
    "window.radius",
    "shadow",
];

/// The toolkit colour keys read with the background grammar: a colour or a two-stop
/// `linear-gradient`. The toolkit reads every other colour key with the plain colour grammar and
/// drops a gradient there without a word. Copied from the `apply_background_color!` calls in
/// gpui-component 0.11's `theme/schema.rs`; a toolkit bump must check this list again.
const BACKGROUND_KEYS: [&str; 78] = [
    "background",
    "muted.background",
    "button.background",
    "button.hover.background",
    "button.active.background",
    "primary.background",
    "primary.hover.background",
    "primary.active.background",
    "button.primary.background",
    "button.primary.hover.background",
    "button.primary.active.background",
    "secondary.background",
    "secondary.hover.background",
    "secondary.active.background",
    "button.secondary.background",
    "button.secondary.hover.background",
    "button.secondary.active.background",
    "success.background",
    "success.hover.background",
    "success.active.background",
    "button.success.background",
    "button.success.hover.background",
    "button.success.active.background",
    "info.background",
    "info.hover.background",
    "info.active.background",
    "button.info.background",
    "button.info.hover.background",
    "button.info.active.background",
    "warning.background",
    "warning.hover.background",
    "warning.active.background",
    "button.warning.background",
    "button.warning.hover.background",
    "button.warning.active.background",
    "accent.background",
    "accordion.background",
    "group_box.background",
    "danger.background",
    "danger.active.background",
    "danger.hover.background",
    "button.danger.background",
    "button.danger.hover.background",
    "button.danger.active.background",
    "description_list.label.background",
    "drop_target.background",
    "list.background",
    "list.active.background",
    "list.even.background",
    "list.head.background",
    "list.hover.background",
    "popover.background",
    "progress.bar.background",
    "scrollbar.background",
    "scrollbar.thumb.background",
    "scrollbar.thumb.hover.background",
    "selection.background",
    "sidebar.background",
    "sidebar.accent.background",
    "sidebar.primary.background",
    "skeleton.background",
    "slider.background",
    "slider.thumb.background",
    "switch.background",
    "switch.thumb.background",
    "tab.background",
    "tab.active.background",
    "tab_bar.background",
    "tab_bar.segmented.background",
    "table.background",
    "table.active.background",
    "table.even.background",
    "table.head.background",
    "table.foot.background",
    "table.hover.background",
    "title_bar.background",
    "status_bar.background",
    "overlay",
];

#[derive(Debug, thiserror::Error)]
pub(crate) enum ThemeError {
    #[error("the theme has no `{MODE_KEY}`")]
    MissingMode,
    #[error("the theme's colour `{key}` is {value}, which is not a colour")]
    Colour { key: String, value: Value },
    #[error("the theme's `{key}` is {value}, which the toolkit theme schema rejects")]
    Setting {
        key: String,
        value: Value,
        #[source]
        source: serde_json::Error,
    },
    #[error("the theme does not match the toolkit theme schema")]
    Schema(#[source] serde_json::Error),
    #[error("the theme's `{key}` is {value}, expected an object")]
    NotAnObject { key: &'static str, value: Value },
    #[error("the toolkit's defaults do not serialize")]
    ToolkitDefaults(#[source] serde_json::Error),
    #[error("the file is not a theme set holding exactly one theme")]
    NotOneTheme(#[source] serde_json::Error),
    #[error("the theme has no `{NAME_KEY}`")]
    NoName,
}

/// A toolkit theme made by [`build`], ready for [`install`], with the app colours it sets.
#[derive(Clone, Debug)]
pub(super) struct BuiltTheme {
    config: Rc<ThemeConfig>,
    app: AppColours,
}

/// Builds the theme `theme` describes. `theme` is one entry of a toolkit theme set's `themes`
/// array. Its `highlight` block is merged key by key, down to each field of a syntax entry, over
/// the toolkit default highlight style for its mode, so a partial block overrides only the keys
/// it names. A `null` block, or a `null` at any key inside it, counts as absent. Colours it omits
/// stay unset, so the toolkit derives them, and [`legible_primary_foreground`] corrects the primary
/// button's text when it derives it unreadably.
///
/// Returns [`ThemeError::MissingMode`] when `theme` has no `mode`, [`ThemeError::Colour`] when a
/// colour the toolkit knows does not fit the toolkit's grammar for its key, or an app colour the
/// plain colour grammar, [`ThemeError::NotAnObject`] when
/// `highlight` is neither an object nor `null`, and [`ThemeError::Setting`] naming the key when a
/// value, an unknown mode among them, does not fit the toolkit theme schema
/// ([`ThemeError::Schema`] if no one key is at fault). Colour keys the toolkit does not know are
/// left as they are.
pub(super) fn build(theme: &Map<String, Value>) -> Result<BuiltTheme, ThemeError> {
    build_resolved(theme, theme)
}

pub(super) fn build_custom(
    raw: &Map<String, Value>,
    built_in: &Map<String, Value>,
) -> Result<BuiltTheme, ThemeError> {
    build_resolved(&inherit(raw, built_in), raw)
}

fn build_resolved(
    theme: &Map<String, Value>,
    raw: &Map<String, Value>,
) -> Result<BuiltTheme, ThemeError> {
    check_colours(theme)?;
    let app = AppColours::of(theme)?;
    let mut highlight = serde_json::to_value(&toolkit_highlight(mode_of(theme)?).style)
        .map_err(ThemeError::ToolkitDefaults)?;
    match theme.get(HIGHLIGHT_KEY) {
        None | Some(Value::Null) => {}
        Some(block @ Value::Object(_)) => merge(&mut highlight, block.clone()),
        Some(value) => {
            return Err(ThemeError::NotAnObject {
                key: HIGHLIGHT_KEY,
                value: value.clone(),
            });
        }
    }
    let mut resolved = theme.clone();
    resolved.insert(HIGHLIGHT_KEY.to_owned(), highlight);
    match serde_json::from_value::<ThemeConfig>(Value::Object(resolved.clone())) {
        Ok(mut config) => {
            legible_primary_foreground(&mut config);
            Ok(BuiltTheme {
                config: Rc::new(config),
                app,
            })
        }
        Err(source) => Err(setting_at_fault(&resolved, raw).unwrap_or(ThemeError::Schema(source))),
    }
}

/// Gives `primary.foreground`, when `config` leaves it unset and the toolkit's default falls
/// short of WCAG AA text contrast, the black or the white that reads best on the primary button,
/// normal, hovered and pressed, as drawn over the background. The toolkit derives it from the
/// theme's `foreground` but takes `primary` from its own default, which does not follow the
/// theme, so a theme that sets few colours can draw black on black. The colours derived from it
/// follow. A colour the theme sets is never changed.
fn legible_primary_foreground(config: &mut ThemeConfig) {
    if config.colors.primary_foreground.is_some() {
        return;
    }
    let derived = derived_colours(config);
    let fills = [
        derived.primary,
        derived.primary_hover,
        derived.primary_active,
    ]
    .map(|fill| derived.background.blend(fill));
    let worst = |text: Hsla| {
        fills
            .iter()
            .map(|fill| contrast_ratio(text.into(), (*fill).into()))
            .fold(f64::INFINITY, f64::min)
    };
    if worst(derived.primary_foreground) < WCAG_AA_TEXT_CONTRAST {
        let legible = if worst(gpui::white()) > worst(gpui::black()) {
            "#ffffff"
        } else {
            "#000000"
        };
        config.colors.primary_foreground = Some(legible.into());
    }
}

/// The colours the toolkit derives from `config`.
fn derived_colours(config: &ThemeConfig) -> ThemeColor {
    let mut only_colours = ThemeConfig::default();
    only_colours.mode = config.mode;
    only_colours.colors = config.colors.clone();
    let mut scratch = Theme::default();
    scratch.apply_config(&Rc::new(only_colours));
    scratch.colors
}

/// Checks each colour of `theme` the toolkit knows with [`check_colour`]. Colour keys the toolkit
/// does not know are left as they are.
fn check_colours(theme: &Map<String, Value>) -> Result<(), ThemeError> {
    let Some(Value::Object(colors)) = theme.get(COLORS_KEY) else {
        return Ok(());
    };
    let known = toolkit_colour_keys()?;
    colors
        .iter()
        .filter(|(key, _)| known.contains_key(*key))
        .try_for_each(|(key, value)| check_colour(key, value))
}

/// The toolkit's colour keys, taken from its serialized theme schema.
pub(crate) fn toolkit_colour_keys() -> Result<Map<String, Value>, ThemeError> {
    serde_json::to_value(ThemeConfigColors::default())
        .and_then(serde_json::from_value)
        .map_err(ThemeError::ToolkitDefaults)
}

/// Checks `value`, the colour under the toolkit colour key `key`, against the toolkit's grammar
/// for that key, which would otherwise turn a colour it cannot read into the default without a
/// word: the background grammar for [`BACKGROUND_KEYS`], the plain colour grammar for the rest.
/// A `null` colour counts as absent. Returns [`ThemeError::Colour`] naming `key` and `value`.
pub(super) fn check_colour(key: &str, value: &Value) -> Result<(), ThemeError> {
    let reads = match value {
        Value::Null => true,
        Value::String(colour) if BACKGROUND_KEYS.contains(&key) => {
            try_parse_background(colour).is_ok()
        }
        Value::String(colour) => try_parse_color(colour).is_ok(),
        _ => false,
    };
    if reads {
        Ok(())
    } else {
        Err(ThemeError::Colour {
            key: key.to_owned(),
            value: value.clone(),
        })
    }
}

/// The error naming the first key of `resolved` whose value alone, beside its mode, does not fit
/// the toolkit theme schema. A fault in the `highlight` block names the path inside it, such as
/// `highlight.syntax.keyword.color`, and the value there in `raw`, the theme as its file holds
/// it, wherever one entry of `raw`'s own block is at fault alone.
fn setting_at_fault(resolved: &Map<String, Value>, raw: &Map<String, Value>) -> Option<ThemeError> {
    let mode = resolved.get(MODE_KEY).cloned().unwrap_or(Value::Null);
    let rejects = |key: &str, value: &Value| {
        let mut alone = Map::new();
        alone.insert(MODE_KEY.to_owned(), mode.clone());
        alone.insert(key.to_owned(), value.clone());
        serde_json::from_value::<ThemeConfig>(Value::Object(alone)).err()
    };
    resolved.iter().find_map(|(key, value)| {
        let source = rejects(key, value)?;
        if key == HIGHLIGHT_KEY
            && let Ok(mode) = mode_of(resolved)
            && let Some(fault) = highlight_entry_at_fault(mode, raw.get(key), &rejects)
        {
            return Some(fault);
        }
        Some(ThemeError::Setting {
            key: key.clone(),
            value: raw.get(key).unwrap_or(value).clone(),
            source,
        })
    })
}

/// The error naming the first entry of `block`, a theme's own `highlight` block, that alone,
/// laid over the toolkit default highlight style for `mode` as [`build`] lays it, gives a block
/// `rejects` refuses. An entry is a value that is not an object, at any depth.
fn highlight_entry_at_fault(
    mode: ThemeMode,
    block: Option<&Value>,
    rejects: &dyn Fn(&str, &Value) -> Option<serde_json::Error>,
) -> Option<ThemeError> {
    let mut entries = Vec::new();
    entries_of(block?, &mut Vec::new(), &mut entries);
    let default = serde_json::to_value(&toolkit_highlight(mode).style).ok()?;
    entries.into_iter().find_map(|(path, value)| {
        let mut highlight = default.clone();
        merge(&mut highlight, nested(&path, value.clone()));
        let source = rejects(HIGHLIGHT_KEY, &highlight)?;
        Some(ThemeError::Setting {
            key: std::iter::once(HIGHLIGHT_KEY)
                .chain(path.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join("."),
            value,
            source,
        })
    })
}

/// Collects each entry of `value` that is not an object, at any depth, with the keys leading to
/// it from `value`, which `path` holds the start of.
fn entries_of(value: &Value, path: &mut Vec<String>, entries: &mut Vec<(Vec<String>, Value)>) {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                path.push(key.clone());
                entries_of(value, path, entries);
                path.pop();
            }
        }
        value => entries.push((path.clone(), value.clone())),
    }
}

/// `value` under the keys of `path`, each an object of one key inside the last.
fn nested(path: &[String], value: Value) -> Value {
    path.iter().rev().fold(value, |inner, key| {
        Value::Object(Map::from_iter([(key.clone(), inner)]))
    })
}

impl BuiltTheme {
    pub(super) fn swatches(&self) -> [ThemeToken; 4] {
        let mut preview = Theme::default();
        preview.apply_config(&self.config);
        let tokens = preview.tokens;
        [
            tokens.background,
            tokens.foreground,
            tokens.primary,
            tokens.accent,
        ]
    }
}

/// Makes `theme` the active theme, with its app colours, and refreshes every window.
pub(super) fn install(theme: &BuiltTheme, cx: &mut App) {
    Theme::update(cx, |active| {
        // `apply_config` writes these only when the theme sets them, so each starts from the
        // toolkit default rather than from the theme shown before. They are the settings of
        // gpui-component 0.11's `Theme::apply_config` that are not colours, pinned to that
        // release (ADR-0006); re-check this list against its `theme/schema.rs` on any bump.
        let toolkit = Theme::default();
        active.font_family = toolkit.font_family;
        active.font_size = toolkit.font_size;
        active.mono_font_family = toolkit.mono_font_family;
        active.mono_font_size = toolkit.mono_font_size;
        active.radius = toolkit.radius;
        active.radius_lg = toolkit.radius_lg;
        active.window_radius = toolkit.window_radius;
        active.shadow = toolkit.shadow;
        active.apply_config(&theme.config);
    });
    cx.set_global(theme.app.clone());
}

/// `theme` with what it inherits from `built_in`, the built-in of its mode: each setting that is
/// not a colour wherever `theme` omits it or sets it to `null`, and a `highlight` block that is
/// `built_in`'s with `theme`'s merged over it as [`merge`] does. Colours are never inherited, so
/// those `theme` omits stay unset and the toolkit derives them from `theme`'s own base colours.
fn inherit(theme: &Map<String, Value>, built_in: &Map<String, Value>) -> Map<String, Value> {
    let mut resolved = theme.clone();
    for key in INHERITED_KEYS {
        let omitted = resolved.get(key).is_none_or(Value::is_null);
        if let Some(value) = built_in.get(key).filter(|_| omitted) {
            resolved.insert(key.to_owned(), value.clone());
        }
    }
    let mut highlight = built_in.get(HIGHLIGHT_KEY).cloned().unwrap_or(Value::Null);
    if let Some(own) = theme.get(HIGHLIGHT_KEY) {
        merge(&mut highlight, own.clone());
    }
    resolved.insert(HIGHLIGHT_KEY.to_owned(), highlight);
    resolved
}

/// The light or dark mode `theme` declares. Returns the errors [`build`] documents for a missing
/// or unknown mode.
pub(super) fn mode_of(theme: &Map<String, Value>) -> Result<ThemeMode, ThemeError> {
    let mode = theme.get(MODE_KEY).ok_or(ThemeError::MissingMode)?;
    serde_json::from_value(mode.clone()).map_err(|source| ThemeError::Setting {
        key: MODE_KEY.to_owned(),
        value: mode.clone(),
        source,
    })
}

fn toolkit_highlight(mode: ThemeMode) -> Arc<HighlightTheme> {
    match mode {
        ThemeMode::Light => HighlightTheme::default_light(),
        ThemeMode::Dark => HighlightTheme::default_dark(),
    }
}

/// Lays `overrides` over `base`: objects merge key by key at every depth, a `null` leaves `base`
/// as it is there, and any other value replaces what `base` holds there.
pub(super) fn merge(base: &mut Value, overrides: Value) {
    match (base, overrides) {
        (_, Value::Null) => {}
        (Value::Object(base), Value::Object(overrides)) => {
            for (key, value) in overrides {
                merge(base.entry(key).or_insert(Value::Null), value);
            }
        }
        (base, value) => *base = value,
    }
}

#[cfg(test)]
mod tests {
    use gpui::Hsla;
    use gpui_component::{Theme, ThemeColor, ThemeConfig};
    use serde_json::{Value, json};

    use super::super::contrast::{WCAG_AA_TEXT_CONTRAST, contrast_ratio};
    use super::{BuiltTheme, build};

    fn theme_object(theme: &Value) -> serde_json::Map<String, Value> {
        let Value::Object(theme) = theme else {
            panic!("a theme is an object");
        };
        theme.clone()
    }

    fn built(theme: &Value) -> BuiltTheme {
        build(&theme_object(theme)).expect("the theme builds")
    }

    fn colours_of(config: &ThemeConfig) -> ThemeColor {
        let mut scratch = Theme::default();
        scratch.apply_config(&std::rc::Rc::new(config.clone()));
        scratch.colors
    }

    /// The colour as drawn: over the window's background when it is translucent.
    fn drawn(colours: &ThemeColor, colour: Hsla) -> Hsla {
        colours.background.blend(colour)
    }

    /// The primary button's text and the colours it is drawn over, normal, hovered and pressed.
    fn primary_button_ratios(colours: &ThemeColor) -> [f64; 3] {
        [
            colours.primary,
            colours.primary_hover,
            colours.primary_active,
        ]
        .map(|fill| {
            contrast_ratio(
                colours.primary_foreground.into(),
                drawn(colours, fill).into(),
            )
        })
    }

    #[test]
    fn the_primary_button_of_a_theme_that_sets_few_colours_reads_in_both_modes() {
        for (mode, background, foreground) in [
            ("light", "#fdf6e3", "#333333"),
            ("dark", "#101010", "#eeeeee"),
        ] {
            let themes = [
                json!({"mode": mode}),
                json!({"mode": mode, "colors": {"background": background, "foreground": foreground}}),
            ];
            for theme in themes {
                let ratios = primary_button_ratios(&colours_of(&built(&theme).config));
                assert!(
                    ratios.iter().all(|ratio| *ratio >= WCAG_AA_TEXT_CONTRAST),
                    "{theme}: normal, hovered and pressed read {ratios:?}"
                );
            }
        }
    }

    #[test]
    fn a_colour_the_theme_sets_is_never_changed() {
        let theme = built(&json!({
            "mode": "light",
            "colors": {"primary.foreground": "#222222", "primary.background": "#171717"},
        }));
        assert_eq!(
            theme.config.colors.primary_foreground.as_deref(),
            Some("#222222")
        );
    }

    #[test]
    fn a_theme_that_sets_one_colour_keeps_every_other_colour_as_the_toolkit_derives_it() {
        let themes = [
            json!({"mode": "light", "colors": {"accent.background": "#0000001a"}}),
            json!({"mode": "light", "colors": {"secondary.background": "#333333"}}),
            json!({"mode": "light", "colors": {"tab.background": "#00000000"}}),
        ];
        let colours = |config: &ThemeConfig| {
            let Value::Object(colours) =
                serde_json::to_value(&config.colors).expect("the colours serialize")
            else {
                panic!("colours are an object");
            };
            colours
        };
        for theme in themes {
            let corrected = colours(&built(&theme).config);
            let derived = colours(
                &serde_json::from_value::<ThemeConfig>(theme.clone())
                    .expect("the toolkit reads the theme"),
            );
            let changed: Vec<_> = corrected
                .iter()
                .filter(|(key, colour)| derived[*key] != **colour && *key != "primary.foreground")
                .collect();
            assert!(changed.is_empty(), "{theme} changed {changed:?}");
        }
    }
}
