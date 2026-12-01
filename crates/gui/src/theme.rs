//! Configured light/dark themes and shared focus styling.

use std::io;

use adamantine_core::config::ThemeMode;
use gpui::{App, Pixels, Styled, Window, WindowAppearance, px};
use gpui_component::{ActiveTheme as _, Theme, ThemeMode as ToolkitThemeMode, ThemeRegistry};
use serde_json::Value;

const LIGHT_THEME: &str = include_str!("../assets/themes/light.json");
const DARK_THEME: &str = include_str!("../assets/themes/dark.json");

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

/// Installs the bundled themes as the toolkit's active light and dark choices. Returns an error
/// if a bundled theme cannot be parsed or registered.
pub(crate) fn register_built_in_themes(cx: &mut App) -> gpui::Result<()> {
    register_theme_sets([LIGHT_THEME, DARK_THEME], cx)
}

fn register_theme_sets(bundles: [&str; 2], cx: &mut App) -> gpui::Result<()> {
    let registry = ThemeRegistry::global_mut(cx);
    for json in bundles {
        let mut set: Value = serde_json::from_str(json)?;
        let themes = set
            .get_mut("themes")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "bundled theme set requires a themes array",
                )
            })?;
        for config in themes {
            let mode: ToolkitThemeMode = serde_json::from_value(config["mode"].clone())?;
            let default = &registry.default_themes()[&mode];
            let mut inherited = serde_json::to_value(default.as_ref())?;
            // Overlay before deserialization so omitted fields retain their toolkit defaults.
            apply_theme_overrides(&mut inherited, std::mem::take(config));
            *config = inherited;
        }
        registry.load_themes_from_str(&serde_json::to_string(&set)?)?;
    }

    let registered = |name: &str| {
        registry.themes().get(name).cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("bundled theme {name:?} is missing from the theme registry"),
            )
        })
    };
    let light = registered("Light")?;
    let dark = registered("Dark")?;
    let theme = Theme::global_mut(cx);
    theme.light_theme = light;
    theme.dark_theme = dark;
    Theme::change(theme.mode, None, cx);
    Ok(())
}

fn apply_theme_overrides(inherited: &mut Value, overrides: Value) {
    match (inherited, overrides) {
        (Value::Object(inherited), Value::Object(overrides)) => {
            for (key, value) in overrides {
                apply_theme_overrides(inherited.entry(key).or_insert(Value::Null), value);
            }
        }
        (inherited, value) => *inherited = value,
    }
}

/// The toolkit theme for `mode`. `System` follows `system`, the window's current appearance;
/// the vibrant macOS variants count as their plain light or dark counterpart.
pub fn resolve(mode: ThemeMode, system: WindowAppearance) -> ToolkitThemeMode {
    match mode {
        ThemeMode::System => system.into(),
        ThemeMode::Light => ToolkitThemeMode::Light,
        ThemeMode::Dark => ToolkitThemeMode::Dark,
    }
}

/// Makes the toolkit theme match `mode`, reading the system appearance from `window`.
pub fn apply(mode: ThemeMode, window: &Window, cx: &mut App) {
    Theme::change(resolve(mode, window.appearance()), None, cx);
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
    use gpui::{TestAppContext, px};
    use gpui_component::highlighter::FontStyle;

    use super::*;

    #[gpui::test]
    fn bundled_theme_colors_and_highlights_override_toolkit_defaults(cx: &mut TestAppContext) {
        let light = r##"{
            "themes": [{
                "name": "Light",
                "mode": "light",
                "colors": { "sidebar.background": "#f0f0f0" },
                "highlight": { "syntax": { "link_text": { "color": "#eeeeee" } } }
            }]
        }"##;
        cx.update(|cx| {
            gpui_component::init(cx);
            register_theme_sets([light, DARK_THEME], cx).unwrap();
            Theme::change(ToolkitThemeMode::Light, None, cx);

            let theme = Theme::global(cx);
            assert_eq!(theme.sidebar, gpui::rgb(0xf0f0f0).into());
            assert_eq!(theme.sidebar_accent, gpui::rgb(0xe5e5e5).into());
            let link = theme
                .highlight_theme
                .style
                .syntax
                .link_text
                .as_ref()
                .unwrap();
            assert_eq!(link.color, Some(gpui::rgb(0xeeeeee).into()));
            assert_eq!(link.font_style, Some(FontStyle::Normal));
        });
    }

    #[gpui::test]
    fn both_built_in_themes_supply_the_design_typography_and_radii(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::startup::init(cx).unwrap();
            for (mode, name) in [
                (ToolkitThemeMode::Light, "Light"),
                (ToolkitThemeMode::Dark, "Dark"),
            ] {
                let registered = &ThemeRegistry::global(cx).themes()[name];
                assert_eq!(registered.mode, mode);
                assert_eq!(registered.font_family.as_deref(), Some("Noto Sans"));
                assert_eq!(registered.font_size, Some(14.));
                assert_eq!(registered.radius, Some(6));
                assert_eq!(registered.radius_lg, Some(8));

                Theme::change(mode, None, cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.theme_name().as_ref(), name);
                assert_eq!(theme.font_family.as_ref(), "Noto Sans");
                assert_eq!(theme.font_size, px(14.));
                assert_eq!(theme.radius, px(6.));
                assert_eq!(theme.radius_lg, px(8.));
            }

            let mut toolkit_dark = Theme::global(cx).clone();
            toolkit_dark.apply_config(ThemeRegistry::global(cx).default_dark_theme());
            assert_eq!(Theme::global(cx).colors, toolkit_dark.colors);

            Theme::change(ToolkitThemeMode::Light, None, cx);
            let light = Theme::global(cx);
            for (actual, expected) in [
                (light.foreground, 0x0a0a0a),
                (light.muted_foreground, 0x737373),
                (light.background, 0xffffff),
                (light.input, 0xe5e5e5),
                (light.secondary, 0xe5e5e5),
                (light.border, 0xe5e5e5),
                (light.primary, 0x171717),
                (light.primary_foreground, 0xfafafa),
                (light.sidebar, 0xfafafa),
                (light.sidebar_accent, 0xe5e5e5),
                (light.muted, 0xf5f5f5),
                (light.info, 0x06b6d4),
                (light.success, 0x22c55e),
            ] {
                let actual = actual.to_rgb();
                let channels =
                    [actual.r, actual.g, actual.b].map(|channel| (channel * 255.).round() as u32);
                assert_eq!(
                    channels,
                    [
                        (expected >> 16) & 0xff,
                        (expected >> 8) & 0xff,
                        expected & 0xff
                    ]
                );
                assert_eq!(actual.a, 1.);
            }
        });
    }

    #[test]
    fn system_mode_follows_the_window_appearance() {
        for (appearance, expected) in [
            (WindowAppearance::Light, ToolkitThemeMode::Light),
            (WindowAppearance::VibrantLight, ToolkitThemeMode::Light),
            (WindowAppearance::Dark, ToolkitThemeMode::Dark),
            (WindowAppearance::VibrantDark, ToolkitThemeMode::Dark),
        ] {
            assert_eq!(resolve(ThemeMode::System, appearance), expected);
        }
    }

    #[test]
    fn forced_modes_ignore_the_window_appearance() {
        for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
            assert_eq!(
                resolve(ThemeMode::Light, appearance),
                ToolkitThemeMode::Light
            );
            assert_eq!(resolve(ThemeMode::Dark, appearance), ToolkitThemeMode::Dark);
        }
    }
}
