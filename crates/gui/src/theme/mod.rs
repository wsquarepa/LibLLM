//! The configured theme and shared focus styling.

pub(crate) mod app_colours;
mod install;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::theme_store::{
    self, Mode, ThemeFileError, ThemeListing, ThemeStoreError, same_theme_name,
};
use adamantine_core::config::{AppearanceConfig, ThemeChoice};
use adamantine_core::text::error_chain;
use gpui::{App, Global, Pixels, Styled, Window, px};
use gpui_component::{ActiveTheme as _, ThemeMode as ToolkitThemeMode, ThemeRegistry, ThemeToken};
use serde_json::{Map, Value};

pub(crate) use install::toolkit_colour_keys;
use install::{BuiltTheme, ThemeError, build, build_custom, install};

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
    theme: Rc<Map<String, Value>>,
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
    path: PathBuf,
    /// The theme object as its file holds it.
    theme: Rc<Map<String, Value>>,
    built: BuiltTheme,
}

/// Why a file of the themes folder is not offered as a theme. It is invalid as a whole.
#[derive(Debug, thiserror::Error)]
pub(crate) enum InvalidTheme {
    #[error(transparent)]
    File(#[from] ThemeFileError),
    #[error("the theme in {path} does not build")]
    Build {
        path: PathBuf,
        name: String,
        #[source]
        source: ThemeError,
    },
}

impl InvalidTheme {
    /// The theme file at fault.
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::File(error) => error.path(),
            Self::Build { path, .. } => path,
        }
    }

    pub(crate) fn name(&self) -> Option<&str> {
        match self {
            Self::File(error) => error.name(),
            Self::Build { name, .. } => Some(name),
        }
    }
}

/// The custom themes of the themes folder, as [`load_custom`] last read them.
#[derive(Default)]
pub(crate) struct CustomThemes {
    /// The themes that build, offered in the selects.
    themes: Vec<CustomTheme>,
    /// The files that are not offered, each with why.
    invalid: Vec<Rc<InvalidTheme>>,
    /// The last valid version of the shown theme, whose file has turned invalid since; see
    /// [`CustomThemes::keep_last_valid`].
    kept: Option<CustomTheme>,
    /// The bytes of each file as the listing read them.
    contents: Rc<HashMap<PathBuf, Arc<[u8]>>>,
}

/// The name, mode and resolved base colours shown in the Library.
pub(crate) struct ThemePreview {
    pub(crate) name: String,
    pub(crate) mode: Mode,
    pub(crate) swatches: [ThemeToken; 4],
    pub(crate) source: ThemeSource,
    /// The theme object an editor starts from: a custom theme's as its file holds it, and a
    /// built-in's with every colour it shows pinned, so a copy of it looks the same.
    pub(crate) theme: Rc<Map<String, Value>>,
}

#[derive(Clone)]
pub(crate) enum ThemeSource {
    BuiltIn(Mode),
    File(PathBuf),
}

pub(crate) fn bundled_bytes(mode: Mode) -> &'static [u8] {
    match mode {
        Mode::Light => LIGHT_THEME.json.as_bytes(),
        Mode::Dark => DARK_THEME.json.as_bytes(),
    }
}

impl CustomThemes {
    /// The files of the themes folder that could not be loaded, ordered by path.
    pub(crate) fn invalid(&self) -> &[Rc<InvalidTheme>] {
        &self.invalid
    }

    /// The bytes of each file of the themes folder as the listing read them; a file that could
    /// not be read has none.
    pub(crate) fn contents(&self) -> Rc<HashMap<PathBuf, Arc<[u8]>>> {
        self.contents.clone()
    }

    pub(crate) fn previews<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = ThemePreview> + 'a {
        let built_ins = cx.global::<BuiltInThemes>();
        let light = &built_ins.light;
        let dark = &built_ins.dark;
        [
            (
                Mode::Light,
                &light.name,
                &light.theme,
                &light.built,
                ThemeSource::BuiltIn(Mode::Light),
            ),
            (
                Mode::Dark,
                &dark.name,
                &dark.theme,
                &dark.built,
                ThemeSource::BuiltIn(Mode::Dark),
            ),
        ]
        .into_iter()
        .chain(self.themes.iter().map(|theme| {
            (
                theme.mode,
                &theme.name,
                &theme.theme,
                &theme.built,
                ThemeSource::File(theme.path.clone()),
            )
        }))
        .map(|(mode, name, theme, built, source)| ThemePreview {
            name: name.clone(),
            mode,
            swatches: built.swatches(),
            source,
            theme: theme.clone(),
        })
    }

    /// The names the theme select lists after Default, Light and Dark: every custom theme, of
    /// either mode, in name order.
    pub(crate) fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.themes.iter().map(|theme| theme.name.clone()).collect();
        names.sort_by_cached_key(|name| name.to_lowercase());
        names
    }

    /// Keeps the last valid version of the custom theme that `appearance` chooses, from
    /// `previous`, the themes read before these, when its file is now invalid: a mistake saved
    /// into the applied theme's file leaves the theme on screen, and the file is counted among
    /// those that could not be loaded. A theme whose file is gone, or that is no longer
    /// chosen, is not kept.
    pub(crate) fn keep_last_valid(
        &mut self,
        previous: CustomThemes,
        appearance: &AppearanceConfig,
    ) {
        self.kept = appearance.theme.custom_name().and_then(|name| {
            previous
                .themes
                .into_iter()
                .chain(previous.kept)
                .find(|theme| same_theme_name(&theme.name, name))
                .filter(|theme| self.invalid.iter().any(|error| error.path() == theme.path))
        });
    }

    /// The theme to show for the custom theme `name`: the valid theme of that name or its kept
    /// last valid version. Otherwise the built-in of `system`, the operating system's
    /// appearance, stands in for it, with the [`Fallback`] that says so.
    fn resolve_custom(&self, name: &str, system: Mode, cx: &App) -> (BuiltTheme, Option<Fallback>) {
        let found = self
            .themes
            .iter()
            .chain(&self.kept)
            .find(|theme| same_theme_name(&theme.name, name));
        if let Some(theme) = found {
            return (theme.built.clone(), None);
        }
        let built_in = cx.global::<BuiltInThemes>().get(system);
        let cause = if self.invalid.iter().any(|error| {
            error
                .name()
                .is_some_and(|invalid| same_theme_name(invalid, name))
        }) {
            FallbackCause::Invalid
        } else {
            FallbackCause::Missing
        };
        (
            built_in.built.clone(),
            Some(Fallback {
                configured: name.to_owned(),
                built_in: built_in.name.clone(),
                cause,
            }),
        )
    }
}

/// A configured theme the window could not use, and the built-in it shows instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fallback {
    /// The name as the config holds it.
    pub(crate) configured: String,
    pub(crate) built_in: String,
    pub(crate) cause: FallbackCause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FallbackCause {
    Missing,
    Invalid,
}

pub(crate) fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Light => "Light",
        Mode::Dark => "Dark",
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
    /// The line height of [`MESSAGE_BODY_SIZE`] text: Noto Sans's own 1.362 times the size,
    /// 20.43px, rounded to the whole pixel that a text field rounds its line height to, so that a
    /// message and its editor break into lines of the same height.
    pub(crate) const MESSAGE_LINE_HEIGHT: Pixels = px(20.);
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

/// The names of the built-in Light and Dark, which no custom theme may take.
pub(crate) fn built_in_names(cx: &App) -> [&str; 2] {
    let built_ins = cx.global::<BuiltInThemes>();
    [built_ins.light.name.as_str(), built_ins.dark.name.as_str()]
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
    // A colour the toolkit default leaves unset is absent either way; dropping it keeps it out
    // of a copy's file.
    if let Value::Object(colors) = &mut colors {
        colors.retain(|_, colour| !colour.is_null());
    }
    theme.insert(COLORS_KEY.to_owned(), colors);
    let built = build(&theme).map_err(|source| BuiltInThemeError::Build { file, source })?;
    Ok(BuiltIn {
        name,
        theme: Rc::new(theme),
        built,
    })
}

/// Builds each custom theme of `listing`, the themes folder as the store just listed it, over
/// what it inherits from the built-in of its mode. A file that is not a theme, or whose theme
/// does not build, is listed in [`CustomThemes::invalid`]. A folder that could not be listed is
/// logged and holds no themes.
pub(crate) fn load_custom(
    listing: Result<ThemeListing, ThemeStoreError>,
    cx: &App,
) -> CustomThemes {
    let listing = match listing {
        Ok(listing) => listing,
        Err(error) => {
            tracing::warn!(path = %error.path.display(), error = %error_chain(&error), "theme.list");
            return CustomThemes::default();
        }
    };
    let built_ins = cx.global::<BuiltInThemes>();
    let mut invalid: Vec<_> = listing
        .invalid
        .into_iter()
        .map(|error| {
            if let ThemeFileError::NameClash { theme, .. } | ThemeFileError::BuiltInName { theme } =
                &error
                && let Err(source) = build_custom(&theme.theme, &built_ins.get(theme.mode).theme)
            {
                return Rc::new(InvalidTheme::Build {
                    path: theme.path.clone(),
                    name: theme.name.clone(),
                    source,
                });
            }
            Rc::new(InvalidTheme::File(error))
        })
        .collect();
    let mut themes = Vec::new();
    for stored in listing.themes {
        match build_custom(&stored.theme, &built_ins.get(stored.mode).theme) {
            Ok(built) => themes.push(CustomTheme {
                name: stored.name,
                mode: stored.mode,
                path: stored.path,
                theme: Rc::new(stored.theme),
                built,
            }),
            Err(source) => invalid.push(Rc::new(InvalidTheme::Build {
                path: stored.path,
                name: stored.name,
                source,
            })),
        }
    }
    invalid.sort_by(|a, b| a.path().cmp(b.path()));
    for error in &invalid {
        tracing::warn!(path = %error.path().display(), error = %error_chain(error.as_ref()), "theme.invalid");
    }
    CustomThemes {
        themes,
        invalid,
        kept: None,
        contents: Rc::new(listing.contents),
    }
}

/// Checks `theme`, the `index`th entry of the `themes` array of the theme set at `path` to be
/// imported, as a file of the themes folder is checked: that it is a theme object, the theme
/// store's checks, then whether it builds over what it inherits, which checks each colour
/// against the toolkit's grammar. A name a built-in or stored theme has is a collision for the
/// import to resolve, not a fault. Returns the [`InvalidTheme`] naming the key and value at
/// fault.
pub(crate) fn check_import(
    path: &Path,
    index: usize,
    theme: &Value,
    cx: &App,
) -> Result<(), Box<InvalidTheme>> {
    let checked =
        theme_store::check_import(path, index, theme).map_err(|error| Box::new(error.into()))?;
    let built_in = &cx.global::<BuiltInThemes>().get(checked.mode).theme;
    build_custom(&checked.theme, built_in)
        .map(drop)
        .map_err(|source| {
            Box::new(InvalidTheme::Build {
                path: checked.path,
                name: checked.name,
                source,
            })
        })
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

/// Checks `colour`, typed for the toolkit colour key `key`, as a theme file's colour is checked:
/// against the toolkit's grammar for that key. Returns the [`ThemeError`] naming the key and the
/// value when the toolkit cannot read it.
pub(crate) fn check_colour(key: &str, colour: &str) -> Result<(), ThemeError> {
    install::check_colour(key, &Value::String(colour.to_owned()))
}

/// Installs `draft`, a theme object an editor holds, as a custom theme of its mode is installed,
/// so the window previews it in that mode. Returns the [`ThemeError`] that stops it from
/// building, and then leaves the window as it is.
pub(crate) fn install_draft(draft: &Map<String, Value>, cx: &mut App) -> Result<(), ThemeError> {
    let mode = match install::mode_of(draft)? {
        ToolkitThemeMode::Light => Mode::Light,
        ToolkitThemeMode::Dark => Mode::Dark,
    };
    let built = build_custom(draft, &cx.global::<BuiltInThemes>().get(mode).theme)?;
    install(&built, cx);
    Ok(())
}

/// The mode of the operating system's appearance, as `window` reports it; the vibrant macOS
/// variants count as their plain light or dark counterpart.
fn system_mode(window: &Window) -> Mode {
    match ToolkitThemeMode::from(window.appearance()) {
        ToolkitThemeMode::Light => Mode::Light,
        ToolkitThemeMode::Dark => Mode::Dark,
    }
}

/// Installs the theme `appearance` chooses, reading the system appearance from `window` for
/// Default. A custom theme that is missing or invalid shows the built-in of the system
/// appearance, and the returned [`Fallback`] says so; the config is left as it is. Call after
/// [`crate::startup::init`].
pub(crate) fn apply(
    appearance: &AppearanceConfig,
    custom: &CustomThemes,
    window: &Window,
    cx: &mut App,
) -> Option<Fallback> {
    let (theme, fallback) = match &appearance.theme {
        ThemeChoice::Default => (built_in_for(system_mode(window), cx), None),
        ThemeChoice::Light => (built_in_for(Mode::Light, cx), None),
        ThemeChoice::Dark => (built_in_for(Mode::Dark, cx), None),
        ThemeChoice::Custom(name) => custom.resolve_custom(name.as_str(), system_mode(window), cx),
    };
    install(&theme, cx);
    fallback
}

/// The name of the built-in `choice` shows, or stands in for when it is a custom theme with no
/// valid file: Light and Dark show themselves, anything else the built-in of the system
/// appearance `window` reports.
pub(crate) fn built_in_name_for(choice: &ThemeChoice, window: &Window, cx: &App) -> String {
    let mode = match choice {
        ThemeChoice::Light => Mode::Light,
        ThemeChoice::Dark => Mode::Dark,
        ThemeChoice::Default | ThemeChoice::Custom(_) => system_mode(window),
    };
    cx.global::<BuiltInThemes>().get(mode).name.clone()
}

fn built_in_for(mode: Mode, cx: &App) -> BuiltTheme {
    cx.global::<BuiltInThemes>().get(mode).built.clone()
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

#[cfg(test)]
mod tests {
    use gpui::{Rgba, TestAppContext};
    use gpui_component::Theme;

    use super::{BuiltInThemes, Mode, install, load_built_ins};

    /// WCAG 2's level AA minimum contrast for normal-size text.
    const WCAG_AA_TEXT_CONTRAST: f64 = 4.5;

    #[gpui::test]
    fn bundled_syntax_colours_meet_aa_contrast(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::theme::init(cx);
            load_built_ins(cx).expect("the bundled themes build");

            let mut failures = Vec::new();
            for mode in [Mode::Light, Mode::Dark] {
                let built_in = cx.global::<BuiltInThemes>().get(mode);
                let name = built_in.name.clone();
                let built = built_in.built.clone();
                install(&built, cx);

                let theme = Theme::global(cx);
                let background = Rgba::from(theme.muted);
                assert_eq!(background.a, 1.0, "{name}: muted must be opaque");
                let syntax = serde_json::to_value(&theme.highlight_theme.style.syntax)
                    .expect("the installed syntax styles serialize");
                let syntax = syntax
                    .as_object()
                    .expect("syntax styles are keyed by token");
                for (token, style) in syntax {
                    let colour = &style["color"];
                    if colour.is_null() {
                        continue;
                    }
                    let foreground: Rgba =
                        serde_json::from_value(colour.clone()).expect("valid syntax colour");
                    let ratio = contrast_ratio(background.blend(foreground), background);
                    if ratio < WCAG_AA_TEXT_CONTRAST {
                        failures.push(format!(
                            "{name} {token} {colour} over {background:?} has {ratio:.4}:1 contrast"
                        ));
                    }
                }
            }
            assert!(
                failures.is_empty(),
                "Syntax colours below {WCAG_AA_TEXT_CONTRAST}:1:\n{}",
                failures.join("\n")
            );
        });
    }

    fn contrast_ratio(foreground: Rgba, background: Rgba) -> f64 {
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
}
