//! The root view: the three-pane layout, its persisted state, and the connection to the
//! application crate's backend probes.

use std::ops::Range;
use std::time::Duration;

use adamantine_app::probes::{self, StartupEvent};
use adamantine_core::config::{Config, ThemeMode};
use adamantine_protocol::client::ApiClient;
use gpui::{
    App, Context, Entity, FocusHandle, IntoElement, KeyBinding, Pixels, Render, Subscription, Task,
    Window, WindowBounds, actions, div, prelude::*, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::resizable::{
    ResizablePanelEvent, ResizableState, h_resizable, resizable_panel,
};
use tokio::sync::mpsc;

use crate::panes::{ChatPane, InspectorPane, SidebarPane};
use crate::settings::Settings;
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

pub struct AppView {
    backend: BackendState,
    settings: Settings,
    focus_handle: FocusHandle,
    panes: Entity<ResizableState>,
    sidebar: Entity<SidebarPane>,
    chat: Entity<ChatPane>,
    inspector: Entity<InspectorPane>,
    pending_geometry_save: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AppView {
    pub fn new(config: Config, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        Self {
            backend: BackendState::default(),
            settings: Settings::new(config),
            focus_handle,
            panes,
            sidebar: cx.new(|_| SidebarPane),
            chat: cx.new(|_| ChatPane),
            inspector: cx.new(|_| InspectorPane),
            pending_geometry_save: None,
            _subscriptions: subscriptions,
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
        self.settings
            .edit_window(|window| window.sidebar_collapsed = !window.sidebar_collapsed);
        self.settings.flush();
        cx.notify();
    }

    pub fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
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

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|view, _: &ToggleSidebar, _, cx| view.toggle_sidebar(cx)))
            .on_action(cx.listener(|view, _: &ToggleInspector, _, cx| view.toggle_inspector(cx)))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                h_resizable("main-panes")
                    .with_state(&self.panes)
                    .child(sidebar)
                    .child(chat)
                    .child(inspector),
            )
    }
}
