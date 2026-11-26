//! The root view: the screens that open the data directory, then the three-pane layout, its
//! persisted state, and the connection to the application crate's backend probes.

use std::future::Future;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use adamantine_app::branches::{self, Direction};
use adamantine_app::characters;
use adamantine_app::chat::ChatContext;
use adamantine_app::data_dir::{
    self, DataDirError, DataDirState, Database, OpenedDataDir, UnlockError,
};
use adamantine_app::display::{DisplaySettings, shown_branch};
use adamantine_app::passkey_change::{self, CleanupFailure, PasskeyChange, PasskeyChangeError};
use adamantine_app::passkey_sources::{self, AutomaticUnlockError, KeySource};
use adamantine_app::probes::{self, ConnectionReport, StartupEvent};
use adamantine_app::prompt::RoleNames;
use adamantine_app::remembered_device::{self, CredentialStore};
use adamantine_app::session_backup;
use adamantine_app::sessions_store::{self, SessionStoreError, SessionSummary};
use adamantine_app::settings::{self, EffectiveSettings, Environment, SettingChange};
use adamantine_app::unlock::KeySet;
use adamantine_app::update_check::{self, NewerRelease, UpdateCheck};
use adamantine_core::commands::CommandInfo;
use adamantine_core::config::{CliOverrides, Config, ThemeMode};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::session::NodeId;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::TokenCounter;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable as _, Global, IntoElement, Pixels,
    Render, Subscription, Task, Window, WindowBounds, actions, div, prelude::*, px,
};
use gpui_component::IndexPath;
use gpui_component::WindowExt as _;
use gpui_component::command::{Command, CommandState};
use gpui_component::input::Escape;
use gpui_component::resizable::{
    ResizablePanelEvent, ResizableState, h_resizable, resizable_panel,
};
use gpui_component::{ActiveTheme as _, v_flex};
use tokio::sync::mpsc;

use crate::chat_view::{ChatMessage, ChatView, ChatViewEvent, ShownSession, visible_messages};
use crate::device_notice::{self, DeviceNotice};
use crate::inspector::SamplingEvent;
use crate::keyboard::{
    APP_CONTEXT, FocusComposer, FocusInspector, FocusMessages, FocusSidebar, Pane,
};
use crate::launch::{self, Failure, Opened, Startup, Target};
use crate::palette;
use crate::panes::InspectorPane;
use crate::passkey_dialog::{PasskeyDialog, PasskeyDialogEvent};
use crate::role_pickers::{Chosen, RoleEvent};
use crate::screens::{
    ErrorScreen, FirstRunScreen, ScreenEvent, UnlockScreen, WRONG_PASSKEY_MESSAGE,
};
use crate::settings::Settings;
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::sidebar::{Sidebar, SidebarEvent};
use crate::slash_commands::{self, Action};
use crate::theme;
use crate::tokio_bridge::{self, TokioBridgeError};
use crate::update_notice;

actions!(
    adamantine,
    [
        ToggleSidebar,
        ToggleInspector,
        OpenSettings,
        OpenPalette,
        ForgetThisDevice
    ]
);

/// `KeyBinding::new` takes explicit modifiers, so the platform's primary modifier is chosen here.
pub const TOGGLE_SIDEBAR_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-b"
} else {
    "ctrl-b"
};
pub const TOGGLE_INSPECTOR_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-alt-b"
} else {
    "ctrl-alt-b"
};

pub const OPEN_SETTINGS_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-,"
} else {
    "ctrl-,"
};

pub const OPEN_PALETTE_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-k"
} else {
    "ctrl-k"
};

const PALETTE_WIDTH: Pixels = px(560.);
const SIDEBAR_WIDTH_RANGE: Range<Pixels> = px(160.)..px(480.);
const INSPECTOR_WIDTH_RANGE: Range<Pixels> = px(200.)..px(640.);
const CHAT_MIN_WIDTH: Pixels = px(320.);

/// Window moves and resizes arrive continuously; the config is written once they pause.
const GEOMETRY_SAVE_DELAY: Duration = Duration::from_millis(500);

/// Panel positions in the horizontal group, left to right.
const SIDEBAR_PANEL: usize = 0;
const INSPECTOR_PANEL: usize = 2;

const PROBE_EVENT_CAPACITY: usize = 16;
const TOKENIZER_UPDATE_CAPACITY: usize = 1;

/// The program named by `ADAMANTINE_ASKPASS`, read once at start-up. A GPUI global so the views
/// need no extra constructor argument and tests can set it per app.
struct AskpassProgram(Option<PathBuf>);

impl Global for AskpassProgram {}

/// Records the askpass program to try before the unlock screen. Call before opening the window.
pub fn set_askpass_program(cx: &mut App, program: Option<PathBuf>) {
    cx.set_global(AskpassProgram(program));
}

/// The credential store that holds the remembered device. A GPUI global for the same reasons as
/// the askpass program; `main` installs the operating system's, tests an in-memory one.
struct InstalledCredentialStore(Arc<dyn CredentialStore>);

impl Global for InstalledCredentialStore {}

/// Installs the store the remembered device lives in. Without one the app offers no "Remember on
/// this device". Call before opening the window.
pub fn set_credential_store(cx: &mut App, store: Arc<dyn CredentialStore>) {
    cx.set_global(InstalledCredentialStore(store));
}

fn credential_store(cx: &App) -> Option<Arc<dyn CredentialStore>> {
    cx.try_global::<InstalledCredentialStore>()
        .map(|installed| Arc::clone(&installed.0))
}

/// What happened to the remembered device while unlocking.
enum Remembering {
    /// The user did not ask to remember it.
    NotAsked,
    /// The keys are in the credential store; the opt-in still has to be recorded.
    Stored,
    Failed(DeviceNotice),
}

/// The directory's keys and database once a source unlocked it, and what to tell the user about
/// remembering them.
struct Unlocked {
    database: Database,
    keys: KeySet,
    remembering: Remembering,
    /// Why a source tried before this one was not used.
    notice: Option<DeviceNotice>,
}

/// Stores `keys` in `store` when the user asked for it (`store` is then `Some`).
fn remember_if_asked(
    store: Option<&dyn CredentialStore>,
    path: &Path,
    keys: &KeySet,
) -> Remembering {
    let Some(store) = store else {
        return Remembering::NotAsked;
    };
    match remembered_device::remember_directory(store, path, keys) {
        Ok(()) => Remembering::Stored,
        Err(error) => Remembering::Failed(DeviceNotice::failure(format!(
            "Could not remember this device. {error}"
        ))),
    }
}

const NOT_ENCRYPTED_NOTE: &str =
    "This data directory is not encrypted, so there is no passkey to change.";
const PASSKEY_WHILE_GENERATING_NOTE: &str =
    "Wait for the reply to finish before changing the passkey.";

/// What the worker thread of a passkey change hands back: the database and keys it was lent and
/// how the change went.
type PasskeyOutcome = (Database, KeySet, Result<PasskeyChange, PasskeyChangeError>);

const NO_STORE: &str = "This app has no credential store, so no device can be remembered.";

/// The notice after remembered keys were stored but could not be switched on: whether they were
/// taken out of the credential store again, and why switching on failed.
fn take_back_notice(recording_error: &str, deleted: Result<(), String>) -> DeviceNotice {
    match deleted {
        Ok(()) => DeviceNotice::failure(format!(
            "The device could not be remembered: the setting could not be recorded, so the keys were removed from the credential store again. {recording_error}"
        )),
        Err(delete_error) => DeviceNotice::failure(format!(
            "The device could not be remembered and its keys are still in the credential store: the setting could not be recorded and the entry could not be removed. {recording_error} {delete_error}"
        )),
    }
}

/// Reads the stored session `id` and renders its visible branch as the chat shows it. A card or
/// persona that exists but cannot be read leaves the messages' macros as stored; the second value
/// is then the error, for the chat to show.
fn load_open_session(
    db: &Database,
    id: String,
    display: &DisplaySettings,
) -> Result<(OpenSession, Option<String>), SessionStoreError> {
    let session = sessions_store::open_session(db, &id)?;
    let (names, names_error) = match RoleNames::of(&session, Some(db)) {
        Ok(names) => (names, None),
        Err(error) => {
            tracing::error!(session_id = %id, error = %error, "app_view.session_names");
            (
                None,
                Some(format!("The names in this chat could not be read: {error}")),
            )
        }
    };
    let shown = shown_branch(&session, names.as_ref(), display);
    let open = OpenSession {
        id,
        chosen: Chosen {
            character: session.character.clone(),
            persona: session.persona.clone(),
        },
        message_count: session.tree.node_count(),
        messages: visible_messages(&session, shown),
        names,
    };
    Ok((open, names_error))
}

/// The notice for sources that were tried and not used before one worked.
fn skipped_notice(skipped: &[AutomaticUnlockError]) -> Option<DeviceNotice> {
    (!skipped.is_empty()).then(|| {
        let reasons: Vec<String> = skipped.iter().map(ToString::to_string).collect();
        DeviceNotice::failure(reasons.join("\n"))
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ModelStatus {
    #[default]
    Pending,
    Ready(String),
    Failed(String),
}

/// Where the backup taken when the window closes stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseBackup {
    NotStarted,
    Running,
    /// It was written or it failed; either way the next close request closes.
    Attempted,
}

/// What the last backend probe reported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackendState {
    pub model: ModelStatus,
    pub context_size: Option<usize>,
}

/// Where the once-per-session look for a newer release stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    /// The layout has not opened yet.
    #[default]
    NotStarted,
    Checking,
    Newer(NewerRelease),
    UpToDate,
    /// The lookup failed; the failure was logged and the user sees nothing.
    Failed,
}

/// What the window shows. The first three come before the layout and need the user.
pub enum Screen {
    FirstRun(Entity<FirstRunScreen>),
    Unlock(Entity<UnlockScreen>),
    Error(Entity<ErrorScreen>),
    Main,
}

/// The directory this process has open: its writer lock, and once past the unlock screen, the
/// database and (for an encrypted directory) the keys. The lock is held as long as this lives.
#[derive(Default)]
struct Session {
    directory: Option<OpenedDataDir>,
    database: Option<Database>,
    keys: Option<KeySet>,
}

/// Which form a setting was edited in, so a refusal is shown where the user is looking.
#[derive(Clone, Copy)]
enum SettingsEditor {
    SettingsView,
    Inspector,
}

/// The session the chat pane shows.
struct OpenSession {
    id: String,
    chosen: Chosen,
    message_count: usize,
    messages: Vec<ChatMessage>,
    names: Option<RoleNames>,
}

pub struct AppView {
    screen: Screen,
    session: Session,
    retry: Option<Target>,
    backend: BackendState,
    settings: Settings,
    update_check: UpdateCheck,
    update_status: UpdateStatus,
    update_notice_dismissed: bool,
    environment: Environment,
    /// The app takes no connection flags, so nothing on the command line overrides a setting.
    flags: CliOverrides,
    effective: Option<EffectiveSettings>,
    client: Option<ApiClient>,
    /// The counter the server's tokenizer probe chose, once it has answered.
    token_counter: Option<TokenCounter>,
    settings_view: Option<Entity<SettingsView>>,
    passkey_dialog: Option<Entity<PasskeyDialog>>,
    palette: Option<Entity<CommandState>>,
    device_notice: Option<DeviceNotice>,
    /// Whether the directory has a remembered device (`[unlock] remember_device`), which is the
    /// only time the credential store is consulted.
    remember_device: bool,
    /// Counts the unlock attempts started, so the result of one the user gave up on is ignored.
    unlock_attempt: u64,
    focus_handle: FocusHandle,
    panes: Entity<ResizableState>,
    open: Option<OpenSession>,
    chat_config: Config,
    display: Arc<DisplaySettings>,
    sidebar: Entity<Sidebar>,
    chat: Entity<ChatView>,
    inspector: Entity<InspectorPane>,
    pending_geometry_save: Option<Task<()>>,
    close_backup: CloseBackup,
    _subscriptions: Vec<Subscription>,
    _screen_subscription: Option<Subscription>,
    _settings_subscription: Option<Subscription>,
    _passkey_subscription: Option<Subscription>,
    _focus_requests: Option<Task<()>>,
}

impl AppView {
    pub fn new(
        config: Config,
        startup: Startup,
        update_check: UpdateCheck,
        environment: Environment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panes = cx.new(|_| ResizableState::default());
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |view, cx| view.close_requested(false, window, cx))
                .unwrap_or(true)
        });
        let subscriptions = vec![
            cx.subscribe(&panes, |view, panes, _: &ResizablePanelEvent, cx| {
                view.save_pane_widths(&panes, cx);
            }),
            cx.observe_window_bounds(window, |view, window, cx| {
                view.window_bounds_changed(window, cx);
            }),
            window.observe_window_appearance({
                let this = cx.weak_entity();
                move |window, cx| {
                    this.update(cx, |view, cx| view.system_appearance_changed(window, cx))
                        .ok();
                }
            }),
        ];
        let remember_device = config.unlock.remember_device;
        theme::apply(config.appearance.theme_mode, window, cx);
        let sidebar = cx.new(Sidebar::new);
        let display = Arc::new(DisplaySettings::from_config(&config));
        let chat = cx.new(|cx| ChatView::new(display.clone(), window, cx));
        let mut subscriptions = subscriptions;
        subscriptions.push(cx.subscribe_in(
            &sidebar,
            window,
            |view, _, event: &SidebarEvent, window, cx| {
                view.sidebar_event(event.clone(), window, cx)
            },
        ));
        let inspector = cx.new(|cx| InspectorPane::new(window, cx));
        let sampling = inspector.read(cx).sampling().clone();
        subscriptions.push(cx.subscribe_in(
            &sampling,
            window,
            |view, _, event: &SamplingEvent, window, cx| {
                view.sampling_event(event.clone(), window, cx)
            },
        ));
        let roles = inspector.read(cx).roles().clone();
        subscriptions.push(cx.subscribe(&roles, |view, _, event: &RoleEvent, cx| {
            view.role_event(event.clone(), cx)
        }));
        subscriptions.push(cx.subscribe_in(
            &chat,
            window,
            |view, _, event: &ChatViewEvent, window, cx| match *event {
                ChatViewEvent::Settled => view.refresh_open_session(cx),
                ChatViewEvent::SwitchBranch { node_id, direction } => {
                    view.switch_branch(node_id, direction, cx);
                }
                ChatViewEvent::Command(command) => view.run_command(command, window, cx),
            },
        ));
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut view = Self {
            screen: Screen::Main,
            session: Session::default(),
            retry: None,
            backend: BackendState::default(),
            chat_config: config.clone(),
            display,
            settings: Settings::new(config),
            update_check,
            update_status: UpdateStatus::NotStarted,
            update_notice_dismissed: false,
            environment,
            flags: CliOverrides::default(),
            effective: None,
            client: None,
            token_counter: None,
            settings_view: None,
            passkey_dialog: None,
            palette: None,
            device_notice: None,
            remember_device,
            unlock_attempt: 0,
            focus_handle,
            panes,
            open: None,
            sidebar,
            chat,
            inspector,
            pending_geometry_save: None,
            close_backup: CloseBackup::NotStarted,
            _subscriptions: subscriptions,
            _screen_subscription: None,
            _settings_subscription: None,
            _passkey_subscription: None,
            _focus_requests: None,
        };
        view.start(startup, window, cx);
        view
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// The open database, once the directory is unlocked or was plaintext.
    pub fn database(&self) -> Option<&Database> {
        self.session.database.as_ref()
    }

    /// The keys of an unlocked encrypted directory.
    pub fn keys(&self) -> Option<&KeySet> {
        self.session.keys.as_ref()
    }

    pub fn inspector(&self) -> &Entity<InspectorPane> {
        &self.inspector
    }

    pub fn settings_view(&self) -> Option<&Entity<SettingsView>> {
        self.settings_view.as_ref()
    }

    /// A request client built from the current effective settings; replaced whenever a setting
    /// changes, so the next request uses the new values.
    pub fn client(&self) -> Option<&ApiClient> {
        self.client.as_ref()
    }

    /// The sampling the next request uses.
    pub fn sampling(&self) -> Option<SamplingParams> {
        self.effective
            .as_ref()
            .map(|effective| effective.sampling.params())
    }

    pub fn sidebar(&self) -> &Entity<Sidebar> {
        &self.sidebar
    }

    pub fn chat(&self) -> &Entity<ChatView> {
        &self.chat
    }

    /// The id of the session the chat pane shows.
    pub fn open_session_id(&self) -> Option<&str> {
        self.open.as_ref().map(|open| open.id.as_str())
    }

    pub fn data_dir(&self) -> Option<&Path> {
        self.session.directory.as_ref().map(OpenedDataDir::path)
    }

    fn start(&mut self, startup: Startup, window: &mut Window, cx: &mut Context<Self>) {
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
        self.session.directory = Some(directory);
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
                Ok(database) => self.show_layout(database, None, window, cx),
                Err(error) => self.show_failure(Failure::fatal(error.to_string()), window, cx),
            },
        }
        cx.notify();
    }

    fn show_failure(&mut self, failure: Failure, window: &mut Window, cx: &mut Context<Self>) {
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
        database: Database,
        keys: Option<KeySet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session.database = Some(database);
        self.session.keys = keys;
        self.settings.allow_writes();
        self.settings.flush();
        self.refresh_effective_settings(window, cx);
        self._screen_subscription = None;
        self.screen = Screen::Main;
        self.reopen_remembered_session(cx);
        window.focus(&self.focus_handle, cx);
        self.check_for_update(cx);
        cx.notify();
    }

    /// Looks for a newer release in the background, once per session. A failed lookup is logged
    /// and leaves the window as it was.
    fn check_for_update(&mut self, cx: &mut Context<Self>) {
        if self.update_status != UpdateStatus::NotStarted {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        let check = self.update_check.clone();
        let lookup =
            tokio_bridge::spawn(
                cx,
                async move { update_check::check_for_update(&check).await },
            );
        cx.spawn(async move |this, cx| {
            let outcome = match lookup.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let status = match outcome {
                Ok(Some(release)) => UpdateStatus::Newer(release),
                Ok(None) => UpdateStatus::UpToDate,
                Err(error) => {
                    tracing::warn!(error = %error, "app_view.update_check");
                    UpdateStatus::Failed
                }
            };
            this.update(cx, |view, cx| {
                view.update_status = status;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn update_status(&self) -> &UpdateStatus {
        &self.update_status
    }

    /// The newer release to announce, until the user dismisses it.
    pub fn update_notice(&self) -> Option<&NewerRelease> {
        match &self.update_status {
            UpdateStatus::Newer(release) if !self.update_notice_dismissed => Some(release),
            _ => None,
        }
    }

    /// Opens the announced release's page with the platform's URL opener.
    pub fn open_release_page(&self, cx: &mut Context<Self>) {
        if let Some(release) = self.update_notice() {
            cx.open_url(&release.html_url);
        }
    }

    /// Hides the notice for the rest of the session.
    pub fn dismiss_update_notice(&mut self, cx: &mut Context<Self>) {
        self.update_notice_dismissed = true;
        cx.notify();
    }

    /// Gives the chat pane what it needs to reach the data and the model: the client and sampling
    /// of the current effective settings, so the next request uses what the user last saved.
    /// Presets are read here, on the foreground thread that owns the data directory setting. The
    /// chat stays unconnected until the settings have loaded once.
    fn connect_chat(&mut self, cx: &mut Context<Self>) {
        let context = match (
            self.session.directory.as_ref(),
            self.client.clone(),
            self.sampling(),
        ) {
            (Some(directory), Some(client), Some(sampling)) => Some(ChatContext::from_config(
                &self.chat_config,
                client,
                sampling,
                directory.database_path(),
                self.session.keys.as_ref().map(|keys| keys.db_key().clone()),
                self.token_counter.clone(),
                self.backend.context_size,
            )),
            _ => None,
        };
        self.chat.update(cx, |chat, cx| chat.connect(context, cx));
    }

    /// Runs a slash command, whether it was typed in the composer or picked from the palette.
    /// The settings view is closed first so that what the command does is on screen.
    pub fn run_command(
        &mut self,
        command: &'static CommandInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.screen, Screen::Main) {
            return;
        }
        let action = slash_commands::action_for(command);
        if action != Some(Action::Config) && self.settings_view.is_some() {
            self.close_settings(window, cx);
        }
        match action {
            Some(Action::NewChat) => self.create_session(None, cx),
            Some(Action::Retry) => self.chat.update(cx, |chat, cx| chat.retry_last(window, cx)),
            Some(Action::Branch) => {
                self.chat
                    .update(cx, |chat, cx| chat.focus_branch_controls(window, cx));
            }
            Some(Action::Character) => {
                self.show_inspector(cx);
                self.inspector
                    .read(cx)
                    .roles()
                    .clone()
                    .update(cx, |roles, cx| {
                        roles.focus_character(window, cx);
                    });
            }
            Some(Action::Persona) => {
                self.show_inspector(cx);
                self.inspector
                    .read(cx)
                    .roles()
                    .clone()
                    .update(cx, |roles, cx| {
                        roles.focus_persona(window, cx);
                    });
            }
            Some(Action::Config) => self.open_settings(window, cx),
            Some(Action::Passkey) => self.open_passkey_dialog(window, cx),
            Some(Action::Quit) => {
                if self.close_requested(true, window, cx) {
                    window.remove_window();
                    cx.quit();
                }
            }
            None => {
                let note = slash_commands::unavailable_note(command);
                self.chat.update(cx, |chat, cx| chat.show_note(note, cx));
            }
        }
    }

    /// Opens the inspector pane if it is collapsed.
    fn show_inspector(&mut self, cx: &mut Context<Self>) {
        if self.inspector_collapsed() {
            self.toggle_inspector(cx);
        }
    }

    /// Moves the open session to the sibling of `node_id` in `direction` and shows the branch
    /// that ends in, or says in the chat why it could not.
    fn switch_branch(&mut self, node_id: NodeId, direction: Direction, cx: &mut Context<Self>) {
        let (Some(id), Some(db)) = (
            self.open_session_id().map(str::to_owned),
            self.session.database.as_mut(),
        ) else {
            return;
        };
        match branches::switch_branch(db, &id, node_id, direction) {
            Ok(_) => self.refresh_open_session(cx),
            Err(error) => {
                tracing::error!(error = %error, "app_view.switch_branch");
                let message = error.to_string();
                self.chat
                    .update(cx, |chat, cx| chat.show_error(message, cx));
            }
        }
    }

    /// Reloads the open session after the chat stored something, so the panes show what is on
    /// record.
    fn refresh_open_session(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.open_session_id().map(str::to_owned) else {
            return;
        };
        if let Some(sessions) = self.list_sessions(cx) {
            self.open_session(Some(id), sessions, cx);
        }
    }

    /// Opens the session remembered in the settings if it still exists, otherwise the most
    /// recent one, otherwise none.
    fn reopen_remembered_session(&mut self, cx: &mut Context<Self>) {
        let Some(sessions) = self.list_sessions(cx) else {
            return;
        };
        let remembered = self
            .settings
            .last_session()
            .filter(|id| sessions.iter().any(|summary| summary.id == *id))
            .map(str::to_owned);
        let target = remembered.or_else(|| sessions.first().map(|summary| summary.id.clone()));
        self.open_session(target, sessions, cx);
    }

    fn sidebar_event(&mut self, event: SidebarEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            SidebarEvent::NewChat => self.create_session(None, cx),
            SidebarEvent::NewChatWith(character) => self.create_session(Some(&character), cx),
            SidebarEvent::OpenSettings => self.open_settings(window, cx),
            SidebarEvent::Open(id) => {
                if let Some(sessions) = self.list_sessions(cx) {
                    self.open_session(Some(id), sessions, cx);
                }
            }
            SidebarEvent::Rename { id, name } => self.rename_session(&id, &name, cx),
            SidebarEvent::Delete(id) => self.delete_session(&id, cx),
        }
    }

    fn list_sessions(&mut self, cx: &mut Context<Self>) -> Option<Vec<SessionSummary>> {
        let db = self.session.database.as_ref()?;
        match sessions_store::list_sessions(db) {
            Ok(sessions) => Some(sessions),
            Err(error) => {
                self.report_session_error("list", &error, cx);
                None
            }
        }
    }

    fn report_session_error(
        &mut self,
        operation: &'static str,
        error: &SessionStoreError,
        cx: &mut Context<Self>,
    ) {
        tracing::error!(operation, error = %error, "app_view.sessions");
        let message = error.to_string();
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.fail(message, cx));
    }

    /// Opens a new session with the `default_persona` of the saved config, starting from
    /// `character`'s greeting when one is given. A default persona that names no stored persona
    /// refuses the chat and says why.
    fn create_session(&mut self, character: Option<&str>, cx: &mut Context<Self>) {
        let saved = match adamantine_config::load() {
            Ok(saved) => saved,
            Err(error) => {
                tracing::error!(error = %error, "app_view.new_chat_config");
                let message = error.to_string();
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.fail(message, cx));
                return;
            }
        };
        let template = characters::context_preset(&saved);
        let Some(db) = self.session.database.as_mut() else {
            return;
        };
        let persona = saved.default_persona.as_deref();
        match sessions_store::create_session_with(db, character, persona, &template) {
            Ok(id) => {
                if let Some(sessions) = self.list_sessions(cx) {
                    self.open_session(Some(id), sessions, cx);
                }
            }
            Err(SessionStoreError::PersonaNotFound { slug }) if persona == Some(slug.as_str()) => {
                tracing::error!(persona = %slug, "app_view.default_persona_missing");
                let message = format!(
                    "default_persona \"{slug}\" in config.toml names no stored persona; \
                     import it or change the setting"
                );
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.fail(message, cx));
            }
            Err(error) => self.report_session_error("create", &error, cx),
        }
    }

    /// Stores the character or persona the user picked for the open session and shows the result.
    fn role_event(&mut self, event: RoleEvent, cx: &mut Context<Self>) {
        let Some(id) = self.open_session_id().map(str::to_owned) else {
            return;
        };
        let template = match adamantine_config::load() {
            Ok(saved) => characters::context_preset(&saved),
            Err(error) => {
                tracing::error!(error = %error, "app_view.roles_config");
                let message = error.to_string();
                self.inspector
                    .read(cx)
                    .roles()
                    .clone()
                    .update(cx, |roles, cx| roles.fail(message, cx));
                return;
            }
        };
        let Some(db) = self.session.database.as_mut() else {
            return;
        };
        let stored = match &event {
            RoleEvent::Character(slug) => {
                characters::set_session_character(db, &id, slug.as_deref(), &template)
            }
            RoleEvent::Persona(slug) => characters::set_session_persona(db, &id, slug.as_deref()),
        };
        match stored {
            Ok(()) => self.refresh_open_session(cx),
            Err(error) => {
                tracing::error!(error = %error, "app_view.roles");
                let message = error.to_string();
                self.inspector
                    .read(cx)
                    .roles()
                    .clone()
                    .update(cx, |roles, cx| roles.fail(message, cx));
            }
        }
    }

    fn rename_session(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        let Some(db) = self.session.database.as_ref() else {
            return;
        };
        match sessions_store::rename_session(db, id, name) {
            Ok(()) => {
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.finish_rename(cx));
                if let Some(sessions) = self.list_sessions(cx) {
                    self.publish_sessions(sessions, cx);
                }
            }
            Err(error) => self.report_session_error("rename", &error, cx),
        }
    }

    /// Deleting the open session opens the most recent one that remains.
    fn delete_session(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(db) = self.session.database.as_ref() else {
            return;
        };
        if let Err(error) = sessions_store::delete_session(db, id) {
            self.report_session_error("delete", &error, cx);
            return;
        }
        let Some(sessions) = self.list_sessions(cx) else {
            return;
        };
        if self.open_session_id() == Some(id) {
            let next = sessions.first().map(|summary| summary.id.clone());
            self.open_session(next, sessions, cx);
        } else {
            self.publish_sessions(sessions, cx);
        }
    }

    /// Makes `id` the open session (or none), remembers it, and refreshes both panes.
    fn open_session(
        &mut self,
        id: Option<String>,
        sessions: Vec<SessionSummary>,
        cx: &mut Context<Self>,
    ) {
        let mut names_error = None;
        self.open = match (id, self.session.database.as_ref()) {
            (Some(id), Some(db)) => match load_open_session(db, id, &self.display) {
                Ok((open, error)) => {
                    names_error = error;
                    Some(open)
                }
                Err(error) => {
                    self.report_session_error("open", &error, cx);
                    None
                }
            },
            _ => None,
        };
        let remembered = self.open.as_ref().map(|open| open.id.clone());
        self.settings.set_last_session(remembered.as_deref());
        self.settings.flush();
        self.publish_sessions(sessions, cx);
        if let Some(message) = names_error {
            self.chat
                .update(cx, |chat, cx| chat.show_error(message, cx));
        }
    }

    fn publish_sessions(&mut self, sessions: Vec<SessionSummary>, cx: &mut Context<Self>) {
        let shown = self.open.as_ref().and_then(|open| {
            sessions
                .iter()
                .find(|summary| summary.id == open.id)
                .map(|summary| ShownSession {
                    id: open.id.clone(),
                    name: summary.name.clone(),
                    message_count: open.message_count,
                    messages: open.messages.clone(),
                    names: open.names.clone(),
                })
        });
        let open_id = self.open.as_ref().map(|open| open.id.clone());
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.show(sessions, open_id, cx));
        self.chat.update(cx, |chat, cx| chat.show(shown, cx));
        self.publish_roles(cx);
    }

    /// Gives the sidebar's character menu and the inspector's pickers the stored characters and
    /// personas, and the pickers the open session's choice.
    fn publish_roles(&mut self, cx: &mut Context<Self>) {
        let Some(db) = self.session.database.as_ref() else {
            return;
        };
        let listed = characters::list_characters(db)
            .and_then(|cards| characters::list_personas(db).map(|personas| (cards, personas)));
        let chosen = self.open.as_ref().map(|open| open.chosen.clone());
        let (cards, personas) = match listed {
            Ok(listed) => listed,
            Err(error) => {
                tracing::error!(error = %error, "app_view.list_roles");
                let message = format!("The characters and personas cannot be listed: {error}");
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.show_characters(Vec::new(), cx));
                self.inspector
                    .read(cx)
                    .roles()
                    .clone()
                    .update(cx, |roles, cx| roles.show_unavailable(chosen, message, cx));
                return;
            }
        };
        let for_sidebar = cards.clone();
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.show_characters(for_sidebar, cx));
        self.inspector
            .read(cx)
            .roles()
            .clone()
            .update(cx, |roles, cx| roles.show(cards, personas, chosen, cx));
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
            data_dir::unlock(&path, passkey).map(|(database, keys)| {
                let remembering = remember_if_asked(store.as_deref(), &path, &keys);
                Unlocked {
                    database,
                    keys,
                    remembering,
                    notice: None,
                }
            })
        });
        self.finish_unlock(
            screen,
            async move {
                match work.await {
                    Ok(Ok(unlocked)) => Ok(unlocked),
                    Ok(Err(UnlockError::WrongPasskey)) => Err(WRONG_PASSKEY_MESSAGE.to_owned()),
                    Ok(Err(error)) => Err(error.to_string()),
                    Err(error) => Err(error.to_string()),
                }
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
            passkey_sources::unlock_automatically(&path, &sources)
        });
        self.finish_unlock(
            screen,
            async move {
                match work.await {
                    Ok(Some(Ok(unlocked))) => Ok(Unlocked {
                        database: unlocked.database,
                        keys: unlocked.keys,
                        remembering: Remembering::NotAsked,
                        notice: skipped_notice(&unlocked.skipped),
                    }),
                    Ok(Some(Err(failure))) => Err(failure.to_string()),
                    Ok(None) => Err("no passkey source is configured".to_owned()),
                    Err(error) => Err(error.to_string()),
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
        outcome: impl Future<Output = Result<Unlocked, String>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unlock_attempt += 1;
        let attempt = self.unlock_attempt;
        let screen = screen.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = outcome.await;
            this.update_in(cx, |view, window, cx| {
                if view.unlock_attempt != attempt {
                    return;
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
            database,
            keys,
            remembering,
            mut notice,
        } = unlocked;
        self.show_layout(database, Some(keys), window, cx);
        match remembering {
            Remembering::NotAsked => {}
            Remembering::Failed(failure) => notice = Some(failure),
            Remembering::Stored => match remembered_device::set_enabled(true) {
                Ok(()) => self.remember_device = true,
                Err(error) => {
                    self.take_back_remembered_keys(error.to_string(), cx);
                    return;
                }
            },
        }
        self.device_notice = notice;
        cx.notify();
    }

    /// The keys are in the credential store but `[unlock] remember_device` could not be turned
    /// on, so nothing would ever use them: delete the entry and report both steps.
    fn take_back_remembered_keys(&mut self, recording_error: String, cx: &mut Context<Self>) {
        let (Some(store), Some(path)) =
            (credential_store(cx), self.data_dir().map(Path::to_path_buf))
        else {
            self.device_notice = Some(take_back_notice(&recording_error, Err(NO_STORE.to_owned())));
            cx.notify();
            return;
        };
        let work = tokio_bridge::spawn_blocking(cx, move || {
            remembered_device::forget(store.as_ref(), &path)
        });
        cx.spawn(async move |this, cx| {
            let deleted = match work.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update(cx, |view, cx| {
                view.device_notice = Some(take_back_notice(&recording_error, deleted));
                cx.notify();
            })
            .ok();
        })
        .detach();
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
            data_dir::set_up_passkey(&path, passkey).map(|(database, keys)| {
                let remembering = remember_if_asked(store.as_deref(), &path, &keys);
                Unlocked {
                    database,
                    keys,
                    remembering,
                    notice: None,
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
            Ok(database) => self.show_layout(database, None, window, cx),
            Err(error) => screen.update(cx, |screen, cx| {
                screen.fail(error.to_string(), window, cx);
            }),
        }
    }

    /// The command palette's state, while the palette is open.
    pub fn palette(&self) -> Option<&Entity<CommandState>> {
        self.palette.as_ref()
    }

    /// Opens the command palette over the main screen. It lists the same commands as the
    /// composer's autocomplete and runs the chosen one like a typed command.
    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || self.palette.is_some() {
            return;
        }
        let state = cx.new(|cx| CommandState::new(window, cx));
        let this = cx.weak_entity();
        let content = state.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let palette = content.clone();
            let chosen = this.clone();
            let closed = this.clone();
            dialog
                .w(PALETTE_WIDTH)
                .close_button(false)
                .content(move |body, window, cx| {
                    let chosen = chosen.clone();
                    body.child(
                        Command::new(&palette)
                            .map(|command| {
                                theme::focus_ring(
                                    command,
                                    palette.read(cx).focus_handle(cx).is_focused(window),
                                    cx,
                                )
                            })
                            .items(palette::items())
                            .placeholder("Type a command")
                            .on_confirm(move |index, window, cx| {
                                chosen
                                    .update(cx, |view, cx| view.run_palette_row(index, window, cx))
                                    .ok();
                            }),
                    )
                })
                .on_close(move |_, _, cx| {
                    closed.update(cx, |view, _| view.palette = None).ok();
                })
        });
        state.update(cx, |state, cx| state.focus(window, cx));
        self.palette = Some(state);
        cx.notify();
    }

    /// Closes the palette and runs the command of the confirmed row.
    fn run_palette_row(&mut self, index: IndexPath, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.close_dialog(cx);
        if let Some(command) = palette::command_at(index) {
            self.run_command(command, window, cx);
        }
    }

    /// The change-passkey dialog's form, while the dialog is open.
    pub fn passkey_dialog(&self) -> Option<&Entity<PasskeyDialog>> {
        self.passkey_dialog.as_ref()
    }

    fn open_passkey_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.passkey_dialog.is_some() {
            return;
        }
        let refusal = if self.session.keys.is_none() {
            Some(NOT_ENCRYPTED_NOTE)
        } else if self.chat.read(cx).is_generating() {
            Some(PASSKEY_WHILE_GENERATING_NOTE)
        } else {
            None
        };
        if let Some(note) = refusal {
            self.chat.update(cx, |chat, cx| chat.show_note(note, cx));
            return;
        }
        let form = cx.new(|cx| PasskeyDialog::new(window, cx));
        self._passkey_subscription = Some(cx.subscribe_in(
            &form,
            window,
            |view, _, event: &PasskeyDialogEvent, window, cx| match event {
                PasskeyDialogEvent::Submit => view.submit_passkey_change(window, cx),
                PasskeyDialogEvent::Cancel => view.close_passkey_dialog(window, cx),
            },
        ));
        let focus = form.read(cx).current_focus(cx);
        let this = cx.weak_entity();
        let content = form.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let shown = content.clone();
            let busy = content.clone();
            let closed = this.clone();
            dialog
                .title("Change passkey")
                .w(px(460.))
                .content(move |body, _, _| body.child(shown.clone()))
                .on_cancel(move |_, _, cx| !busy.read(cx).is_busy())
                .on_close(move |_, _, cx| {
                    closed
                        .update(cx, |view, _| {
                            view.passkey_dialog = None;
                            view._passkey_subscription = None;
                        })
                        .ok();
                })
        });
        self.passkey_dialog = Some(form);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn close_passkey_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.passkey_dialog = None;
        self._passkey_subscription = None;
        window.close_dialog(cx);
        cx.notify();
    }

    /// Checks the typed current passkey and changes it to the new one on the worker thread. The
    /// database and the keys travel with the work and come back with its result, because the
    /// database is re-keyed in place and nothing else may use it meanwhile.
    fn submit_passkey_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.passkey_dialog.clone() else {
            return;
        };
        let Some(path) = self.data_dir().map(Path::to_path_buf) else {
            return;
        };
        let Some((current_passkey, new_passkey)) =
            form.update(cx, |form, cx| form.take_entries(window, cx))
        else {
            return;
        };
        let (Some(database), Some(keys)) = (self.session.database.take(), self.session.keys.take())
        else {
            form.update(cx, |form, cx| {
                form.fail("The data directory is not open.", window, cx);
            });
            return;
        };
        let store = credential_store(cx).filter(|_| self.remember_device);
        let work = tokio_bridge::spawn_blocking(cx, move || {
            let outcome = passkey_change::verify_current_passkey(&path, &keys, current_passkey)
                .and_then(|()| {
                    passkey_change::change_passkey(
                        &path,
                        &database,
                        &keys,
                        new_passkey,
                        store.as_deref(),
                    )
                });
            (database, keys, outcome)
        });
        cx.spawn_in(window, async move |this, cx| {
            let joined = work.await;
            this.update_in(cx, |view, window, cx| {
                view.finish_passkey_change(joined, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn finish_passkey_change(
        &mut self,
        joined: Result<PasskeyOutcome, TokioBridgeError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (database, old_keys, outcome) = match joined {
            Ok(returned) => returned,
            Err(error) => {
                tracing::error!(error = %error, "app_view.passkey_change");
                self.fail_passkey_dialog(
                    format!("The passkey change did not finish ({error}). Restart the app."),
                    window,
                    cx,
                );
                return;
            }
        };
        self.session.database = Some(database);
        match outcome {
            Ok(PasskeyChange {
                keys,
                cleanup_failures,
            }) => {
                self.session.keys = Some(keys);
                self.connect_chat(cx);
                self.device_notice = Some(self.passkey_changed_notice(&cleanup_failures));
                let remembered = self.remember_device;
                if let Some(settings) = &self.settings_view {
                    settings.update(cx, |settings, cx| {
                        settings.set_device_remembered(remembered, cx);
                    });
                }
                self.close_passkey_dialog(window, cx);
            }
            Err(error) => {
                self.session.keys = Some(old_keys);
                tracing::warn!(error = %error, "app_view.passkey_change");
                self.fail_passkey_dialog(error.to_string(), window, cx);
            }
        }
    }

    fn fail_passkey_dialog(
        &mut self,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.passkey_dialog.clone() {
            form.update(cx, |form, cx| form.fail(message, window, cx));
        }
    }

    /// Turns the remembered device off, now that its keys no longer open the directory, and says
    /// what happened.
    fn passkey_changed_notice(&mut self, cleanup_failures: &[CleanupFailure]) -> DeviceNotice {
        let mut problems: Vec<String> = cleanup_failures.iter().map(ToString::to_string).collect();
        if self.remember_device {
            match remembered_device::set_enabled(false) {
                Ok(()) => self.remember_device = false,
                Err(error) => problems.push(format!(
                    "The remembered device could not be switched off in config.toml: {error}"
                )),
            }
        }
        if problems.is_empty() {
            DeviceNotice::info("The passkey is changed. Use the new one to unlock next time.")
        } else {
            DeviceNotice::failure(format!("The passkey is changed. {}", problems.join(". ")))
        }
    }

    /// What happened to the remembered device that the user has not dismissed yet.
    pub fn device_notice(&self) -> Option<&DeviceNotice> {
        self.device_notice.as_ref()
    }

    pub fn dismiss_device_notice(&mut self, cx: &mut Context<Self>) {
        self.device_notice = None;
        cx.notify();
    }

    /// Deletes the remembered device's entry for this directory and says so.
    fn forget_this_device(&mut self, cx: &mut Context<Self>) {
        let (Some(store), Some(path)) =
            (credential_store(cx), self.data_dir().map(Path::to_path_buf))
        else {
            self.device_notice = Some(DeviceNotice::failure(format!(
                "Nothing to forget. {NO_STORE}"
            )));
            cx.notify();
            return;
        };
        let work = tokio_bridge::spawn_blocking(cx, move || {
            remembered_device::forget(store.as_ref(), &path)
        });
        cx.spawn(async move |this, cx| {
            let outcome = match work.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update(cx, |view, cx| {
                view.device_notice = Some(view.finish_forgetting(outcome));
                let remembered = view.remember_device;
                if let Some(settings) = &view.settings_view {
                    settings.update(cx, |settings, cx| {
                        settings.set_device_remembered(remembered, cx)
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Turns the remembered device off once its entry is deleted, so the credential store is no
    /// longer consulted, and says how it went.
    fn finish_forgetting(&mut self, deleted: Result<(), String>) -> DeviceNotice {
        if let Err(reason) = deleted {
            return DeviceNotice::failure(format!(
                "Could not forget this device, its entry is still in the credential store. {reason}"
            ));
        }
        match remembered_device::set_enabled(false) {
            Ok(()) => {
                self.remember_device = false;
                DeviceNotice::info(
                    "This device is forgotten. The passkey is needed to unlock next time.",
                )
            }
            Err(error) => DeviceNotice::failure(format!(
                "The entry was removed from the credential store but the setting was not updated, \
                 so the passkey is still needed to unlock. {error}"
            )),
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

    pub fn backend(&self) -> &BackendState {
        &self.backend
    }

    pub fn sidebar_collapsed(&self) -> bool {
        self.settings.window().sidebar_collapsed
    }

    pub fn inspector_collapsed(&self) -> bool {
        self.settings.window().inspector_collapsed
    }

    pub fn theme_mode(&self) -> ThemeMode {
        self.settings.theme_mode()
    }

    /// Switches the theme and saves the choice.
    pub fn set_theme_mode(&mut self, mode: ThemeMode, window: &Window, cx: &mut Context<Self>) {
        self.settings.set_theme_mode(mode);
        self.settings.flush();
        theme::apply(mode, window, cx);
    }

    /// The operating system's light/dark preference changed. Only `System` mode follows it.
    fn system_appearance_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.settings.theme_mode() == ThemeMode::System {
            theme::apply(ThemeMode::System, window, cx);
        }
    }

    fn focus_pane(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || self.settings_view.is_some() {
            return;
        }
        let focus = match pane {
            Pane::Sidebar => {
                if self.sidebar_collapsed() {
                    self.toggle_sidebar(cx);
                }
                self.sidebar.read(cx).focus_handle(cx)
            }
            Pane::Messages => self.chat.read(cx).focus_handle(cx),
            Pane::Composer => self.chat.read(cx).composer_focus(cx),
            Pane::Inspector => {
                self.show_inspector(cx);
                self.inspector.read(cx).focus_handle(cx)
            }
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) {
            return;
        }
        self.settings
            .edit_window(|window| window.sidebar_collapsed = !window.sidebar_collapsed);
        self.settings.flush();
        cx.notify();
    }

    pub fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) {
            return;
        }
        self.settings
            .edit_window(|window| window.inspector_collapsed = !window.inspector_collapsed);
        self.settings.flush();
        cx.notify();
    }

    /// Persists the side pane widths once a drag ends. A collapsed pane measures zero, so it keeps
    /// the width it had.
    fn save_pane_widths(&mut self, panes: &Entity<ResizableState>, cx: &mut Context<Self>) {
        let sizes = panes.read(cx).sizes().clone();
        let measured = |panel: usize, collapsed: bool| {
            sizes
                .get(panel)
                .filter(|size| !collapsed && **size > px(0.))
                .map(|size| size.as_f32().round())
        };
        self.settings.edit_window(|window| {
            if let Some(width) = measured(SIDEBAR_PANEL, window.sidebar_collapsed) {
                window.sidebar_width = width;
            }
            if let Some(width) = measured(INSPECTOR_PANEL, window.inspector_collapsed) {
                window.inspector_width = width;
            }
        });
        self.settings.flush();
    }

    fn window_bounds_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.record_geometry(window) {
            self.pending_geometry_save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(GEOMETRY_SAVE_DELAY).await;
                this.update(cx, |view, _| view.settings.flush()).ok();
            }));
        }
    }

    fn save_geometry_now(&mut self, window: &Window) {
        self.record_geometry(window);
        self.settings.flush();
    }

    /// Whether the window may close now; `quit` says the app quits with it. Once a data
    /// directory has been unlocked, the first request takes the end-of-session backup instead and
    /// closes when it is written. A backup that fails keeps the window open with a notice, and
    /// the next request closes without one. A request while the backup is still being written
    /// closes at once, so a slow backup never holds the app open.
    fn close_requested(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.save_geometry_now(window);
        match self.close_backup {
            CloseBackup::NotStarted if self.session.database.is_some() => {
                self.start_close_backup(quit, window, cx);
                false
            }
            CloseBackup::Running => {
                tracing::warn!(result = "abandoned", "app_view.close_backup");
                true
            }
            CloseBackup::NotStarted | CloseBackup::Attempted => true,
        }
    }

    /// Snapshots the open data directory with the backup settings `config.toml` holds now, as
    /// 3.x did after a session, off the foreground thread.
    fn start_close_backup(&mut self, quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data_dir) = self
            .session
            .directory
            .as_ref()
            .map(|directory| directory.path().to_path_buf())
        else {
            return;
        };
        let backup = match adamantine_config::load() {
            Ok(config) => config.backup,
            Err(error) => {
                self.close_backup_failed(&data_dir, error.to_string(), cx);
                return;
            }
        };
        self.close_backup = CloseBackup::Running;
        self.device_notice = Some(DeviceNotice::info("Taking a backup before closing…"));
        cx.notify();
        let keys = self.session.keys.clone();
        let snapshot_dir = data_dir.clone();
        let work = tokio_bridge::spawn_blocking(cx, move || {
            session_backup::snapshot_session(&snapshot_dir, keys.as_ref(), &backup)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match work.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update_in(cx, |view, window, cx| match outcome {
                Ok(backup) => {
                    tracing::info!(data_dir = %data_dir.display(), outcome = ?backup, "app_view.close_backup");
                    view.close_backup = CloseBackup::Attempted;
                    window.remove_window();
                    if quit {
                        cx.quit();
                    }
                }
                Err(error) => view.close_backup_failed(&data_dir, error, cx),
            })
            .ok();
        })
        .detach();
    }

    fn close_backup_failed(&mut self, data_dir: &Path, error: String, cx: &mut Context<Self>) {
        tracing::error!(data_dir = %data_dir.display(), error = %error, "app_view.close_backup");
        self.close_backup = CloseBackup::Attempted;
        self.device_notice = Some(DeviceNotice::failure(format!(
            "The backup taken on closing failed: {error} Close the window again to quit without it."
        )));
        cx.notify();
    }

    /// Copies the window's restored geometry into the settings. Maximised and fullscreen windows
    /// are skipped so they do not overwrite the size to restore to. Returns whether it changed.
    fn record_geometry(&mut self, window: &Window) -> bool {
        let WindowBounds::Windowed(bounds) = window.window_bounds() else {
            return false;
        };
        self.settings.edit_window(|saved| {
            saved.width = bounds.size.width.as_f32().round();
            saved.height = bounds.size.height.as_f32().round();
            saved.x = Some(bounds.origin.x.as_f32().round());
            saved.y = Some(bounds.origin.y.as_f32().round());
        })
    }

    /// Re-reads `config.toml`, rebuilds the request client from the effective settings and shows
    /// them in the settings view and the inspector. A file that no longer parses keeps the
    /// previous settings and says why.
    fn refresh_effective_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match settings::load_effective_settings(&self.environment, &self.flags) {
            Ok(effective) => {
                self.client = Some(effective.connection().build_client());
                self.effective = Some(effective);
                self.connect_chat(cx);
                self.publish_settings(window, cx);
            }
            Err(error) => {
                tracing::error!(error = %error, "app_view.settings_load");
                if self.client.is_none() {
                    self.chat
                        .update(cx, |chat, cx| chat.disconnect(error.to_string(), cx));
                }
                self.show_settings_error(error.to_string(), cx);
            }
        }
    }

    fn publish_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(effective) = self.effective.clone() else {
            return;
        };
        let sampling = effective.sampling.clone();
        self.inspector
            .read(cx)
            .sampling()
            .clone()
            .update(cx, |editor, cx| editor.show(sampling, window, cx));
        if let Some(view) = self.settings_view.clone() {
            let mode = self.settings.theme_mode();
            view.update(cx, |view, cx| view.show(effective, mode, window, cx));
        }
    }

    fn show_settings_error(&mut self, message: String, cx: &mut Context<Self>) {
        match &self.settings_view {
            Some(view) => view.update(cx, |view, cx| view.fail(message, cx)),
            None => self
                .sidebar
                .update(cx, |sidebar, cx| sidebar.fail(message, cx)),
        }
    }

    /// Saves `change` and shows the result, or says why it was refused and puts the saved value
    /// back in the field it came from.
    fn apply_setting(
        &mut self,
        change: SettingChange,
        editor: SettingsEditor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = settings::write_settings(&self.environment, &self.flags, &[change]);
        let refusal = outcome.as_ref().err().map(ToString::to_string);
        if let Some(message) = &refusal {
            tracing::warn!(error = %message, "app_view.settings_write");
        }
        self.clear_settings_errors(cx);
        self.refresh_effective_settings(window, cx);
        match (refusal, editor) {
            (Some(message), SettingsEditor::SettingsView) => self.show_settings_error(message, cx),
            (Some(message), SettingsEditor::Inspector) => {
                self.inspector
                    .read(cx)
                    .sampling()
                    .clone()
                    .update(cx, |editor, cx| editor.fail(message, cx));
            }
            (None, _) => {}
        }
    }

    fn clear_settings_errors(&mut self, cx: &mut Context<Self>) {
        self.inspector
            .read(cx)
            .sampling()
            .clone()
            .update(cx, |editor, cx| editor.clear_error(cx));
        if let Some(view) = &self.settings_view {
            view.update(cx, |view, cx| view.clear_error(cx));
        }
    }

    fn sampling_event(
        &mut self,
        event: SamplingEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SamplingEvent::Change(change) = event;
        self.apply_setting(change, SettingsEditor::Inspector, window, cx);
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || self.settings_view.is_some() {
            return;
        }
        if self.effective.is_none() {
            self.refresh_effective_settings(window, cx);
        }
        if self.effective.is_none() {
            return;
        }
        let view = cx.new(|cx| SettingsView::new(window, cx));
        self._settings_subscription = Some(cx.subscribe_in(
            &view,
            window,
            |app, _, event: &SettingsEvent, window, cx| {
                app.settings_event(event.clone(), window, cx);
            },
        ));
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let remembered = self.remember_device;
        view.update(cx, |view, cx| view.set_device_remembered(remembered, cx));
        self.settings_view = Some(view);
        self.publish_settings(window, cx);
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_view = None;
        self._settings_subscription = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn settings_event(
        &mut self,
        event: SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SettingsEvent::Change(change) => {
                self.apply_setting(change, SettingsEditor::SettingsView, window, cx);
            }
            SettingsEvent::ThemeMode(mode) => {
                self.set_theme_mode(mode, window, cx);
                self.publish_settings(window, cx);
            }
            SettingsEvent::TestConnection => self.test_connection(window, cx),
            SettingsEvent::ForgetThisDevice => self.forget_this_device(cx),
            SettingsEvent::Close => self.close_settings(window, cx),
        }
    }

    /// Probes the backend with the saved settings on the tokio runtime and shows the report in
    /// the settings view.
    fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(client), Some(view)) = (self.client.clone(), self.settings_view.clone()) else {
            return;
        };
        view.update(cx, |view, cx| view.begin_connection_test(cx));
        let url = format!("{}/models", client.base_url());
        let work = tokio_bridge::spawn(cx, async move { probes::test_connection(&client).await });
        cx.spawn_in(window, async move |_, cx| {
            let report = work.await.unwrap_or_else(|error| ConnectionReport::Failed {
                url,
                reason: error.to_string(),
            });
            view.update(cx, |view, cx| view.finish_connection_test(report, cx));
        })
        .detach();
    }

    /// Runs the application crate's startup probes against `client` on the tokio runtime and
    /// folds each event into [`BackendState`] as it arrives. The task completes once the probes
    /// have emitted everything and closed their channel.
    pub fn probe_backend(&mut self, client: ApiClient, cx: &mut Context<Self>) -> Task<()> {
        let (events_tx, mut events_rx) = mpsc::channel(PROBE_EVENT_CAPACITY);
        let (tokenizer_tx, _tokenizer_rx) = mpsc::channel(TOKENIZER_UPDATE_CAPACITY);
        // The probes call `tokio::spawn`, so they must be started from inside the runtime.
        // Template matching is skipped (`true`) because the root view manages no instruct presets.
        let launched = tokio_bridge::spawn(cx, async move {
            probes::spawn_startup_probes(client, tokenizer_tx, events_tx, true, String::new());
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = launched.await {
                tracing::error!(error = %error, "app_view.probe_launch");
                let reason = error.to_string();
                this.update(cx, |view, cx| {
                    view.backend.model = ModelStatus::Failed(reason);
                    cx.notify();
                })
                .ok();
                return;
            }
            while let Some(event) = events_rx.recv().await {
                let applied = this.update(cx, |view, cx| view.apply_startup_event(event, cx));
                if applied.is_err() {
                    return;
                }
            }
        })
    }

    fn apply_startup_event(&mut self, event: StartupEvent, cx: &mut Context<Self>) {
        match event {
            StartupEvent::ModelFetched(Ok(name)) => self.backend.model = ModelStatus::Ready(name),
            StartupEvent::ModelFetched(Err(reason)) => {
                self.backend.model = ModelStatus::Failed(reason);
            }
            StartupEvent::ServerContextSize(size) => {
                self.backend.context_size = Some(size);
                self.connect_chat(cx);
            }
            StartupEvent::TokenizerReloaded(counter) => {
                self.token_counter = Some(counter);
                self.connect_chat(cx);
            }
            StartupEvent::TemplateMatch { .. } => {}
        }
        cx.notify();
    }
}

impl AppView {
    fn render_layout(&self, cx: &mut Context<Self>) -> AnyElement {
        let layout = self.settings.window();
        let sidebar = resizable_panel()
            .size(px(layout.sidebar_width))
            .size_range(SIDEBAR_WIDTH_RANGE)
            .fixed()
            .visible(!layout.sidebar_collapsed)
            .child(self.sidebar.clone());
        let chat = resizable_panel()
            .size_range(CHAT_MIN_WIDTH..Pixels::MAX)
            .child(self.chat.clone());
        let inspector = resizable_panel()
            .size(px(layout.inspector_width))
            .size_range(INSPECTOR_WIDTH_RANGE)
            .fixed()
            .visible(!layout.inspector_collapsed)
            .child(self.inspector.clone());
        let panes = h_resizable("main-panes")
            .with_state(&self.panes)
            .child(sidebar)
            .child(chat)
            .child(inspector);
        v_flex()
            .size_full()
            .children(
                self.update_notice()
                    .map(|release| update_notice::render(release, cx)),
            )
            .child(div().flex_1().min_h_0().child(panes))
            .into_any_element()
    }
}

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.screen {
            Screen::FirstRun(screen) => screen.clone().into_any_element(),
            Screen::Unlock(screen) => screen.clone().into_any_element(),
            Screen::Error(screen) => screen.clone().into_any_element(),
            Screen::Main => match &self.settings_view {
                Some(settings) => settings.clone().into_any_element(),
                None => self.render_layout(cx),
            },
        };
        let root_focus = self.focus_handle.clone();
        let ring = cx.theme().ring;
        let focus_outline = gpui::canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, _| {
                if root_focus.is_focused(window) {
                    let mut outline = gpui::outline(bounds, ring, gpui::BorderStyle::default());
                    outline.border_widths = gpui::Edges::all(px(2.));
                    window.paint_quad(outline);
                }
            },
        )
        .absolute()
        .inset_0();
        div()
            .id("app-view")
            .role(gpui::Role::Group)
            .aria_label("Adamantine Chat")
            .key_context(APP_CONTEXT)
            .on_action(cx.listener(|view, _: &FocusSidebar, window, cx| {
                view.focus_pane(Pane::Sidebar, window, cx);
            }))
            .on_action(cx.listener(|view, _: &FocusMessages, window, cx| {
                view.focus_pane(Pane::Messages, window, cx);
            }))
            .on_action(cx.listener(|view, _: &FocusComposer, window, cx| {
                view.focus_pane(Pane::Composer, window, cx);
            }))
            .on_action(cx.listener(|view, _: &FocusInspector, window, cx| {
                view.focus_pane(Pane::Inspector, window, cx);
            }))
            .on_action(cx.listener(|view, _: &Escape, _, cx| {
                if view.chat.read(cx).is_generating() {
                    view.chat.update(cx, |chat, cx| chat.stop_generation(cx));
                } else {
                    cx.propagate();
                }
            }))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|view, _: &ToggleSidebar, _, cx| view.toggle_sidebar(cx)))
            .on_action(cx.listener(|view, _: &ToggleInspector, _, cx| view.toggle_inspector(cx)))
            .on_action(cx.listener(|view, _: &OpenSettings, window, cx| {
                view.open_settings(window, cx);
            }))
            .on_action(cx.listener(|view, _: &OpenPalette, window, cx| {
                view.open_palette(window, cx);
            }))
            .on_action(cx.listener(|view, _: &ForgetThisDevice, _, cx| view.forget_this_device(cx)))
            .size_full()
            .relative()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                v_flex()
                    .size_full()
                    .children(
                        self.device_notice
                            .as_ref()
                            .map(|notice| device_notice::render(notice, cx)),
                    )
                    .child(div().flex_1().min_h_0().child(content)),
            )
            .child(focus_outline)
    }
}
