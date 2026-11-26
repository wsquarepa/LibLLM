//! The root view: the screens that open the data directory, then the three-pane layout, its
//! persisted state, and the connection to the application crate's backend probes.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use adamantine_app::data_dir::{
    self, DataDirError, DataDirState, Database, OpenedDataDir, UnlockError,
};
use adamantine_app::probes::{self, StartupEvent};
use adamantine_app::unlock::KeySet;
use adamantine_core::config::{Config, ThemeMode};
use adamantine_protocol::client::ApiClient;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, IntoElement, KeyBinding, Pixels, Render,
    Subscription, Task, Window, WindowBounds, actions, div, prelude::*, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::resizable::{
    ResizablePanelEvent, ResizableState, h_resizable, resizable_panel,
};
use tokio::sync::mpsc;

use crate::launch::{self, Failure, Startup};
use crate::panes::{ChatPane, InspectorPane, SidebarPane};
use crate::screens::{
    ErrorScreen, FirstRunScreen, ScreenEvent, UnlockScreen, WRONG_PASSKEY_MESSAGE,
};
use crate::settings::Settings;
use crate::single_instance;
use crate::theme;
use crate::tokio_bridge;

actions!(adamantine, [ToggleSidebar, ToggleInspector]);

const KEY_CONTEXT: &str = "AppView";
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

/// Binds the pane toggles: ctrl-b (cmd-b on macOS) for the sidebar and ctrl-alt-b (cmd-alt-b)
/// for the inspector.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(TOGGLE_SIDEBAR_KEYS, ToggleSidebar, Some(KEY_CONTEXT)),
        KeyBinding::new(TOGGLE_INSPECTOR_KEYS, ToggleInspector, Some(KEY_CONTEXT)),
    ]);
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ModelStatus {
    #[default]
    Pending,
    Ready(String),
    Failed(String),
}

/// What the last backend probe reported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackendState {
    pub model: ModelStatus,
    pub context_size: Option<usize>,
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

pub struct AppView {
    screen: Screen,
    session: Session,
    retry_dir: Option<PathBuf>,
    backend: BackendState,
    settings: Settings,
    focus_handle: FocusHandle,
    panes: Entity<ResizableState>,
    sidebar: Entity<SidebarPane>,
    chat: Entity<ChatPane>,
    inspector: Entity<InspectorPane>,
    pending_geometry_save: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
    _screen_subscription: Option<Subscription>,
    _focus_requests: Option<Task<()>>,
}

impl AppView {
    pub fn new(
        config: Config,
        startup: Startup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panes = cx.new(|_| ResizableState::default());
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |view, _| view.save_geometry_now(window))
                .ok();
            true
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
        theme::apply(config.appearance.theme_mode, window, cx);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut view = Self {
            screen: Screen::Main,
            session: Session::default(),
            retry_dir: None,
            backend: BackendState::default(),
            settings: Settings::new(config),
            focus_handle,
            panes,
            sidebar: cx.new(|_| SidebarPane),
            chat: cx.new(|_| ChatPane),
            inspector: cx.new(|_| InspectorPane),
            pending_geometry_save: None,
            _subscriptions: subscriptions,
            _screen_subscription: None,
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

    pub fn data_dir(&self) -> Option<&Path> {
        self.session.directory.as_ref().map(OpenedDataDir::path)
    }

    fn start(&mut self, startup: Startup, window: &mut Window, cx: &mut Context<Self>) {
        match startup {
            Startup::Ready(directory) => self.begin(directory, window, cx),
            Startup::Failed(failure) => self.show_failure(failure, window, cx),
            Startup::FocusedRunningInstance => cx.quit(),
        }
    }

    /// Brings this window to the front whenever a second launch asks. Not being able to listen
    /// costs only that convenience, so it is logged and the app carries on.
    fn serve_focus_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.data_dir().map(Path::to_path_buf) else {
            return;
        };
        let mut requests = match single_instance::listen(&path) {
            Ok(requests) => requests,
            Err(error) => {
                tracing::warn!(error = %error, "app_view.single_instance");
                return;
            }
        };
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
    fn begin(&mut self, directory: OpenedDataDir, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.allow_writes();
        self.settings.flush();
        let state = directory.state();
        let path = directory.path().to_path_buf();
        self.session.directory = Some(directory);
        self.serve_focus_requests(window, cx);
        match state {
            DataDirState::FirstRun => {
                let screen = cx.new(|cx| FirstRunScreen::new(window, cx));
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
                let screen = cx.new(|cx| UnlockScreen::new(window, cx));
                self._screen_subscription = Some(cx.subscribe_in(
                    &screen,
                    window,
                    |view, screen, event: &ScreenEvent, window, cx| {
                        if *event == ScreenEvent::Unlock {
                            view.submit_unlock(screen, window, cx);
                        }
                    },
                ));
                self.screen = Screen::Unlock(screen);
            }
            DataDirState::Plaintext => match data_dir::open_plaintext(&path) {
                Ok(database) => self.show_layout(database, None, window, cx),
                Err(error) => self.show_failure(Failure::fatal(error.to_string()), window, cx),
            },
        }
        cx.notify();
    }

    fn show_failure(&mut self, failure: Failure, window: &mut Window, cx: &mut Context<Self>) {
        let can_retry = failure.retry_dir.is_some();
        self.retry_dir = failure.retry_dir;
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
        self._screen_subscription = None;
        self.screen = Screen::Main;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Tries to take the data directory again after a failure the user can wait out.
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dir) = self.retry_dir.clone() {
            let startup = launch::acquire(&dir);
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
        let passkey = screen.update(cx, |screen, cx| screen.take_passkey(window, cx));
        let work = tokio_bridge::spawn_blocking(cx, move || data_dir::unlock(&path, passkey));
        let screen = screen.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match work.await {
                Ok(result) => result.map_err(|error| match error {
                    UnlockError::WrongPasskey => WRONG_PASSKEY_MESSAGE.to_owned(),
                    other => other.to_string(),
                }),
                Err(error) => Err(error.to_string()),
            };
            this.update_in(cx, |view, window, cx| match outcome {
                Ok((database, keys)) => view.show_layout(database, Some(keys), window, cx),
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
            ScreenEvent::Unlock | ScreenEvent::Retry => {}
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
        let Some(passkey) = screen.update(cx, |screen, cx| screen.take_new_passkey(window, cx))
        else {
            return;
        };
        let work =
            tokio_bridge::spawn_blocking(cx, move || data_dir::set_up_passkey(&path, passkey));
        let screen = screen.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match work.await {
                Ok(result) => result.map_err(|error: DataDirError| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update_in(cx, |view, window, cx| match outcome {
                Ok((database, keys)) => view.show_layout(database, Some(keys), window, cx),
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
            StartupEvent::ServerContextSize(size) => self.backend.context_size = Some(size),
            StartupEvent::TokenizerReloaded(_) | StartupEvent::TemplateMatch { .. } => {}
        }
        cx.notify();
    }
}

impl AppView {
    fn render_layout(&self) -> AnyElement {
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
        h_resizable("main-panes")
            .with_state(&self.panes)
            .child(sidebar)
            .child(chat)
            .child(inspector)
            .into_any_element()
    }
}

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.screen {
            Screen::FirstRun(screen) => screen.clone().into_any_element(),
            Screen::Unlock(screen) => screen.clone().into_any_element(),
            Screen::Error(screen) => screen.clone().into_any_element(),
            Screen::Main => self.render_layout(),
        };
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|view, _: &ToggleSidebar, _, cx| view.toggle_sidebar(cx)))
            .on_action(cx.listener(|view, _: &ToggleInspector, _, cx| view.toggle_inspector(cx)))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(content)
    }
}
