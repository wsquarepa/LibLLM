//! The desktop app's copy of the settings it owns, and their write-back to `config.toml`.

use adamantine_app::theme_store::Mode;
use adamantine_config::ConfigError;
use adamantine_core::config::{AppearanceConfig, Config, ThemeMode, WindowConfig};
use adamantine_core::text::error_chain;

/// Holds the `[window]` and `[appearance]` settings loaded at startup and writes them back
/// when the app changes them.
///
/// Edits only change memory and mark the store dirty; [`Settings::flush`] writes. That lets a
/// caller coalesce a burst of edits (a window drag) into one write. Every other section of
/// `config.toml` belongs to someone else (hand edits, `admc`), so a flush re-reads the file and
/// replaces only the two owned sections. Writes go through `adamantine_config`, which resolves
/// the data directory on the calling thread, so flush from the GPUI foreground thread. The file
/// is small, so the write is done inline.
pub struct Settings {
    window: WindowConfig,
    appearance: AppearanceConfig,
    dirty: bool,
    writes_allowed: bool,
}

impl Settings {
    pub fn new(config: Config) -> Self {
        Self {
            window: config.window,
            appearance: config.appearance,
            dirty: false,
            writes_allowed: false,
        }
    }

    /// Lets `flush` write. Nothing but the lock files may be written into a data directory
    /// before it is set up or unlocked, or an abandoned first run would leave a `config.toml`
    /// that the next launch takes for a foreign directory. So this starts off and is turned on
    /// once the session is open. Edits made before then stay pending and are written by the
    /// first flush after.
    pub fn allow_writes(&mut self) {
        self.writes_allowed = true;
    }

    /// Stops config writes when this window gives up its writer lock.
    pub fn disallow_writes(&mut self) {
        self.writes_allowed = false;
    }

    pub fn window(&self) -> &WindowConfig {
        &self.window
    }

    pub fn theme_mode(&self) -> ThemeMode {
        self.appearance.theme_mode
    }

    pub fn appearance(&self) -> &AppearanceConfig {
        &self.appearance
    }

    /// Applies `change` to the window settings. Returns whether anything changed.
    pub fn edit_window(&mut self, change: impl FnOnce(&mut WindowConfig)) -> bool {
        let before = self.window.clone();
        change(&mut self.window);
        let changed = self.window != before;
        self.dirty |= changed;
        changed
    }

    /// The session to reopen on the next launch.
    pub fn last_session(&self) -> Option<&str> {
        self.window.last_session.as_deref()
    }

    /// Returns whether the remembered session changed.
    pub fn set_last_session(&mut self, id: Option<&str>) -> bool {
        self.edit_window(|window| window.last_session = id.map(str::to_owned))
    }

    /// Returns whether the mode changed.
    pub fn set_theme_mode(&mut self, mode: ThemeMode) -> bool {
        let changed = self.appearance.theme_mode != mode;
        self.appearance.theme_mode = mode;
        self.dirty |= changed;
        changed
    }

    /// The name of the theme shown in `mode`.
    pub fn theme(&self, mode: Mode) -> &str {
        match mode {
            Mode::Light => &self.appearance.light_theme,
            Mode::Dark => &self.appearance.dark_theme,
        }
    }

    /// Names `name` as the theme shown in `mode`. Returns whether the name changed.
    pub fn set_theme(&mut self, mode: Mode, name: String) -> bool {
        let slot = match mode {
            Mode::Light => &mut self.appearance.light_theme,
            Mode::Dark => &mut self.appearance.dark_theme,
        };
        let changed = *slot != name;
        *slot = name;
        self.dirty |= changed;
        changed
    }

    /// Writes the pending edits. A failure is logged, not raised: losing a window position must
    /// not take the app down. The edits stay pending, so the next flush retries them.
    pub fn flush(&mut self) {
        if !self.dirty || !self.writes_allowed {
            return;
        }
        match self.write(&self.appearance) {
            Ok(()) => self.dirty = false,
            Err(error) => tracing::error!(error = %error_chain(&error), "settings.save"),
        }
    }

    /// Writes a replacement appearance while the data directory is open. On a config error,
    /// memory still holds the previous appearance.
    pub(crate) fn save_appearance(
        &mut self,
        appearance: AppearanceConfig,
    ) -> Result<(), ConfigError> {
        self.write(&appearance)?;
        self.appearance = appearance;
        self.dirty = false;
        Ok(())
    }

    /// Fails without writing when the file on disk cannot be loaded (for example the user broke
    /// it while the app ran): saving then would replace their file with defaults.
    fn write(&self, appearance: &AppearanceConfig) -> Result<(), ConfigError> {
        let mut config = adamantine_config::load()?;
        config.window = self.window.clone();
        config.appearance = appearance.clone();
        adamantine_config::save(&config)
    }
}
