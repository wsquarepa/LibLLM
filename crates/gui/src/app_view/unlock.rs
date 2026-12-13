use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::vec::IntoIter;

use adamantine_app::data_dir::{self, DataDirState, MainDatabase, OpenedDataDir, UnlockError};
use adamantine_app::file_summarizer::SummariesInFlight;
use adamantine_app::passkey_sources::{self, AutomaticUnlockError, KeySource};
use adamantine_app::remembered_device::RememberedDeviceError;
use adamantine_config::ConfigError;
use adamantine_core::config::Config;
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use gpui::{App, AppContext as _, Context, Entity, Window};

use super::presets::{StoredLibrary, read_library};
use super::remembered_device::{NO_STORE, Remembering, remember_if_asked};
use super::work::run_blocking;
use super::{AppView, OpenDirectory, Screen, feedback};
use crate::launch::{self, Failure, Opened, Startup};
use crate::screens::{
    ErrorScreen, FirstRunScreen, ScreenEvent, UnlockScreen, WRONG_PASSKEY_MESSAGE,
};
use crate::single_instance::FocusRequests;
use crate::tokio_bridge;

/// The open directory, with everything the layout needs that is read off the foreground.
struct ReadDirectory {
    opened: MainDatabase,
    library: StoredLibrary,
    /// `config.toml`, read once the database is open: opening it may have rewritten the preset
    /// names the file held into identities.
    settings: Result<Config, ConfigError>,
}

fn read_directory(opened: MainDatabase, config_path: &Path) -> ReadDirectory {
    ReadDirectory {
        library: read_library(&opened.database),
        opened,
        settings: adamantine_config::load_at(config_path),
    }
}

/// The directory and its keys once a source unlocked it, and what to tell the user about
/// remembering them.
struct Unlocked {
    directory: ReadDirectory,
    keys: KeySet,
    remembering: Remembering,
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
        let directory = Arc::new(directory);
        self.session.opening = Some(directory.clone());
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
                        ScreenEvent::TypePasskey => view.unlock_attempt += 1,
                        _ => {}
                    },
                ));
                self.screen = Screen::Unlock(screen.clone());
                let mut sources = sources.into_iter();
                if let Some(first) = sources.next() {
                    self.unlock_automatically(
                        &screen,
                        directory.path().to_path_buf(),
                        first,
                        sources,
                        window,
                        cx,
                    );
                }
            }
            DataDirState::Plaintext => self.open_plaintext(directory, window, cx),
        }
        cx.notify();
    }

    fn open_plaintext(
        &mut self,
        directory: Arc<OpenedDataDir>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.screen = Screen::Opening;
        let config_path = self.config_path(cx);
        let work = run_blocking(cx, move || {
            data_dir::open_plaintext(directory.path())
                .map(|opened| read_directory(opened, &config_path))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |view, window, cx| {
                match result {
                    Ok(directory) => view.show_layout(directory, None, window, cx),
                    Err(error) => {
                        view.show_failure(Failure::fatal(format!("{error:#}")), window, cx);
                    }
                }
                view.release_held_close(window, cx);
            })
            .ok();
        })
        .detach();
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
        read: ReadDirectory,
        keys: Option<KeySet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ReadDirectory {
            opened:
                MainDatabase {
                    database,
                    rejected_presets,
                    unimported_regex_rules,
                    macro_migration,
                },
            library,
            settings,
        } = read;
        self.rejected_presets.extend(rejected_presets);
        self.unimported_regex_rules.extend(unimported_regex_rules);
        self.macro_migrations.extend(macro_migration);
        let Some(directory) = self.session.opening.take() else {
            return;
        };
        self.settings
            .update(cx, |settings, _| settings.opened(&directory));
        self.session.open = Some(OpenDirectory {
            directory,
            database,
            keys,
            file_summaries: SummariesInFlight::default(),
        });
        self.session.library = Some(library);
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

    /// Says which preset files the import left on disk, which `[[regex]]` entries were removed
    /// from the config unimported, and which `[macros]` entries were renamed or removed
    /// unimported, once each.
    pub(super) fn report_skipped_imports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rejected = std::mem::take(&mut self.rejected_presets);
        if !rejected.is_empty() {
            feedback::presets_not_imported(&rejected, window, cx);
        }
        for unimported in std::mem::take(&mut self.unimported_regex_rules) {
            feedback::regex_rules_not_imported(&unimported, window, cx);
        }
        for report in std::mem::take(&mut self.macro_migrations) {
            feedback::macros_migrated(&report, window, cx);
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

    fn submit_unlock(
        &mut self,
        screen: &Entity<UnlockScreen>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.data_dir().map(Path::to_path_buf) else {
            return;
        };
        if screen.read(cx).is_busy() {
            return;
        }
        let store = self
            .process
            .credential_store
            .as_ref()
            .filter(|_| screen.read(cx).remember())
            .cloned();
        let passkey = screen.update(cx, |screen, cx| screen.take_passkey(window, cx));
        let config_path = self.config_path(cx);
        let work = tokio_bridge::spawn_blocking(cx, move || {
            data_dir::unlock(&path, passkey).map(|(opened, keys)| {
                let remembering = remember_if_asked(store.as_deref(), &path, &keys);
                Unlocked {
                    directory: read_directory(opened, &config_path),
                    keys,
                    remembering,
                }
            })
        });
        self.finish_unlock(
            screen,
            async move {
                let result = match work.await {
                    Ok(Ok(unlocked)) => Ok(unlocked),
                    Ok(Err(UnlockError::WrongPasskey)) => {
                        Err(anyhow::Error::msg(WRONG_PASSKEY_MESSAGE))
                    }
                    Ok(Err(error)) => Err(error.into()),
                    Err(error) => Err(error.into()),
                };
                (result, None)
            },
            window,
            cx,
        );
    }

    /// Gets the keys from the configured sources (the remembered device, then askpass) and
    /// unlocks with them while the unlock screen shows as busy. Sources that fail leave the
    /// screen with the reasons, ready for typing.
    fn unlock_automatically(
        &mut self,
        screen: &Entity<UnlockScreen>,
        path: PathBuf,
        first: KeySource,
        remaining: IntoIter<KeySource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        screen.update(cx, |screen, cx| screen.begin_automatic_unlock(cx));
        let config_path = self.config_path(cx);
        let work = tokio_bridge::spawn_blocking(cx, move || {
            first
                .unlock_with_fallbacks(&path, remaining.as_slice())
                .map(|unlocked| {
                    let unlocked_directory = Unlocked {
                        directory: read_directory(unlocked.database, &config_path),
                        keys: unlocked.keys,
                        remembering: Remembering::NotAsked,
                    };
                    (unlocked_directory, unlocked.skipped)
                })
        });
        self.finish_unlock(
            screen,
            async move {
                match work.await {
                    Ok(Ok((unlocked, skipped))) => {
                        (Ok(unlocked), remembered_device_problem(&skipped))
                    }
                    Ok(Err(failure)) => {
                        let problem = remembered_device_problem(failure.errors());
                        (Err(failure.into()), problem)
                    }
                    Err(error) => (Err(error.into()), None),
                }
            },
            window,
            cx,
        );
    }

    /// Opens the layout once `outcome` yields the database and keys, or shows its message on
    /// the unlock screen. An outcome that arrives after the user gave up on its attempt, or
    /// started another, is dropped.
    fn finish_unlock(
        &mut self,
        screen: &Entity<UnlockScreen>,
        outcome: impl Future<Output = (anyhow::Result<Unlocked>, Option<RememberedProblem>)> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unlock_attempt += 1;
        let attempt = self.unlock_attempt;
        let screen = screen.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let (outcome, remembered_problem) = outcome.await;
            this.update_in(cx, |view, window, cx| {
                if view.unlock_attempt != attempt {
                    view.dropped_unlock_results += 1;
                    // An attempt the user gave up on may still have been the one to run the
                    // import or the config rewrite, and no later open reports what they left.
                    if let Ok(Unlocked { directory, .. }) = outcome {
                        let opened = directory.opened;
                        view.rejected_presets.extend(opened.rejected_presets);
                        view.unimported_regex_rules
                            .extend(opened.unimported_regex_rules);
                        view.macro_migrations.extend(opened.macro_migration);
                        if matches!(view.screen, Screen::Main) {
                            view.report_skipped_imports(window, cx);
                        }
                    }
                    return;
                }
                if remembered_problem.is_some() {
                    view.remembered_device_problem = remembered_problem;
                }
                match outcome {
                    Ok(unlocked) => view.open_unlocked(unlocked, window, cx),
                    Err(error) => {
                        screen
                            .update(cx, |screen, cx| {
                                screen.fail(format!("{error:#}"), window, cx);
                            })
                            .ok();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_unlocked(&mut self, unlocked: Unlocked, window: &mut Window, cx: &mut Context<Self>) {
        let Unlocked {
            directory,
            keys,
            remembering,
        } = unlocked;
        self.show_layout(directory, Some(keys), window, cx);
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
            ScreenEvent::UsePlaintext => self.use_plaintext(screen, window, cx),
            ScreenEvent::Unlock | ScreenEvent::TypePasskey | ScreenEvent::Retry => {}
        }
    }

    fn submit_new_passkey(
        &mut self,
        screen: &Entity<FirstRunScreen>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.data_dir().map(Path::to_path_buf) else {
            return;
        };
        let store = self
            .process
            .credential_store
            .as_ref()
            .filter(|_| screen.read(cx).remember())
            .cloned();
        let Some(passkey) = screen.update(cx, |screen, cx| screen.take_new_passkey(window, cx))
        else {
            return;
        };
        let config_path = self.config_path(cx);
        let work = run_blocking(cx, move || {
            data_dir::set_up_passkey(&path, passkey).map(|(opened, keys)| {
                let remembering = remember_if_asked(store.as_deref(), &path, &keys);
                Unlocked {
                    directory: read_directory(opened, &config_path),
                    keys,
                    remembering,
                }
            })
        });
        let screen = screen.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await;
            this.update_in(cx, |view, window, cx| match outcome {
                Ok(unlocked) => view.open_unlocked(unlocked, window, cx),
                Err(error) => {
                    screen
                        .update(cx, |screen, cx| {
                            screen.fail(format!("{error:#}"), window, cx)
                        })
                        .ok();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Creating an empty plaintext database does no key derivation, so it runs inline.
    fn use_plaintext(
        &mut self,
        screen: &Entity<FirstRunScreen>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.data_dir().map(Path::to_path_buf) else {
            return;
        };
        screen.update(cx, |screen, cx| screen.begin_plaintext(cx));
        match data_dir::set_up_plaintext(&path) {
            Ok(opened) => {
                let directory = read_directory(opened, &self.config_path(cx));
                self.show_layout(directory, None, window, cx);
            }
            Err(error) => screen.update(cx, |screen, cx| {
                screen.fail(error_chain(&error), window, cx);
            }),
        }
    }

    /// How many unlock results arrived after the user gave up on their attempt and were ignored.
    pub fn dropped_unlock_results(&self) -> u64 {
        self.dropped_unlock_results
    }

    /// Whether a passkey is being derived or a database created.
    pub fn is_busy(&self, cx: &App) -> bool {
        match &self.screen {
            Screen::FirstRun(screen) => screen.read(cx).is_busy(),
            Screen::Unlock(screen) => screen.read(cx).is_busy(),
            Screen::Opening => true,
            Screen::Error(_) | Screen::Main => false,
        }
    }
}
