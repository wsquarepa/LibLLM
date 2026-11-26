//! Configured light/dark themes and shared focus styling.

use adamantine_core::config::ThemeMode;
use gpui::{App, Styled, Window, WindowAppearance};
use gpui_component::{ActiveTheme as _, Theme, ThemeMode as ToolkitThemeMode};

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

/// Reserves an inset outline, using the active theme's ring colour when focused.
pub(crate) fn focus_ring<E: Styled>(element: E, focused: bool, cx: &App) -> E {
    element.border_2().border_color(if focused {
        cx.theme().ring
    } else {
        gpui::transparent_black()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
