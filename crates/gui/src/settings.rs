//! The desktop app's copy of the settings it owns, and their write-back to `config.toml`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use adamantine_app::theme_store::Mode;
use adamantine_config::ConfigError;
use adamantine_core::config::{AppearanceConfig, Config, ThemeMode, WindowConfig};

/// Holds the `[window]` and `[appearance]` settings loaded at startup and writes them back
/// when the app changes them.
///
/// Edits only change memory and mark the store dirty; a [`SettingsSave`] taken with
/// [`Settings::pending_save`] writes. That lets a caller coalesce a burst of edits (a window
/// drag) into one write, and run it on a worker thread. Every other section of `config.toml`
/// belongs to someone else (hand edits, `admc`), so a save re-reads the file and replaces only
/// the two owned sections.
///
/// Saves may run in any order: each one, while it holds the config write lock, writes the
/// newest state any save has offered, so a save that started late with an older copy never
/// puts it back over a newer one.
pub struct Settings {
    window: WindowConfig,
    appearance: AppearanceConfig,
    /// Counts the edits, so a save can tell whether a newer state was written already.
    generation: u64,
    config_path: PathBuf,
    shared: Arc<Mutex<Written>>,
}

/// What the saves of one store share.
struct Written {
    /// The newest state a save has offered.
    newest: Option<Snapshot>,
    /// The generation of the newest state written.
    generation: u64,
    writes_allowed: bool,
}

#[derive(Clone)]
struct Snapshot {
    window: WindowConfig,
    appearance: AppearanceConfig,
    generation: u64,
}

/// A write of the owned sections, which can run on any thread.
#[must_use = "a save writes nothing until it is run"]
pub struct SettingsSave {
    config_path: PathBuf,
    snapshot: Snapshot,
    shared: Arc<Mutex<Written>>,
}

impl SettingsSave {
    /// Writes the newest state offered so far, this one included, unless it is written already
    /// or writes are not allowed. Fails without writing when the file on disk cannot be loaded
    /// (for example the user broke it while the app ran): saving then would replace their file
    /// with defaults. A failed save leaves the state unwritten, so the next save retries it.
    pub fn run(self) -> Result<(), ConfigError> {
        let mut config = adamantine_config::edit_at(&self.config_path)?;
        let newest = {
            let mut written = lock(&self.shared);
            offer(&mut written, self.snapshot);
            if !written.writes_allowed {
                return Ok(());
            }
            match &written.newest {
                Some(newest) if newest.generation > written.generation => newest.clone(),
                _ => return Ok(()),
            }
        };
        config.window = newest.window;
        config.appearance = newest.appearance;
        config.save()?;
        let mut written = lock(&self.shared);
        written.generation = written.generation.max(newest.generation);
        Ok(())
    }
}

/// Keeps `snapshot` as the newest state unless a newer one was offered.
fn offer(written: &mut Written, snapshot: Snapshot) {
    if written
        .newest
        .as_ref()
        .is_none_or(|newest| newest.generation < snapshot.generation)
    {
        written.newest = Some(snapshot);
    }
}

fn lock(shared: &Mutex<Written>) -> MutexGuard<'_, Written> {
    // Every update under the lock is a plain assignment, so a holder that panicked left
    // nothing half-changed.
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Settings {
    /// Keeps the owned sections of `config`, which saves write back to `config_path`.
    pub fn new(config: Config, config_path: PathBuf) -> Self {
        Self {
            window: config.window,
            appearance: config.appearance,
            generation: 0,
            config_path,
            shared: Arc::new(Mutex::new(Written {
                newest: None,
                generation: 0,
                writes_allowed: false,
            })),
        }
    }

    /// Lets saves write. Nothing but the lock files may be written into a data directory
    /// before it is set up or unlocked, or an abandoned first run would leave a `config.toml`
    /// that the next launch takes for a foreign directory. So this starts off and is turned on
    /// once the session is open. Edits made before then stay pending and are written by the
    /// first save after.
    pub fn allow_writes(&mut self) {
        lock(&self.shared).writes_allowed = true;
    }

    /// Stops config writes when this window gives up its writer lock, saves under way included.
    pub fn disallow_writes(&mut self) {
        lock(&self.shared).writes_allowed = false;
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
        self.edited(changed);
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
        self.edited(changed);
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
        self.edited(changed);
        changed
    }

    fn edited(&mut self, changed: bool) {
        if changed {
            self.generation += 1;
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            window: self.window.clone(),
            appearance: self.appearance.clone(),
            generation: self.generation,
        }
    }

    /// The save that writes the edits not written yet, or `None` when there are none or writes
    /// are not allowed.
    pub fn pending_save(&self) -> Option<SettingsSave> {
        let written = lock(&self.shared);
        let pending = written.writes_allowed && written.generation < self.generation;
        drop(written);
        pending.then(|| SettingsSave {
            config_path: self.config_path.clone(),
            snapshot: self.snapshot(),
            shared: Arc::clone(&self.shared),
        })
    }

    /// Writes a replacement appearance on the calling thread while the data directory is open.
    /// On a config error, memory still holds the previous appearance.
    pub(crate) fn save_appearance(
        &mut self,
        appearance: AppearanceConfig,
    ) -> Result<(), ConfigError> {
        let previous = std::mem::replace(&mut self.appearance, appearance);
        self.edited(true);
        let save = SettingsSave {
            config_path: self.config_path.clone(),
            snapshot: self.snapshot(),
            shared: Arc::clone(&self.shared),
        };
        let Err(error) = save.run() else {
            return Ok(());
        };
        self.appearance = previous;
        self.edited(true);
        // A save still under way would otherwise write the refused appearance it was offered.
        offer(&mut lock(&self.shared), self.snapshot());
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn writable_store(path: &Path) -> Settings {
        let mut settings = Settings::new(Config::default(), path.to_path_buf());
        settings.allow_writes();
        settings
    }

    fn resize(settings: &mut Settings, width: f32) -> SettingsSave {
        settings.edit_window(|window| window.width = width);
        settings.pending_save().expect("the edit is pending")
    }

    fn saved_width(path: &Path) -> f32 {
        adamantine_config::load_at(path)
            .expect("the config loads")
            .window
            .width
    }

    #[test]
    fn a_save_that_runs_after_a_newer_one_keeps_the_newer_state() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        let mut settings = writable_store(&path);
        let older = resize(&mut settings, 900.0);
        let newer = resize(&mut settings, 1000.0);

        newer.run().expect("the newer save writes");
        older.run().expect("the older save runs");

        assert_eq!(saved_width(&path), 1000.0);
        assert!(
            settings.pending_save().is_none(),
            "nothing is left to write"
        );
    }

    #[test]
    fn a_save_that_runs_first_with_an_older_state_is_overtaken_by_the_newer_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        let mut settings = writable_store(&path);
        let older = resize(&mut settings, 900.0);
        let newer = resize(&mut settings, 1000.0);

        older.run().expect("the older save writes");
        newer.run().expect("the newer save writes");

        assert_eq!(saved_width(&path), 1000.0);
    }

    #[test]
    fn a_save_under_way_writes_nothing_once_writes_stop() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        let mut settings = writable_store(&path);
        let save = resize(&mut settings, 900.0);

        settings.disallow_writes();
        save.run().expect("the save runs");

        assert!(!path.exists(), "nothing was written");
    }

    #[test]
    fn a_failed_save_leaves_the_edit_pending() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "tls_skip_verify = nope\n").expect("config.toml is writable");
        let mut settings = writable_store(&path);

        resize(&mut settings, 900.0)
            .run()
            .expect_err("a broken file is not overwritten");

        assert!(settings.pending_save().is_some());
    }
}
