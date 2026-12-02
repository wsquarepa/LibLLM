//! Configured light/dark themes and shared focus styling.

mod install;

use adamantine_core::config::ThemeMode;
use gpui::{App, Global, Pixels, Styled, Window, WindowAppearance, px};
use gpui_component::{ActiveTheme as _, ThemeMode as ToolkitThemeMode, ThemeRegistry};
use serde_json::{Map, Value};

pub use install::{BuiltTheme, ThemeError, build, install};

const LIGHT_THEME: BundledTheme = BundledTheme {
    file: "themes/light.json",
    json: include_str!("../../assets/themes/light.json"),
};
const DARK_THEME: BundledTheme = BundledTheme {
    file: "themes/dark.json",
    json: include_str!("../../assets/themes/dark.json"),
};

const COLORS_KEY: &str = "colors";

/// A built-in theme's file: a toolkit theme set holding that one theme.
struct BundledTheme {
    file: &'static str,
    json: &'static str,
}

/// The built-in Light and Dark, built once at startup.
struct BuiltInThemes {
    light: BuiltTheme,
    dark: BuiltTheme,
}

impl Global for BuiltInThemes {}

#[derive(Debug, thiserror::Error)]
pub(crate) enum BuiltInThemeError {
    #[error("the bundled theme {file} is not JSON")]
    Json {
        file: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("the bundled theme {file} is not a theme set holding exactly one theme")]
    NotOneTheme { file: &'static str },
    #[error("the toolkit's default colours for the bundled theme {file} do not serialize")]
    DefaultColors {
        file: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("the bundled theme {file} does not build")]
    Build {
        file: &'static str,
        #[source]
        source: ThemeError,
    },
}

pub(crate) mod type_scale {
    use gpui::{Pixels, px};

    pub(crate) const MESSAGE_BODY_SIZE: Pixels = px(15.);
    pub(crate) const THOUGHT_SIZE: Pixels = px(13.);
    pub(crate) const SECONDARY_SIZE: Pixels = px(12.);
    /// Card names, the explanatory text of the wizard and its detail panel, a Settings row's
    /// description and a docked banner's title.
    pub(crate) const SUPPORTING_SIZE: Pixels = px(13.);
    /// The line height of [`SUPPORTING_SIZE`] text set in fixed lines.
    pub(crate) const SUPPORTING_LINE_HEIGHT: Pixels = px(18.);
    /// The line height of `text_base` text set in fixed lines, such as a Settings row's title.
    pub(crate) const BASE_LINE_HEIGHT: Pixels = px(19.);
    /// Small labels that head a section: the uppercase ones of a dialog, and the one over the
    /// command drawer's list.
    pub(crate) const SECTION_LABEL_SIZE: Pixels = px(11.);
    /// A dialog's title, Settings' breadcrumb among them, and the name at the top of a detail
    /// panel.
    pub(crate) const HEADING_SIZE: Pixels = px(16.);
    pub(crate) const CONTEXT_STRIP_SIZE: Pixels = px(11.);
    /// The text of a small filled tag, like the category on a command drawer row.
    pub(crate) const BADGE_SIZE: Pixels = px(11.);
}

/// Builds the built-in Light and Dark for [`apply`]. Call once, after the toolkit is
/// initialised. Returns an error naming the bundled file that does not build.
pub(crate) fn load_built_ins(cx: &mut App) -> Result<(), BuiltInThemeError> {
    let light = built_in(&LIGHT_THEME, cx)?;
    let dark = built_in(&DARK_THEME, cx)?;
    cx.set_global(BuiltInThemes { light, dark });
    Ok(())
}

/// The built-in in `bundled`, over the toolkit's default colours for its mode. A built-in pins
/// those colours, because a colour left unset is derived from the theme's base colours and would
/// not match the toolkit's default look.
fn built_in(bundled: &BundledTheme, cx: &App) -> Result<BuiltTheme, BuiltInThemeError> {
    let file = bundled.file;
    let mut theme = bundled_theme_object(bundled)?;
    let mode =
        install::mode_of(&theme).map_err(|source| BuiltInThemeError::Build { file, source })?;
    let mut colors =
        serde_json::to_value(&ThemeRegistry::global(cx).default_themes()[&mode].colors)
            .map_err(|source| BuiltInThemeError::DefaultColors { file, source })?;
    if let Some(bundled_colors) = theme.remove(COLORS_KEY) {
        install::merge(&mut colors, bundled_colors);
    }
    theme.insert(COLORS_KEY.to_owned(), colors);
    build(&theme).map_err(|source| BuiltInThemeError::Build { file, source })
}

fn bundled_theme_object(bundled: &BundledTheme) -> Result<Map<String, Value>, BuiltInThemeError> {
    let file = bundled.file;
    let mut set: Value = serde_json::from_str(bundled.json)
        .map_err(|source| BuiltInThemeError::Json { file, source })?;
    match set.get_mut("themes").map(Value::take) {
        Some(Value::Array(themes)) => match <[Value; 1]>::try_from(themes) {
            Ok([Value::Object(theme)]) => Ok(theme),
            _ => Err(BuiltInThemeError::NotOneTheme { file }),
        },
        _ => Err(BuiltInThemeError::NotOneTheme { file }),
    }
}

/// The toolkit mode for `mode`. `System` follows `system`, the window's current appearance;
/// the vibrant macOS variants count as their plain light or dark counterpart.
fn resolve(mode: ThemeMode, system: WindowAppearance) -> ToolkitThemeMode {
    match mode {
        ThemeMode::System => system.into(),
        ThemeMode::Light => ToolkitThemeMode::Light,
        ThemeMode::Dark => ToolkitThemeMode::Dark,
    }
}

/// Installs the built-in for `mode`, reading the system appearance from `window`. Call after
/// [`crate::startup::init`].
pub fn apply(mode: ThemeMode, window: &Window, cx: &mut App) {
    let built_ins = cx.global::<BuiltInThemes>();
    let theme = match resolve(mode, window.appearance()) {
        ToolkitThemeMode::Light => built_ins.light.clone(),
        ToolkitThemeMode::Dark => built_ins.dark.clone(),
    };
    install(&theme, cx);
}

pub(crate) const FOCUS_RING_WIDTH: Pixels = px(2.);

/// Reserves an inset outline, using the active theme's ring colour when focused.
pub(crate) fn focus_ring<E: Styled>(element: E, focused: bool, cx: &App) -> E {
    element.border(FOCUS_RING_WIDTH).border_color(if focused {
        cx.theme().ring
    } else {
        gpui::transparent_black()
    })
}
