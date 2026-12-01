use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use adamantine_app::data_dir::{self, DataDirError, DataDirState, MainDatabase, UnlockError};
use adamantine_app::passkey_sources::{self, AutomaticUnlockError, KeySource};
use adamantine_app::remembered_device;
use adamantine_app::unlock::KeySet;
use gpui::{App, AppContext as _, Context, Entity, Global, Window};
use tokio::sync::mpsc;

use super::remembered_device::{NO_STORE, Remembering, credential_store, remember_if_asked};
use super::{AppView, Screen, StoredLibrary, feedback, read_library};
use crate::launch::{self, Failure, Opened, Startup};
use crate::screens::{
    ErrorScreen, FirstRunScreen, ScreenEvent, UnlockScreen, WRONG_PASSKEY_MESSAGE,
};
use crate::tokio_bridge;

/// The program named by `ADAMANTINE_ASKPASS`, read once at start-up. A GPUI global so the views
/// need no extra constructor argument and tests can set it per app.
struct AskpassProgram(Option<PathBuf>);

impl Global for AskpassProgram {}

/// Records the askpass program to try before the unlock screen. Call before opening the window.
pub fn set_askpass_program(cx: &mut App, program: Option<PathBuf>) {
    cx.set_global(AskpassProgram(program));
}

/// The directory's keys and database once a source unlocked it, and what to tell the user about
/// remembering them.
struct Unlocked {
    opened: MainDatabase,
    presets: StoredLibrary,
    keys: KeySet,
    remembering: Remembering,
}

fn remembered_device_problem(errors: &[AutomaticUnlockError]) -> Option<String> {
    errors.iter().find_map(|error| match error {
        AutomaticUnlockError::Remembered(error) => Some(error.to_string()),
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
        mut requests: mpsc::UnboundedReceiver<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._focus_requests = Some(cx.spawn_in(window, async move |this, cx| {
            while requests.recv().await.is_some() {
                let alive = this.update_in(cx, |_, window, cx| {
                    window.activate_window();
                    cx.activate(true);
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
        let path = directory.path().to_path_buf();
        self.session.directory = Some(Arc::new(directory));
        if let Some(requests) = focus_requests {
            self.serve_focus_requests(requests, window, cx);
        }
        match state {
            DataDirState::FirstRun => {
                let can_remember = credential_store(cx).is_some();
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
                let askpass = cx
                    .try_global::<AskpassProgram>()
                    .and_then(|program| program.0.clone());
                let store = credential_store(cx);
                self.remembered_device_problem =
                    (self.remember_device && store.is_none()).then(|| NO_STORE.to_owned());
                let sources = passkey_sources::key_sources(
                    store.clone(),
                    self.remember_device,
                    askpass.as_deref(),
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
                if !sources.is_empty() {
                    self.unlock_automatically(&screen, path, sources, window, cx);
                }
            }
            DataDirState::Plaintext => match data_dir::open_plaintext(&path) {
                Ok(opened) => {
                    // A plaintext directory is opened on the foreground, migrations and all.
                    let presets = read_library(&opened.database);
                    self.show_layout(opened, presets, None, window, cx);
                }
                Err(error) => self.show_failure(Failure::fatal(error.to_string()), window, cx),
            },
        }
        cx.notify();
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
        opened: MainDatabase,
        presets: StoredLibrary,
        keys: Option<KeySet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let MainDatabase {
            database,
            rejected_presets,
        } = opened;
        self.rejected_presets.extend(rejected_presets);
        self.session.database = Some(database);
        self.session.presets = Some(presets);
        self.session.keys = keys;
        self.settings.allow_writes();
        self.settings.flush();
        self.load_display(cx);
        self.refresh_effective_settings(window, cx);
        self._screen_subscription = None;
        self.screen = Screen::Main;
        self.reopen_remembered_session(cx);
        window.focus(&self.focus_handle, cx);
        // A plaintext directory opens while the window is still being built, before there is
        // anywhere to put a toast.
        cx.defer_in(window, Self::report_rejected_presets);
        self.check_for_update(cx);
        self.open_backup_index_after_unlock(window, cx);
        self.start_hourly_backups(window, cx);
        cx.notify();
    }

    /// Says which preset files the import left on disk, once each.
    pub(super) fn report_rejected_presets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rejected = std::mem::take(&mut self.rejected_presets);
        if !rejected.is_empty() {
            feedback::presets_not_imported(&rejected, window, cx);
        }
    }

    /// Tries to take the data directory again after a failure the user can wait out.
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.retry.clone() {
            let startup = launch::acquire(&target);
            self.start(startup, window, cx);
        }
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
        let store = credential_store(cx).filter(|_| screen.read(cx).remember());
        let passkey = screen.update(cx, |screen, cx| screen.take_passkey(window, cx));
        let work = tokio_bridge::spawn_blocking(cx, move || {
            data_dir::unlock(&path, passkey).map(|(opened, keys)| {
                let remembering = remember_if_asked(store.as_deref(), &path, &keys);
                Unlocked {
                    presets: read_library(&opened.database),
                    opened,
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
                    Ok(Err(UnlockError::WrongPasskey)) => Err(WRONG_PASSKEY_MESSAGE.to_owned()),
                    Ok(Err(error)) => Err(error.to_string()),
                    Err(error) => Err(error.to_string()),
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
        sources: Vec<KeySource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        screen.update(cx, |screen, cx| screen.begin_automatic_unlock(cx));
        let work = tokio_bridge::spawn_blocking(cx, move || {
            passkey_sources::unlock_automatically(&path, &sources).map(|outcome| {
                outcome.map(|unlocked| {
                    let presets = read_library(&unlocked.database.database);
                    (unlocked, presets)
                })
            })
        });
        self.finish_unlock(
            screen,
            async move {
                match work.await {
                    Ok(Some(Ok((unlocked, presets)))) => (
                        Ok(Unlocked {
                            opened: unlocked.database,
                            presets,
                            keys: unlocked.keys,
                            remembering: Remembering::NotAsked,
                        }),
                        remembered_device_problem(&unlocked.skipped),
                    ),
                    Ok(Some(Err(failure))) => (
                        Err(failure.to_string()),
                        remembered_device_problem(failure.errors()),
                    ),
                    Ok(None) => (Err("no passkey source is configured".to_owned()), None),
                    Err(error) => (Err(error.to_string()), None),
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
        outcome: impl Future<Output = (Result<Unlocked, String>, Option<String>)> + 'static,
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
                    // An attempt the user gave up on may still have been the one to run the
                    // import, and no later open reports its files again.
                    if let Ok(unlocked) = outcome {
                        view.rejected_presets
                            .extend(unlocked.opened.rejected_presets);
                        if matches!(view.screen, Screen::Main) {
                            view.report_rejected_presets(window, cx);
                        }
                    }
                    return;
                }
                if remembered_problem.is_some() {
                    view.remembered_device_problem = remembered_problem;
                }
                match outcome {
                    Ok(unlocked) => view.open_unlocked(unlocked, window, cx),
                    Err(message) => {
                        screen
                            .update(cx, |screen, cx| screen.fail(message, window, cx))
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
            opened,
            presets,
            keys,
            remembering,
        } = unlocked;
        self.show_layout(opened, presets, Some(keys), window, cx);
        let remembered_problem = self.remembered_device_problem.take();
        match remembering {
            Remembering::NotAsked => {
                if let Some(problem) = remembered_problem {
                    feedback::remembered_device_problem(problem, window, cx);
                }
            }
            Remembering::Failed(error) => {
                feedback::failure(
                    "Could not remember this device",
                    error.to_string(),
                    window,
                    cx,
                );
            }
            Remembering::Stored => match remembered_device::set_enabled(true) {
                Ok(()) => self.remember_device = true,
                Err(error) => self.take_back_remembered_keys(error.to_string(), window, cx),
            },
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
        let store = credential_store(cx).filter(|_| screen.read(cx).remember());
        let Some(passkey) = screen.update(cx, |screen, cx| screen.take_new_passkey(window, cx))
        else {
            return;
        };
        let work = tokio_bridge::spawn_blocking(cx, move || {
            data_dir::set_up_passkey(&path, passkey).map(|(opened, keys)| {
                let remembering = remember_if_asked(store.as_deref(), &path, &keys);
                Unlocked {
                    presets: read_library(&opened.database),
                    opened,
                    keys,
                    remembering,
                }
            })
        });
        let screen = screen.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match work.await {
                Ok(result) => result.map_err(|error: DataDirError| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update_in(cx, |view, window, cx| match outcome {
                Ok(unlocked) => view.open_unlocked(unlocked, window, cx),
                Err(message) => {
                    screen
                        .update(cx, |screen, cx| screen.fail(message, window, cx))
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
                let presets = read_library(&opened.database);
                self.show_layout(opened, presets, None, window, cx);
            }
            Err(error) => screen.update(cx, |screen, cx| {
                screen.fail(error.to_string(), window, cx);
            }),
        }
    }

    /// Whether a passkey is being derived or a database created.
    pub fn is_busy(&self, cx: &App) -> bool {
        match &self.screen {
            Screen::FirstRun(screen) => screen.read(cx).is_busy(),
            Screen::Unlock(screen) => screen.read(cx).is_busy(),
            Screen::Error(_) | Screen::Main => false,
        }
    }
}
