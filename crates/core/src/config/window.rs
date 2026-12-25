//! Desktop window geometry and pane layout settings.

use serde::{Deserialize, Serialize};

const DEFAULT_WIDTH: f32 = 1200.0;
const DEFAULT_HEIGHT: f32 = 800.0;
const DEFAULT_SIDEBAR_WIDTH: f32 = 260.0;

/// Window geometry and pane layout, nested under `[window]` in config.toml. All sizes are
/// logical pixels. Every key is optional; the desktop app rewrites the table as the user moves,
/// resizes and collapses things.
///
/// Defaults: `width` 1200, `height` 800, no saved position (the window manager or the app
/// centres the window), `sidebar_width` 260, the sidebar expanded, no `last_session` (the id of
/// the session open when the app last ran; the app reopens it on launch), and no
/// `dismissed_release`. Any other key is ignored, so a table written by an earlier release
/// still loads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    pub width: f32,
    pub height: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_session: Option<String>,
    /// The release hidden with Skip this version in the desktop update popover.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dismissed_release: Option<String>,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            x: None,
            y: None,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            sidebar_collapsed: false,
            last_session: None,
            dismissed_release: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keys_take_the_documented_defaults() {
        let parsed: WindowConfig = toml::from_str("width = 900.0").unwrap();
        assert_eq!(
            parsed,
            WindowConfig {
                width: 900.0,
                ..WindowConfig::default()
            }
        );
        assert_eq!(parsed.height, 800.0);
        assert_eq!(parsed.sidebar_width, 260.0);
        assert!(!parsed.sidebar_collapsed);
        assert_eq!((parsed.x, parsed.y), (None, None));
        assert_eq!(parsed.last_session, None);
    }

    #[test]
    fn full_table_round_trips() {
        let window = WindowConfig {
            width: 1000.0,
            height: 700.5,
            x: Some(40.0),
            y: Some(-12.0),
            sidebar_width: 300.0,
            sidebar_collapsed: true,
            last_session: Some("0f6f4a52-2b52-4a7e-9d3a-6f5e0c1f9a11".to_owned()),
            dismissed_release: Some("4.1.0".to_owned()),
        };
        let text = toml::to_string(&window).unwrap();
        assert_eq!(toml::from_str::<WindowConfig>(&text).unwrap(), window);
    }

    #[test]
    fn a_table_with_the_removed_inspector_keys_still_loads() {
        let parsed: WindowConfig = toml::from_str(
            "sidebar_width = 300.0\ninspector_width = 410.0\ninspector_collapsed = true",
        )
        .unwrap();
        assert_eq!(
            parsed,
            WindowConfig {
                sidebar_width: 300.0,
                ..WindowConfig::default()
            }
        );
    }

    #[test]
    fn unset_last_session_is_not_written() {
        let text = toml::to_string(&WindowConfig::default()).unwrap();
        assert!(!text.contains("last_session"), "{text}");
    }

    #[test]
    fn unset_position_is_not_written() {
        let text = toml::to_string(&WindowConfig::default()).unwrap();
        assert!(!text.contains("x ="), "{text}");
        assert!(!text.contains("y ="), "{text}");
    }
}
