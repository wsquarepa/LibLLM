//! The desktop app's copy of `config.toml`, and the write-back of the settings the app owns.

use adamantine_config::ConfigError;
use adamantine_core::config::{Config, ThemeMode, WindowConfig};

/// Holds the config loaded at startup and writes it back when the app changes a setting.
///
/// Edits only change memory and mark the store dirty; [`Settings::flush`] writes. That lets a
/// caller coalesce a burst of edits (a window drag) into one write. Writes go through
/// `adamantine_config::save`, which resolves the data directory on the calling thread, so flush
/// from the GPUI foreground thread. The file is small, so the write is done inline.
pub struct Settings {
    config: Config,
    dirty: bool,
}

impl Settings {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            dirty: false,
        }
    }

    pub fn window(&self) -> &WindowConfig {
        &self.config.window
    }

    pub fn theme_mode(&self) -> ThemeMode {
        self.config.appearance.theme_mode
    }

    /// Applies `change` to the window settings. Returns whether anything changed.
    pub fn edit_window(&mut self, change: impl FnOnce(&mut WindowConfig)) -> bool {
        let before = self.config.window.clone();
        change(&mut self.config.window);
        let changed = self.config.window != before;
        self.dirty |= changed;
        changed
    }

    /// Returns whether the mode changed.
    pub fn set_theme_mode(&mut self, mode: ThemeMode) -> bool {
        let changed = self.config.appearance.theme_mode != mode;
        self.config.appearance.theme_mode = mode;
        self.dirty |= changed;
        changed
    }

    /// Writes the config if an edit is pending. A failed write is logged, not raised: losing a
    /// window position must not take the app down, and the next change retries.
    pub fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if let Err(error) = self.save() {
            tracing::error!(error = %error, "settings.save");
        }
    }

    fn save(&self) -> Result<(), ConfigError> {
        adamantine_config::save(&self.config)
    }
}
