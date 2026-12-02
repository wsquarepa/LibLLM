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

use gpui::App;
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{Theme, ThemeConfig, ThemeMode};
use serde_json::{Map, Value};

const MODE_KEY: &str = "mode";
const HIGHLIGHT_KEY: &str = "highlight";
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

#[derive(Debug, thiserror::Error)]
pub(crate) enum ThemeError {
    #[error("the theme has no `{MODE_KEY}`")]
    MissingMode,
    #[error("the theme does not match the toolkit theme schema")]
    Schema(#[source] serde_json::Error),
    #[error("the theme's `{key}` is not an object")]
    NotAnObject { key: &'static str },
    #[error("the toolkit's default highlight style does not serialize")]
    DefaultHighlight(#[source] serde_json::Error),
}

/// A toolkit theme made by [`build`], ready for [`install`].
#[derive(Clone, Debug)]
pub(super) struct BuiltTheme(Rc<ThemeConfig>);

/// Builds the theme `theme` describes. `theme` is one entry of a toolkit theme set's `themes`
/// array. Its `highlight` block is merged key by key, down to each field of a syntax entry, over
/// the toolkit default highlight style for its mode, so a partial block overrides only the keys
/// it names. A `null` block, or a `null` at any key inside it, counts as absent. Colours it omits
/// stay unset, so the toolkit derives them.
///
/// Returns [`ThemeError::MissingMode`] when `theme` has no `mode`,
/// [`ThemeError::NotAnObject`] when `highlight` is neither an object nor `null`, and
/// [`ThemeError::Schema`] when a value, an unknown mode among them, does not fit the toolkit theme
/// schema.
pub(super) fn build(theme: &Map<String, Value>) -> Result<BuiltTheme, ThemeError> {
    let mut highlight = serde_json::to_value(&toolkit_highlight(mode_of(theme)?).style)
        .map_err(ThemeError::DefaultHighlight)?;
    match theme.get(HIGHLIGHT_KEY) {
        None | Some(Value::Null) => {}
        Some(block @ Value::Object(_)) => merge(&mut highlight, block.clone()),
        Some(_) => return Err(ThemeError::NotAnObject { key: HIGHLIGHT_KEY }),
    }
    let mut resolved = theme.clone();
    resolved.insert(HIGHLIGHT_KEY.to_owned(), highlight);
    let config = serde_json::from_value(Value::Object(resolved)).map_err(ThemeError::Schema)?;
    Ok(BuiltTheme(Rc::new(config)))
}

/// Makes `theme` the active theme and refreshes every window.
pub(super) fn install(theme: &BuiltTheme, cx: &mut App) {
    Theme::update(cx, |active| {
        // `apply_config` writes these only when the theme sets them, so each starts from the
        // toolkit default rather than from the theme shown before.
        let toolkit = Theme::default();
        active.font_family = toolkit.font_family;
        active.font_size = toolkit.font_size;
        active.mono_font_family = toolkit.mono_font_family;
        active.mono_font_size = toolkit.mono_font_size;
        active.radius = toolkit.radius;
        active.radius_lg = toolkit.radius_lg;
        active.window_radius = toolkit.window_radius;
        active.shadow = toolkit.shadow;
        active.apply_config(&theme.0);
    });
}

/// `theme` with what it inherits from `built_in`, the built-in of its mode: each setting that is
/// not a colour wherever `theme` omits it or sets it to `null`, and a `highlight` block that is
/// `built_in`'s with `theme`'s merged over it as [`merge`] does. Colours are never inherited, so
/// those `theme` omits stay unset and the toolkit derives them from `theme`'s own base colours.
pub(super) fn inherit(
    theme: &Map<String, Value>,
    built_in: &Map<String, Value>,
) -> Map<String, Value> {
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
    serde_json::from_value(mode.clone()).map_err(ThemeError::Schema)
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
