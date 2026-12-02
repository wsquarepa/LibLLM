//! Configured light/dark themes and shared focus styling.

mod install;

use adamantine_app::theme_store::{Mode, ThemeStore, same_theme_name};
use adamantine_core::config::{AppearanceConfig, ThemeMode};
use adamantine_core::text::error_chain;
use gpui::{App, Global, Pixels, Styled, Window, WindowAppearance, px};
use gpui_component::{ActiveTheme as _, ThemeMode as ToolkitThemeMode, ThemeRegistry};
use serde_json::{Map, Value};

use install::{BuiltTheme, ThemeError, build, install};

const LIGHT_THEME: BundledTheme = BundledTheme {
    file: "themes/light.json",
    json: include_str!("../../assets/themes/light.json"),
};
const DARK_THEME: BundledTheme = BundledTheme {
    file: "themes/dark.json",
    json: include_str!("../../assets/themes/dark.json"),
};

const COLORS_KEY: &str = "colors";
const NAME_KEY: &str = "name";

/// A built-in theme's file: a toolkit theme set holding that one theme.
struct BundledTheme {
    file: &'static str,
    json: &'static str,
}

/// A built-in theme: its theme object, which custom themes of its mode inherit from, and the
/// theme built from it.
struct BuiltIn {
    name: String,
    theme: Map<String, Value>,
    built: BuiltTheme,
}

/// The built-in Light and Dark, built once at startup.
struct BuiltInThemes {
    light: BuiltIn,
    dark: BuiltIn,
}

impl BuiltInThemes {
    fn get(&self, mode: Mode) -> &BuiltIn {
        match mode {
            Mode::Light => &self.light,
            Mode::Dark => &self.dark,
        }
    }
}

impl Global for BuiltInThemes {}

/// A custom theme that builds, ready to install.
struct CustomTheme {
    name: String,
    mode: Mode,
    built: BuiltTheme,
}

/// The custom themes of the themes folder that build, as [`load_custom`] last read them.
#[derive(Default)]
pub(crate) struct CustomThemes(Vec<CustomTheme>);

impl CustomThemes {
    /// The names a select of `mode`'s theme lists: the built-in of `mode` first, then the custom
    /// themes of `mode` in name order.
    pub(crate) fn names(&self, mode: Mode, cx: &App) -> Vec<String> {
        let built_in = cx.global::<BuiltInThemes>().get(mode).name.clone();
        std::iter::once(built_in)
            .chain(
                self.0
                    .iter()
                    .filter(|theme| theme.mode == mode)
                    .map(|theme| theme.name.clone()),
            )
            .collect()
    }

    /// The theme to show in `mode` when the config names `name` for it: the built-in of `mode`
    /// when `name` is that built-in's name, or names no custom theme of `mode`.
    fn resolve(&self, mode: Mode, name: &str, cx: &App) -> BuiltTheme {
        let built_in = cx.global::<BuiltInThemes>().get(mode);
        if same_theme_name(&built_in.name, name) {
            return built_in.built.clone();
        }
        self.0
            .iter()
            .find(|theme| theme.mode == mode && same_theme_name(&theme.name, name))
            .map_or_else(|| built_in.built.clone(), |theme| theme.built.clone())
    }
}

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
    #[error("the bundled theme {file} has no name")]
    NoName { file: &'static str },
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
fn built_in(bundled: &BundledTheme, cx: &App) -> Result<BuiltIn, BuiltInThemeError> {
    let file = bundled.file;
    let mut theme = bundled_theme_object(bundled)?;
    let name = match theme.get(NAME_KEY) {
        Some(Value::String(name)) => name.clone(),
        _ => return Err(BuiltInThemeError::NoName { file }),
    };
    let mode =
        install::mode_of(&theme).map_err(|source| BuiltInThemeError::Build { file, source })?;
    let mut colors =
        serde_json::to_value(&ThemeRegistry::global(cx).default_themes()[&mode].colors)
            .map_err(|source| BuiltInThemeError::DefaultColors { file, source })?;
    if let Some(bundled_colors) = theme.remove(COLORS_KEY) {
        install::merge(&mut colors, bundled_colors);
    }
    theme.insert(COLORS_KEY.to_owned(), colors);
    let built = build(&theme).map_err(|source| BuiltInThemeError::Build { file, source })?;
    Ok(BuiltIn { name, theme, built })
}

/// Reads the themes folder of `store` and builds each custom theme over what it inherits from
/// the built-in of its mode. A folder that cannot be listed, a file that is not a theme and a
/// theme that does not build are logged and left out.
pub(crate) fn load_custom(store: &ThemeStore, cx: &App) -> CustomThemes {
    let listing = match store.list() {
        Ok(listing) => listing,
        Err(error) => {
            tracing::warn!(path = %error.path.display(), error = %error_chain(&error), "theme.list");
            return CustomThemes::default();
        }
    };
    for error in &listing.unreadable {
        tracing::warn!(error = %error_chain(error), "theme.read");
    }
    let built_ins = cx.global::<BuiltInThemes>();
    let themes = listing
        .themes
        .into_iter()
        .filter_map(|stored| {
            let resolved = install::inherit(&stored.theme, &built_ins.get(stored.mode).theme);
            match build(&resolved) {
                Ok(built) => Some(CustomTheme {
                    name: stored.name,
                    mode: stored.mode,
                    built,
                }),
                Err(error) => {
                    tracing::warn!(
                        path = %stored.path.display(),
                        error = %error_chain(&error),
                        "theme.build"
                    );
                    None
                }
            }
        })
        .collect();
    CustomThemes(themes)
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

/// Installs the theme `appearance` names for the mode it applies, reading the system appearance
/// from `window` under System. A name that is no theme of that mode in `custom` shows the
/// built-in of the mode. Call after [`crate::startup::init`].
pub(crate) fn apply(
    appearance: &AppearanceConfig,
    custom: &CustomThemes,
    window: &Window,
    cx: &mut App,
) {
    let theme = match resolve(appearance.theme_mode, window.appearance()) {
        ToolkitThemeMode::Light => custom.resolve(Mode::Light, &appearance.light_theme, cx),
        ToolkitThemeMode::Dark => custom.resolve(Mode::Dark, &appearance.dark_theme, cx),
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
