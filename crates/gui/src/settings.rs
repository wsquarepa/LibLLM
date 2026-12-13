//! The settings every part of the window reads, and the way to `config.toml` for the changes.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use adamantine_app::data_dir::OpenedDataDir;
use adamantine_app::settings::{
    Connection, ConnectionFlags, Environment, SettingChange, SettingRefusal, apply_changes,
    resolve_connection,
};
use adamantine_config::ConfigError;
use adamantine_core::config::{Config, WindowConfig};
use adamantine_protocol::client::ApiClient;
use gpui::Context;

/// The settings, with what follows from them. Nobody keeps a copy of one: the app, Settings and the
/// Library read this store when they need one and observe it to redraw.
///
/// Most settings belong to `config.toml`, which hand edits and `admc` change too. The store holds
/// the file as last read with the changes on their way to it, so a change counts from the moment
/// it is asked for ([`Self::ask`]). Once its write is over ([`Self::written`]) it counts only if
/// the file that resulted holds it, so one that was refused or could not be written is undone, and
/// one asked for since stays. The `[window]` section belongs to this window instead:
/// an edit only changes memory, and a [`WindowSave`] writes the state as it is by then, so a burst
/// of edits (a window drag) is one write.
///
/// Nothing is written without a [`ConfigFile`], which exists only while this process holds the
/// writer lock of an opened data directory. An abandoned first run would otherwise leave a
/// `config.toml` that the next launch takes for a foreign directory.
pub struct SettingsStore {
    /// `config.toml` as last read.
    on_file: Config,
    /// The changes each write of settings under way makes, oldest first.
    asked: VecDeque<Vec<SettingChange>>,
    /// `on_file` with `asked` made in it. Its `[window]` section is the one the file had.
    /// [`Self::window`] is the one in effect.
    saved: Config,
    environment: Environment,
    /// The connection `saved` and `environment` resolve to.
    connection: Connection,
    client: ApiClient,
    window: Arc<Mutex<WindowState>>,
    config_path: PathBuf,
    /// Set once the directory is open, and gone when nothing holds its lock any more.
    directory: Weak<OpenedDataDir>,
}

struct WindowState {
    window: WindowConfig,
    /// Whether an edit is not written yet.
    unsaved: bool,
}

/// `config.toml` while it may be written: the writer lock is held for as long as this lives.
pub struct ConfigFile {
    path: PathBuf,
    _directory: Arc<OpenedDataDir>,
}

impl ConfigFile {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// A write of the window settings, which can run on any thread.
#[must_use = "a save writes nothing until it is run"]
pub struct WindowSave {
    file: ConfigFile,
    window: Arc<Mutex<WindowState>>,
}

impl WindowSave {
    /// Writes the window settings as they are now, so saves may run in any order, and leaves
    /// every other section of the file as it is. Fails without writing when the file cannot be
    /// loaded (for example the user broke it while the app ran): saving then would replace their
    /// file with defaults. A failed save leaves the edits unsaved, so the next save retries them.
    pub fn run(self) -> Result<(), ConfigError> {
        let mut config = adamantine_config::edit_at(self.file.path())?;
        {
            let mut state = lock(&self.window);
            state.unsaved = false;
            config.window = state.window.clone();
        }
        config
            .save()
            .inspect_err(|_| lock(&self.window).unsaved = true)
    }
}

fn lock(window: &Mutex<WindowState>) -> MutexGuard<'_, WindowState> {
    // An edit that panicked may have made only some of its changes, each of which is valid.
    window.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The app takes no connection flags.
fn connection_of(config: &Config, environment: &Environment) -> Connection {
    resolve_connection(config, environment, &ConnectionFlags::default())
}

impl SettingsStore {
    /// Starts from `config`, as read at `config_path` before the directory was opened.
    pub fn new(config: Config, environment: Environment, config_path: PathBuf) -> Self {
        let connection = connection_of(&config, &environment);
        Self {
            client: connection.build_client(),
            connection,
            window: Arc::new(Mutex::new(WindowState {
                window: config.window.clone(),
                unsaved: false,
            })),
            on_file: config.clone(),
            asked: VecDeque::new(),
            saved: config,
            environment,
            config_path,
            directory: Weak::new(),
        }
    }

    /// The settings, a change counting as saved from the moment it is asked for. For the
    /// `[window]` section see [`Self::window`].
    pub fn saved(&self) -> &Config {
        &self.saved
    }

    /// The variables that override the file.
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// The connection in effect.
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Sends requests through [`Self::connection`].
    pub fn client(&self) -> &ApiClient {
        &self.client
    }

    /// Takes up `file`, `config.toml` as just read, and returns the settings it replaces.
    pub fn adopt(&mut self, file: Config, cx: &mut Context<Self>) -> Config {
        self.on_file = file;
        self.take_effect(cx)
    }

    /// Takes up `changes`, whose write is asked for along with this, and returns the settings they
    /// replace, with why some change nothing: the write will refuse those, unless the file was
    /// edited meanwhile. [`Self::written`] must follow once that write is over.
    pub fn ask(
        &mut self,
        changes: Vec<SettingChange>,
        cx: &mut Context<Self>,
    ) -> (Config, Vec<SettingRefusal>) {
        let refusals = apply_changes(&mut self.saved.clone(), &self.environment, &changes);
        self.asked.push_back(changes);
        (self.take_effect(cx), refusals)
    }

    /// Whether a write under way changes the setting called `field`.
    pub fn is_asked(&self, field: &str) -> bool {
        let mut asked = self.asked.iter().flatten();
        asked.any(|change| change.field() == field)
    }

    /// The oldest write asked for is over and left `file`, or `None` when that cannot be read.
    /// Returns the settings this replaces.
    pub fn written(&mut self, file: Option<Config>, cx: &mut Context<Self>) -> Config {
        self.asked.pop_front();
        if let Some(file) = file {
            self.on_file = file;
        }
        self.take_effect(cx)
    }

    /// Takes up whether this device is remembered, which `config.toml` says now.
    pub fn device_remembered(&mut self, remembered: bool, cx: &mut Context<Self>) {
        self.on_file.unlock.remember_device = remembered;
        self.take_effect(cx);
    }

    fn take_effect(&mut self, cx: &mut Context<Self>) -> Config {
        let mut saved = self.on_file.clone();
        for changes in &self.asked {
            apply_changes(&mut saved, &self.environment, changes);
        }
        let connection = connection_of(&saved, &self.environment);
        if connection != self.connection {
            self.client = connection.build_client();
            self.connection = connection;
        }
        cx.notify();
        std::mem::replace(&mut self.saved, saved)
    }

    /// `config.toml` can be written from now on, for as long as `directory` is held.
    pub fn opened(&mut self, directory: &Arc<OpenedDataDir>) {
        self.directory = Arc::downgrade(directory);
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    /// `config.toml` to write to, or `None` while the directory is not open.
    pub fn file(&self) -> Option<ConfigFile> {
        self.directory.upgrade().map(|directory| ConfigFile {
            path: self.config_path.clone(),
            _directory: directory,
        })
    }

    /// The window settings with every edit, saved or not.
    pub fn window(&self) -> WindowConfig {
        lock(&self.window).window.clone()
    }

    /// Applies `change` to the window settings. Returns whether anything changed. Tells no
    /// observer, since an edit may follow every pixel of a drag.
    pub fn edit_window(&mut self, change: impl FnOnce(&mut WindowConfig)) -> bool {
        let mut state = lock(&self.window);
        let before = state.window.clone();
        change(&mut state.window);
        let changed = state.window != before;
        state.unsaved |= changed;
        changed
    }

    /// The save of the window edits not written yet, or `None` when there are none or the
    /// directory is not open.
    pub fn pending_save(&self) -> Option<WindowSave> {
        let file = self.file()?;
        lock(&self.window).unsaved.then(|| WindowSave {
            file,
            window: Arc::clone(&self.window),
        })
    }
}

#[cfg(test)]
mod tests {
    use adamantine_app::data_dir::{DataDirError, open_data_dir};
    use adamantine_core::config::ThemeChoice;
    use gpui::{AppContext as _, Entity, TestAppContext};

    use super::*;

    fn store_of(dir: &Path) -> SettingsStore {
        let config_path = dir.join("config.toml");
        SettingsStore::new(Config::default(), Environment::default(), config_path)
    }

    fn open_store(dir: &Path) -> (SettingsStore, Arc<OpenedDataDir>) {
        let directory = Arc::new(open_data_dir(dir).expect("the directory opens"));
        let mut settings = store_of(dir);
        settings.opened(&directory);
        (settings, directory)
    }

    fn resize(settings: &mut SettingsStore, width: f32) -> WindowSave {
        settings.edit_window(|window| window.width = width);
        settings.pending_save().expect("the edit is pending")
    }

    fn saved_width(dir: &Path) -> f32 {
        adamantine_config::load_at(&dir.join("config.toml"))
            .expect("the config loads")
            .window
            .width
    }

    #[gpui::test]
    fn a_failed_write_undoes_its_own_change_only(cx: &mut TestAppContext) {
        let config = Config::default();
        let store =
            cx.new(|_| SettingsStore::new(config.clone(), Environment::default(), PathBuf::new()));
        let shown = |store: &Entity<SettingsStore>, cx: &TestAppContext| {
            store.read_with(cx, |store, _| {
                let saved = store.saved();
                (saved.tls_skip_verify, saved.appearance.theme.clone())
            })
        };
        store.update(cx, |store, cx| {
            store.ask(vec![SettingChange::TlsSkipVerify(true)], cx);
            store.ask(vec![SettingChange::Theme(ThemeChoice::Dark)], cx);
        });
        assert_eq!(shown(&store, cx), (true, ThemeChoice::Dark));

        store.update(cx, |store, cx| store.written(None, cx));
        assert_eq!(shown(&store, cx), (false, ThemeChoice::Dark));

        store.update(cx, |store, cx| store.written(Some(config), cx));
        assert_eq!(shown(&store, cx), (false, ThemeChoice::Default));
    }

    #[test]
    fn saves_run_in_any_order_write_the_newest_state() {
        for newer_first in [false, true] {
            let dir = tempfile::tempdir().expect("temp dir");
            let (mut settings, _directory) = open_store(dir.path());
            let mut saves = [resize(&mut settings, 900.0), resize(&mut settings, 1000.0)];
            if newer_first {
                saves.reverse();
            }

            for save in saves {
                save.run().expect("the save writes");
                assert_eq!(saved_width(dir.path()), 1000.0);
            }

            assert!(settings.pending_save().is_none(), "nothing is left");
        }
    }

    #[test]
    fn an_edit_is_offered_for_saving_only_while_the_directory_is_held() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut settings = store_of(dir.path());
        settings.edit_window(|window| window.width = 900.0);
        assert!(settings.pending_save().is_none(), "not opened yet");

        let directory = Arc::new(open_data_dir(dir.path()).expect("the directory opens"));
        settings.opened(&directory);
        assert!(settings.pending_save().is_some());

        drop(directory);
        assert!(settings.pending_save().is_none(), "given up");
    }

    #[test]
    fn a_save_holds_the_writer_lock_until_it_has_run() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut settings, directory) = open_store(dir.path());
        let save = resize(&mut settings, 900.0);

        drop(directory);

        let taken = open_data_dir(dir.path()).map(drop);
        assert!(matches!(taken, Err(DataDirError::Lock(_))));
        save.run().expect("the save writes");
        assert_eq!(saved_width(dir.path()), 900.0);
        open_data_dir(dir.path()).expect("the lock is free");
    }

    #[test]
    fn a_failed_save_leaves_the_edit_pending() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut settings, _directory) = open_store(dir.path());
        std::fs::write(dir.path().join("config.toml"), "tls_skip_verify = nope\n")
            .expect("config.toml is writable");

        resize(&mut settings, 900.0)
            .run()
            .expect_err("a broken file is not overwritten");

        assert!(settings.pending_save().is_some());
    }
}
