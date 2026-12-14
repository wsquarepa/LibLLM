use std::path::Path;
use std::sync::Arc;

use adamantine_app::data_dir::{
    self, Certainty, Damage, DataDirError, DataDirState, MainDatabase, OpenedDataDir,
    OpeningReport, UnlockError,
};
use adamantine_app::file_summarizer::SummariesInFlight;
use adamantine_app::passkey_sources::{self, AutomaticUnlockError, KeySource};
use adamantine_app::remembered_device::{CredentialStore, RememberedDeviceError};
use adamantine_config::ConfigError;
use adamantine_core::config::Config;
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{App, AppContext as _, Context, Entity, Window};
use tokio::sync::OwnedMutexGuard;
use zeroize::Zeroizing;

use super::presets::{StoredLibrary, read_library};
use super::remembered_device::{NO_STORE, Remembering, remember_if_asked};
use super::{AppView, OpenDirectory, Screen, feedback};
use crate::launch::{self, Failure, Opened, Startup};
use crate::screens::{
    ErrorScreen, FirstRunScreen, ScreenEvent, UnlockScreen, WRONG_PASSKEY_MESSAGE,
};
use crate::single_instance::FocusRequests;
use crate::tokio_bridge;

/// How to open the data directory.
enum Unlock {
    /// With the first of these sources that has its keys.
    Sources(Vec<KeySource>),
    Passkey(TypedPasskey),
    /// A first run, which sets the directory up with this passkey.
    NewPasskey(TypedPasskey),
    Plaintext,
    /// A first run, which sets the directory up without encryption.
    NewPlaintext,
}

struct TypedPasskey {
    passkey: Zeroizing<String>,
    /// Where to remember the keys, if the user asked for it.
    remember_in: Option<Arc<dyn CredentialStore>>,
}

/// An attempt to open the directory, which lasts as long as [`AppView`] holds it. Its worker only
/// borrows the directory once it has the keys, so that one given up on before then opens nothing
/// and does not keep the writer lock.
pub(super) struct Attempt {
    directory: Arc<OpenedDataDir>,
}

/// The directory as a worker opens its database, with the turn to do so: an attempt given up on
/// may still be importing what the next one would import, and report, as well.
struct Held {
    directory: Arc<OpenedDataDir>,
    _turn: OwnedMutexGuard<()>,
}

/// The open database with what is read from it off the foreground, and what opening it left for
/// the user to hear.
pub(super) struct OpenedDatabase {
    pub(super) open: OpenDirectory,
    pub(super) library: StoredLibrary,
    pub(super) report: OpeningReport,
}

impl OpenedDatabase {
    pub(super) fn read(
        directory: Arc<OpenedDataDir>,
        opened: MainDatabase,
        keys: Option<KeySet>,
    ) -> Self {
        Self {
            library: read_library(&opened.database),
            open: OpenDirectory {
                directory,
                database: opened.database,
                keys,
                file_summaries: SummariesInFlight::default(),
            },
            report: opened.report,
        }
    }
}

/// What an attempt that opened the directory hands to the foreground.
struct Unlocked {
    opened: OpenedDatabase,
    /// `config.toml`, read once the database is open: opening it may have rewritten the preset
    /// names the file held into identities.
    settings: Result<Config, ConfigError>,
    remembering: Remembering,
    remembered_problem: Option<RememberedProblem>,
}

/// Why an attempt did not open the directory, as its screen says it.
struct UnlockFailure {
    message: String,
    remembered_problem: Option<RememberedProblem>,
}

impl From<String> for UnlockFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            remembered_problem: None,
        }
    }
}

impl Unlock {
    /// Opens the directory `path` on a worker thread. `hold` gives the directory for as long as
    /// its database is being opened, or `None` once the attempt was given up on.
    fn run(
        self,
        path: &Path,
        config_path: &Path,
        hold: impl Fn() -> Option<Held>,
    ) -> Result<Unlocked, UnlockFailure> {
        let held = || hold().ok_or_else(|| "The attempt was given up on.".to_owned());
        let refused = |error: UnlockError| unlock_failure(path, &error);
        let not_set_up = |error: DataDirError| error_chain(&error);
        let mut remembered_problem = None;
        let mut remember_in = None;
        let (held, opened, keys) = match self {
            Self::Sources(sources) => {
                let unlocked = passkey_sources::unlock_automatically(path, &sources, hold)
                    .map_err(|failure| UnlockFailure {
                        message: failure.to_string(),
                        remembered_problem: remembered_device_problem(failure.errors()),
                    })?;
                remembered_problem = remembered_device_problem(&unlocked.skipped);
                (unlocked.held, unlocked.database, Some(unlocked.keys))
            }
            Self::Passkey(typed) => {
                remember_in = typed.remember_in;
                let keys = data_dir::derive_keys(path, typed.passkey).map_err(refused)?;
                let held = held()?;
                let (opened, keys) = data_dir::unlock_with_keys(path, keys).map_err(refused)?;
                (held, opened, Some(keys))
            }
            Self::NewPasskey(typed) => {
                remember_in = typed.remember_in;
                let held = held()?;
                let (opened, keys) =
                    data_dir::set_up_passkey(path, typed.passkey).map_err(not_set_up)?;
                (held, opened, Some(keys))
            }
            Self::Plaintext => {
                let held = held()?;
                let opened =
                    data_dir::open_plaintext(path).map_err(|error| fatal_failure(path, &error))?;
                (held, opened, None)
            }
            Self::NewPlaintext => {
                let held = held()?;
                let opened = data_dir::set_up_plaintext(path).map_err(not_set_up)?;
                (held, opened, None)
            }
        };
        let remembering = keys.as_ref().map_or(Remembering::NotAsked, |keys| {
            remember_if_asked(remember_in.as_deref(), path, keys)
        });
        Ok(Unlocked {
            opened: OpenedDatabase::read(held.directory, opened, keys),
            settings: adamantine_config::load_at(config_path),
            remembering,
            remembered_problem,
        })
    }
}

/// Why the passkey typed did not open the database of `path`. The unlock screen shows the first
/// line and keeps the rest behind Details, so a user who mistyped is not sent to a restore.
fn unlock_failure(path: &Path, error: &UnlockError) -> String {
    let damage = Damage::find(path, error).map(|damage| (damage.certainty, way_back(&damage)));
    match (error, damage) {
        (UnlockError::WrongPasskey, None) => WRONG_PASSKEY_MESSAGE.to_owned(),
        (UnlockError::WrongPasskey, Some((_, way_back))) => format!(
            "{WRONG_PASSKEY_MESSAGE}. If it is right, see Details.\nIf the passkey is right, the \
             database is damaged. {way_back}"
        ),
        (error, Some((Certainty::Damaged, way_back))) => {
            format!(
                "The database is damaged.\n{way_back}\n{}",
                error_chain(error)
            )
        }
        (error, _) => error_chain(error),
    }
}

/// Why the database of `path`, for which there is no passkey to type again, did not open.
pub(super) fn fatal_failure(path: &Path, error: &DataDirError) -> String {
    let message = error_chain(error);
    match Damage::find(path, error) {
        None => message,
        Some(damage) => format!(
            "{message}\nIf the database is damaged: {}",
            way_back(&damage)
        ),
    }
}

fn way_back(damage: &Damage) -> String {
    format!(
        "Close this app, then go back to a backup: {}.",
        damage.way_back
    )
}

/// Why a remembered device was not used, to say in a sticky notice after unlocking.
pub(super) enum RememberedProblem {
    /// The entry or the store could not be used. Remembering the device again replaces the
    /// entry, so once that succeeds there is nothing left to say.
    Entry(String),
    /// The gated entry's OS check cannot run here. Remembering again keeps the gate, so the
    /// next launch meets the same problem and the notice is still due.
    OsCheckUnavailable(String),
}

impl RememberedProblem {
    fn into_message(self) -> String {
        match self {
            Self::Entry(message) | Self::OsCheckUnavailable(message) => message,
        }
    }
}

/// The notice about a remembered device that was not used. A cancelled or denied OS check gets
/// none: the user answered it.
fn remembered_device_problem(errors: &[AutomaticUnlockError]) -> Option<RememberedProblem> {
    errors.iter().find_map(|error| match error {
        AutomaticUnlockError::Remembered(
            RememberedDeviceError::ReauthCancelled | RememberedDeviceError::ReauthDenied,
        ) => None,
        AutomaticUnlockError::Remembered(RememberedDeviceError::ReauthUnavailable { reason }) => {
            Some(RememberedProblem::OsCheckUnavailable(format!(
                "OS re-authentication unavailable: {reason}"
            )))
        }
        AutomaticUnlockError::Remembered(error) => {
            Some(RememberedProblem::Entry(error_chain(error)))
        }
        _ => None,
    })
}

impl AppView {
    pub(super) fn start(&mut self, startup: Startup, window: &mut Window, cx: &mut Context<Self>) {
        match startup {
            Startup::Ready(opened) => self.begin(opened, window, cx),
            Startup::Failed(failure) => self.show_failure(failure, window, cx),
            Startup::FocusedRunningInstance => cx.quit(),
        }
    }

    /// Brings this window to the front whenever a second launch asks.
    fn serve_focus_requests(
        &mut self,
        mut requests: FocusRequests,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_availability = Some(requests.availability.clone());
        self.focus_requests = Some(cx.spawn_in(window, async move |this, cx| {
            while requests.recv().await.is_some() {
                let alive = this.update_in(cx, |_, window, cx| {
                    if requests.availability.accepting() {
                        window.activate_window();
                        cx.activate(true);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
    }

    /// Takes the opened directory and shows the screen its kind calls for. A plaintext directory
    /// goes straight to the layout.
    fn begin(&mut self, opened: Opened, window: &mut Window, cx: &mut Context<Self>) {
        let Opened {
            directory,
            focus_requests,
        } = opened;
        let state = directory.state();
        self.session.opening = Some(Arc::new(directory));
        if let Some(requests) = focus_requests {
            self.serve_focus_requests(requests, window, cx);
        }
        match state {
            DataDirState::FirstRun => {
                let can_remember = self.process.credential_store.is_some();
                let screen = cx.new(|cx| FirstRunScreen::new(can_remember, window, cx));
                self._screen_subscription = Some(cx.subscribe_in(
                    &screen,
                    window,
                    |view, screen, event: &ScreenEvent, window, cx| {
                        view.first_run_event(screen, *event, window, cx);
                    },
                ));
                self.screen = Screen::FirstRun(screen);
            }
            DataDirState::Encrypted => {
                let remembered = self.saved(cx).unlock.remember_device;
                let store = &self.process.credential_store;
                self.remembered_device_problem = (remembered && store.is_none())
                    .then(|| RememberedProblem::Entry(NO_STORE.to_owned()));
                let authenticator = &self.process.authenticator;
                let sources = passkey_sources::key_sources(
                    store.clone().map(|store| (store, authenticator.clone())),
                    remembered,
                    self.process.askpass.as_deref(),
                );
                let screen = cx.new(|cx| UnlockScreen::new(store.is_some(), window, cx));
                self._screen_subscription = Some(cx.subscribe_in(
                    &screen,
                    window,
                    |view, screen, event: &ScreenEvent, window, cx| match event {
                        ScreenEvent::Unlock => view.submit_unlock(screen, window, cx),
                        ScreenEvent::TypePasskey => view.attempt = None,
                        _ => {}
                    },
                ));
                self.screen = Screen::Unlock(screen.clone());
                if !sources.is_empty() {
                    screen.update(cx, |screen, cx| screen.begin_automatic_unlock(cx));
                    self.open_directory(Unlock::Sources(sources), window, cx);
                }
            }
            DataDirState::Plaintext => {
                self.screen = Screen::Opening;
                self.open_directory(Unlock::Plaintext, window, cx);
            }
        }
        cx.notify();
    }

    /// Opens the directory as `how` says, off the foreground and in place of an attempt under way,
    /// then shows the layout or says on the screen that asked why it did not open.
    ///
    /// An attempt given up on before its database is opened ends there. One given up on later
    /// shows nothing but its report, which no later open makes again: what it opened is dropped
    /// as it ends, and the writer lock with it once nothing else holds that.
    fn open_directory(&mut self, how: Unlock, window: &mut Window, cx: &mut Context<Self>) {
        let Some(directory) = self.session.opening.clone() else {
            return;
        };
        let path = directory.path().to_path_buf();
        let config_path = self.config_path(cx);
        let attempt = Arc::new(Attempt { directory });
        let under_way = Arc::downgrade(&attempt);
        self.attempt = Some(attempt);
        let work = tokio_bridge::spawn_blocking(cx, {
            let under_way = under_way.clone();
            let turns = self.opening_turns.clone();
            let hold = move || {
                let turn = turns.clone().blocking_lock_owned();
                under_way.upgrade().map(|attempt| Held {
                    directory: attempt.directory.clone(),
                    _turn: turn,
                })
            };
            move || how.run(&path, &config_path, hold)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match work.await {
                Ok(outcome) => outcome,
                Err(error) => Err(error_chain(&error).into()),
            };
            this.update_in(cx, |view, window, cx| {
                if under_way.strong_count() == 0 {
                    if let Ok(unlocked) = outcome {
                        view.opening_reports.push(unlocked.opened.report);
                    }
                    if matches!(view.screen, Screen::Main) {
                        view.report_skipped_imports(window, cx);
                    }
                    return;
                }
                view.attempt = None;
                match outcome {
                    Ok(unlocked) => view.open_unlocked(unlocked, window, cx),
                    Err(failure) => view.unlock_failed(failure, window, cx),
                }
                view.release_held_close(window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn unlock_failed(
        &mut self,
        failure: UnlockFailure,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let UnlockFailure {
            message,
            remembered_problem,
        } = failure;
        if remembered_problem.is_some() {
            self.remembered_device_problem = remembered_problem;
        }
        match &self.screen {
            Screen::FirstRun(screen) => {
                screen.update(cx, |screen, cx| screen.fail(message, window, cx));
            }
            Screen::Unlock(screen) => {
                screen.update(cx, |screen, cx| screen.fail(message, window, cx));
            }
            Screen::Opening | Screen::Error(_) | Screen::Main => {
                self.show_failure(Failure::fatal(message), window, cx);
            }
        }
    }

    pub(super) fn show_failure(
        &mut self,
        failure: Failure,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let can_retry = failure.retry.is_some();
        self.retry = failure.retry;
        let screen = cx.new(|_| ErrorScreen::new(failure.message, can_retry));
        self._screen_subscription = Some(cx.subscribe_in(
            &screen,
            window,
            |view, _, event: &ScreenEvent, window, cx| {
                if *event == ScreenEvent::Retry {
                    view.retry(window, cx);
                }
            },
        ));
        self.screen = Screen::Error(screen);
        cx.notify();
    }

    fn show_layout(
        &mut self,
        opened: OpenedDatabase,
        settings: Result<Config, ConfigError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session.opening = None;
        self.settings
            .update(cx, |settings, _| settings.opened(&opened.open.directory));
        self.take_in(opened);
        self.save_window(cx);
        self.settings_read(settings, window, cx);
        self.load_display(cx);
        self._screen_subscription = None;
        self.screen = Screen::Main;
        self.reopen_remembered_session(cx);
        self.focus_shown_chat(window, cx);
        self.report_skipped_imports(window, cx);
        self.report_skipped_regex_rules(window, cx);
        self.check_for_update(cx);
        self.open_backup_index_after_unlock(window, cx);
        self.start_hourly_backups(cx);
        cx.notify();
    }

    /// Puts an open database on the session, with its report to be said by
    /// [`Self::report_skipped_imports`].
    pub(super) fn take_in(&mut self, opened: OpenedDatabase) {
        let OpenedDatabase {
            open,
            library,
            report,
        } = opened;
        self.session.open = Some(open);
        self.session.library = Some(library);
        self.opening_reports.push(report);
    }

    /// Says which preset files the import left on disk, which `[[regex]]` entries were removed
    /// from the config unimported, and which `[macros]` entries were renamed or removed
    /// unimported, once each.
    pub(super) fn report_skipped_imports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for report in std::mem::take(&mut self.opening_reports) {
            let OpeningReport {
                rejected_presets,
                unimported_regex_rules,
                macro_migration,
            } = report;
            if !rejected_presets.is_empty() {
                feedback::presets_not_imported(&rejected_presets, window, cx);
            }
            if let Some(unimported) = unimported_regex_rules {
                feedback::regex_rules_not_imported(&unimported, window, cx);
            }
            if let Some(migration) = macro_migration {
                feedback::macros_migrated(&migration, window, cx);
            }
        }
    }

    /// Says how many enabled regex rules the open database holds whose patterns do not compile,
    /// when any, as the database opens.
    fn report_skipped_regex_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(library)) = &self.session.library else {
            return;
        };
        let skipped = library
            .regex_rules
            .iter()
            .filter(|rule| rule.enabled && rule.pattern_error().is_some())
            .count();
        if skipped > 0 {
            feedback::regex_rules_skipped(skipped, window, cx);
        }
    }

    /// Tries to take the data directory again after a failure the user can wait out.
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.retry.take() else {
            return;
        };
        let work = tokio_bridge::spawn_blocking(cx, move || launch::acquire(&target));
        cx.spawn_in(window, async move |this, cx| {
            let startup = match work.await {
                Ok(startup) => startup,
                Err(error) => Startup::Failed(Failure::fatal(error_chain(&error))),
            };
            this.update_in(cx, |view, window, cx| view.start(startup, window, cx))
                .ok();
        })
        .detach();
    }

    /// `passkey` as its screen took it, whose "Remember on this device" is `remember`.
    fn typed(&self, passkey: Zeroizing<String>, remember: bool) -> TypedPasskey {
        let store = self.process.credential_store.clone();
        TypedPasskey {
            passkey,
            remember_in: store.filter(|_| remember),
        }
    }

    fn submit_unlock(
        &mut self,
        screen: &Entity<UnlockScreen>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if screen.read(cx).is_busy() {
            return;
        }
        let passkey = screen.update(cx, |screen, cx| screen.take_passkey(window, cx));
        let typed = self.typed(passkey, screen.read(cx).remember());
        self.open_directory(Unlock::Passkey(typed), window, cx);
    }

    fn open_unlocked(&mut self, unlocked: Unlocked, window: &mut Window, cx: &mut Context<Self>) {
        let Unlocked {
            opened,
            settings,
            remembering,
            remembered_problem,
        } = unlocked;
        if remembered_problem.is_some() {
            self.remembered_device_problem = remembered_problem;
        }
        self.show_layout(opened, settings, window, cx);
        let remembered_problem = self.remembered_device_problem.take();
        match remembering {
            Remembering::NotAsked => {
                if let Some(problem) = remembered_problem {
                    feedback::remembered_device_problem(problem.into_message(), window, cx);
                }
            }
            Remembering::Failed(error) => {
                feedback::failure(
                    "Could not remember this device",
                    error_chain(&error),
                    window,
                    cx,
                );
                if let Some(problem) = remembered_problem {
                    feedback::remembered_device_problem(problem.into_message(), window, cx);
                }
            }
            Remembering::Stored => self.record_remembered(
                true,
                |view, recorded, window, cx| match recorded {
                    Ok(()) => {
                        if let Some(RememberedProblem::OsCheckUnavailable(message)) =
                            remembered_problem
                        {
                            feedback::remembered_device_problem(message, window, cx);
                        }
                    }
                    Err(error) => view.take_back_remembered_keys(error, window, cx),
                },
                cx,
            ),
        }
        cx.notify();
    }

    fn first_run_event(
        &mut self,
        screen: &Entity<FirstRunScreen>,
        event: ScreenEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ScreenEvent::SetPasskey => self.submit_new_passkey(screen, window, cx),
            ScreenEvent::UsePlaintext => {
                screen.update(cx, |screen, cx| screen.begin_plaintext(cx));
                self.open_directory(Unlock::NewPlaintext, window, cx);
            }
            ScreenEvent::Unlock | ScreenEvent::TypePasskey | ScreenEvent::Retry => {}
        }
    }

    fn submit_new_passkey(
        &mut self,
        screen: &Entity<FirstRunScreen>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(passkey) = screen.update(cx, |screen, cx| screen.take_new_passkey(window, cx))
        else {
            return;
        };
        let typed = self.typed(passkey, screen.read(cx).remember());
        self.open_directory(Unlock::NewPasskey(typed), window, cx);
    }

    /// Whether the directory is being opened with nothing left to type, or set up on a first run,
    /// which closing part-way would leave neither set up nor a first run.
    pub(super) fn is_setting_up(&self, cx: &App) -> bool {
        match &self.screen {
            Screen::FirstRun(screen) => screen.read(cx).is_busy(),
            Screen::Opening => true,
            Screen::Unlock(_) | Screen::Error(_) | Screen::Main => false,
        }
    }

    /// Whether a passkey is being derived or a database created.
    pub fn is_busy(&self, cx: &App) -> bool {
        match &self.screen {
            Screen::Unlock(screen) => screen.read(cx).is_busy(),
            _ => self.is_setting_up(cx),
        }
    }
}
