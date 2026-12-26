//! The root view: the screens that open the data directory, then the three-pane layout, its
//! persisted state, and the connection to the application crate's backend probes.

mod age_redraw;
mod backend;
mod backup_index;
mod backups;
mod chain_passkey;
mod characters;
mod closing;
mod database_export;
mod database_loan;
mod database_replace;
mod export;
pub(crate) mod feedback;
mod fork;
mod global_presets;
mod hourly_backup;
mod import;
mod layout;
mod library;
mod library_changes;
mod library_questions;
mod macros;
mod message_search;
mod modals;
mod new_chat;
mod os_sign_in;
mod passkey_change;
mod presets;
mod rebuild_index;
mod remembered_device;
mod restore;
mod roles;
mod row_operation;
mod sampling_presets;
mod server_template;
mod sessions;
mod settings;
mod settings_failures;
mod system_prompts;
mod themes;
mod title_bar;
mod turn_prompt_preview;
mod unlock;
mod updates;
mod verify;
mod window_geometry;
mod work;
mod world_book_chip;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::backup_points::IndexUnavailable;
use adamantine_app::conversation_export::RangeEnd;
use adamantine_app::data_dir::{OpenedDataDir, OpeningReport};
use adamantine_app::data_operation::DataOperations;
use adamantine_app::display::DisplaySettings;
use adamantine_app::file_summarizer::SummariesInFlight;
use adamantine_app::settings::Connection;
use adamantine_app::theme_store::ThemeStore;
use adamantine_app::update_check::{NewerRelease, UpdateCheck};
use adamantine_core::config::{Config, RESERVED_THEME_NAMES};
use adamantine_core::crypto::KeySet;
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::db::Database;
use gpui::{
    AnyWindowHandle, Context, DragMoveEvent, Entity, ExternalPaths, FocusHandle, IntoElement,
    Render, Subscription, Task, WeakEntity, Window, actions, div, prelude::*,
};
use gpui_component::dialog::DialogId;
use gpui_component::input::Escape;
use gpui_component::resizable::{ResizablePanelEvent, ResizableState};
use gpui_component::{ActiveTheme as _, WindowExt as _, v_flex};

pub use self::backend::{BackendState, ModelStatus};
pub use self::closing::CLOSE_WITHOUT_BACKUP_SELECTOR;
use self::closing::Closing;
pub use self::database_loan::LOAN_PROGRESS_SELECTOR;
pub use self::feedback::{
    BACKUP_INDEX_SETTINGS_SELECTOR, FEEDBACK_CLOSE_SELECTOR, FEEDBACK_DETAILS_SELECTOR,
    FEEDBACK_MESSAGE_SELECTOR, FEEDBACK_REPORT_COPY_SELECTOR, FEEDBACK_REPORT_SELECTOR,
    FEEDBACK_REVEAL_SELECTOR, FEEDBACK_TOAST_SELECTOR, FeedbackText, MACROS_MIGRATED_SELECTOR,
    REGEX_RULES_SKIPPED_SELECTOR, REMEMBERED_DEVICE_SETTINGS_SELECTOR, observe_feedback_text,
    observe_path_reveals,
};
use self::hourly_backup::HourlyBackupTimer;
use self::message_search::MessageToReveal;
use self::modals::OpenModal;
pub use self::os_sign_in::POLKIT_NOT_RELOADED;
use self::presets::StoredLibrary;
use self::rebuild_index::PendingRebuild;
use self::restore::PendingDiscard;
use self::row_operation::RunningRowOperation;
use self::server_template::ServerTemplate;
use self::sessions::{OpenSession, Opening};
use self::settings_failures::SettingsFailures;
pub use self::title_bar::{TOGGLE_SIDEBAR_SELECTOR, WORDMARK_SELECTOR};
use self::work::Work;
use crate::chat_view::{ChatView, ChatViewEvent};
use crate::composer_chips::ChipEvent;
use crate::field_menu::FieldMenu;
use crate::keyboard::{APP_CONTEXT, FocusComposer, FocusMessages, FocusSidebar, Pane, SearchChats};
use crate::launch::{Startup, Target};
use crate::library::turn_prompt_preview::TurnPromptPreviewPane;
use crate::open_dialogs::lies_beneath_dialogs;
use crate::portrait::PortraitCache;
use crate::screens::{ErrorScreen, FirstRunScreen, UnlockScreen};
use crate::settings::SettingsStore;
use crate::settings_modal::{OsSignIn, Section};
use crate::sidebar::{Sidebar, SidebarEvent};
use crate::single_instance::FocusAvailability;
use crate::startup::ProcessInputs;
use crate::theme::{self, CustomThemes, Fallback};

actions!(
    adamantine,
    [
        ToggleSidebar,
        OpenSettings,
        OpenCommandDrawer,
        AttachFiles,
        ForgetThisDevice,
        Quit
    ]
);

/// `KeyBinding::new` takes explicit modifiers, so the platform's primary modifier is chosen here.
pub const TOGGLE_SIDEBAR_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-b"
} else {
    "ctrl-b"
};

pub const OPEN_SETTINGS_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-,"
} else {
    "ctrl-,"
};

pub const OPEN_COMMAND_DRAWER_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-k"
} else {
    "ctrl-k"
};

/// Attaches files to the composer's draft through the platform's dialog (ADR-0011).
pub const ATTACH_FILES_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-o"
} else {
    "ctrl-o"
};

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

/// What the window shows while opening the directory and after it opens.
pub enum Screen {
    FirstRun(Entity<FirstRunScreen>),
    Unlock(Entity<UnlockScreen>),
    Error(Entity<ErrorScreen>),
    Opening,
    Main,
}

/// The directory this process has open: its writer lock, and once past the unlock screen, the
/// database and (for an encrypted directory) the keys. The lock is held as long as this lives.
#[derive(Default)]
struct Session {
    opening: Option<Arc<OpenedDataDir>>,
    open: Option<OpenDirectory>,
    /// The presets and regex rules of the database, set when it is.
    library: Option<StoredLibrary>,
}

struct OpenDirectory {
    directory: Arc<OpenedDataDir>,
    database: Database,
    keys: Option<KeySet>,
    /// The file summaries being made for this database. One still under way when the database is
    /// lent is not for the one that comes back.
    file_summaries: SummariesInFlight,
}

impl Session {
    fn directory(&self) -> Option<&Arc<OpenedDataDir>> {
        self.open.as_ref().map(|open| &open.directory)
    }
}

pub struct AppView {
    screen: Screen,
    session: Session,
    retry: Option<Target>,
    backend: BackendState,
    settings: Entity<SettingsStore>,
    theme_store: ThemeStore,
    /// The custom themes, as read at startup and again on each change to the themes folder.
    themes: CustomThemes,
    /// Reads the themes folder again on each change the store reports, while it is watched.
    theme_watch: Option<Task<()>>,
    /// The configured theme the window shows a built-in in place of, as its toast says.
    theme_fallback: Option<Fallback>,
    /// The theme editor's draft, which the window shows in place of the configured theme while
    /// the editor is open.
    theme_preview: Option<serde_json::Map<String, serde_json::Value>>,
    /// The turn prompt preview panes that asked for a render, asked again when what the current
    /// chat would send changes.
    turn_prompt_previews: Vec<WeakEntity<TurnPromptPreviewPane>>,
    update_check: UpdateCheck,
    update_status: UpdateStatus,
    process: ProcessInputs,
    /// The counter the server's tokenizer probe chose, once it has answered.
    token_counter: Option<TokenCounter>,
    /// The connection the latest probe asked about. `None` until `config.toml` is read with the
    /// directory open.
    probed_connection: Option<Connection>,
    /// The startup config error to restore over the composer after reconnect attempts.
    settings_load_error: Option<String>,
    /// What failed since Settings was last open, as its toast says.
    settings_failures: SettingsFailures,
    /// Applies what the latest probe reports. Replacing it closes the replaced probe's
    /// channels, so nothing a former server reports is applied.
    probe: Option<Task<()>>,
    /// The Server template match.
    server_template: ServerTemplate,
    /// The modals open, each over the one before: at most one, or the Library over the new-chat
    /// wizard, which chooses what is made there.
    modals: Vec<OpenModal>,
    remembered_device_problem: Option<unlock::RememberedProblem>,
    /// What opening the database left for the user to hear and they have not been told yet.
    opening_reports: Vec<OpeningReport>,
    /// Reads or changes what the open Settings' OS sign-in row shows. Replacing it drops what
    /// the one before would still have shown.
    os_sign_in_work: Option<Task<()>>,
    /// What the OS sign-in row showed last, kept so that a Settings opened while it is busy
    /// shows the work still running.
    os_sign_in: OsSignIn,
    /// The attempt to open the directory under way. Dropping it gives up on it.
    attempt: Option<Arc<unlock::Attempt>>,
    /// Held by the one attempt that opens the database.
    opening_turns: Arc<tokio::sync::Mutex<()>>,
    focus_handle: FocusHandle,
    _beneath_dialogs: Rc<Cell<bool>>,
    field_menu: Entity<FieldMenu>,
    panes: Entity<ResizableState>,
    open: Option<OpenSession>,
    /// What the reading of the sessions under way opens, if one is.
    sessions_opening: Option<Opening>,
    /// The session whose deletion was confirmed in the sidebar, until a listing without it is
    /// shown.
    deleted_row: Option<String>,
    /// The message a jump to a search hit focuses once its session is shown.
    message_to_reveal: Option<MessageToReveal>,
    /// The session created for the composer's draft, which is sent once that session is shown.
    session_for_draft: Option<String>,
    /// The session whose preset the Sampling preset chip was last asked to show.
    sampling_chip_session: Option<String>,
    /// The session whose prompts the Prompt chip was last asked to show.
    prompt_chip_session: Option<String>,
    /// Keeps a Macro submission's lookup waiting while a test holds it.
    macro_lookup_gate: Option<macros::LookupGate>,
    /// The session whose attached books the World books chip was last asked to show.
    world_book_chip_session: Option<String>,
    /// The folder of the last export saved in this run, where every export's dialog opens.
    last_export_folder: Option<PathBuf>,
    display: Arc<DisplaySettings>,
    sidebar: Entity<Sidebar>,
    portraits: PortraitCache,
    chat: Entity<ChatView>,
    pending_geometry_save: Option<Task<()>>,
    closing: Closing,
    /// The reads and writes under way.
    work: Work,
    /// The one data operation that may run at a time.
    data_operations: DataOperations,
    /// Shows the latest read of the backup points in Settings. Replacing it drops what the
    /// read before would still have shown.
    backup_points_reading: Option<Task<()>>,
    /// Why the backup index cannot open, from the last open that failed so, until an open
    /// succeeds or fails for another reason.
    backup_index_unavailable: Option<IndexUnavailable>,
    /// The window this view fills, for feedback raised or withdrawn from where no `Window` is at
    /// hand.
    window: AnyWindowHandle,
    /// Runs the hourly backup while the directory is unlocked.
    hourly_backup: Option<HourlyBackupTimer>,
    /// The long data operation that runs from a row of Settings, if any.
    row_operation: Option<RunningRowOperation>,
    /// A rebuilt index with fewer points than the index lists, while its confirmation is open.
    pending_rebuild: Option<PendingRebuild>,
    /// A restore the lost data guard refused, while the question about discarding is open.
    pending_discard: Option<PendingDiscard>,
    /// What covers the window while the database is lent to a worker and it takes no input.
    loan_progress: Option<DialogId>,
    /// The files dragged from the platform, while they are over the window.
    file_drag: Option<ExternalPaths>,
    _subscriptions: Vec<Subscription>,
    _screen_subscription: Option<Subscription>,
    focus_availability: Option<FocusAvailability>,
    focus_requests: Option<Task<()>>,
    _age_redraws: Task<()>,
}

impl AppView {
    pub(crate) fn new(
        config: Config,
        startup: Startup,
        update_check: UpdateCheck,
        process: ProcessInputs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panes = cx.new(|cx| layout::panes(config.window.sidebar_width, cx));
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |view, cx| view.close_requested(window, cx))
                .unwrap_or(true)
        });
        window_geometry::add_shadow_to_opened_size(window);
        let subscriptions = vec![
            cx.subscribe(&panes, |view, panes, _: &ResizablePanelEvent, cx| {
                view.save_sidebar_width(&panes, cx);
            }),
            cx.on_app_quit(|view, cx| view.app_quitting(cx)),
            cx.observe_window_bounds(window, |view, window, cx| {
                view.window_bounds_changed(window, cx);
            }),
            cx.on_focus_lost(window, Self::focus_lost),
            window.observe_window_appearance({
                let this = cx.weak_entity();
                move |window, cx| {
                    this.update(cx, |view, cx| view.system_appearance_changed(window, cx))
                        .ok();
                }
            }),
        ];
        // Reading the theme files inline keeps the first frame from showing a built-in first;
        // they are few and small.
        let theme_store = ThemeStore::new(&adamantine_config::data_dir(), &RESERVED_THEME_NAMES);
        // Watching before the first read leaves no moment in which a change goes unseen.
        let theme_changes = theme_store.watch();
        let themes = theme::load_custom(theme_store.list(), cx);
        let theme_fallback = theme::apply(&config.appearance, &themes, window, cx);
        let sidebar = cx.new(|cx| Sidebar::new(window, cx));
        // The reasoning preset and the regex rules live in the database, so they join when the
        // directory opens.
        let display = Arc::new(DisplaySettings::new(&[], None));
        let chat = cx.new(|cx| ChatView::new(display.clone(), window, cx));
        chat.update(cx, |chat, cx| {
            settings::show_chat_settings(chat, &config, cx);
        });
        let settings = cx.new(|_| {
            let environment = process.environment.clone();
            SettingsStore::new(config, environment, adamantine_config::config_path())
        });
        let mut subscriptions = subscriptions;
        subscriptions.push(cx.subscribe_in(
            &sidebar,
            window,
            |view, _, event: &SidebarEvent, window, cx| {
                view.sidebar_event(event.clone(), window, cx)
            },
        ));
        let chips = chat.read(cx).chips().clone();
        subscriptions.push(
            cx.subscribe_in(&chips, window, |view, _, event: &ChipEvent, _, cx| {
                view.chip_event(event.clone(), cx)
            }),
        );
        subscriptions.push(cx.subscribe_in(
            &chat,
            window,
            |view, _, event: &ChatViewEvent, window, cx| match *event {
                ChatViewEvent::StartSession => view.create_session_for_draft(cx),
                ChatViewEvent::Stored => view.relist_sessions(cx),
                ChatViewEvent::Settled | ChatViewEvent::Condensed => view.refresh_open_session(cx),
                ChatViewEvent::Save(ref save) => view.save(save.clone(), cx),
                ChatViewEvent::SwitchBranch { node_id, direction } => {
                    view.switch_branch(node_id, direction, cx);
                }
                ChatViewEvent::Fork { node_id } => {
                    view.leave_session(window, cx, move |view, _, cx| {
                        view.fork_session(node_id, cx)
                    })
                }
                ChatViewEvent::Export { node_id, format } => {
                    if let Some(id) = view.open_session_id().map(str::to_owned) {
                        view.export_conversation(id, RangeEnd::Message(node_id), format, cx);
                    }
                }
                ChatViewEvent::OpenStartScreen => view.open_start_screen(window, cx),
                ChatViewEvent::ChooseCharacter => view.open_new_chat(window, cx),
                ChatViewEvent::TokenizerFailed => view.reprobe_backend(window, cx),
                ChatViewEvent::PromptChanged => view.refresh_turn_prompt_previews(cx),
                ChatViewEvent::Template(action) => {
                    view.template_banner_action(action, window, cx);
                }
                ChatViewEvent::RunMacro(ref invocation) => view.run_macro(invocation, cx),
                ChatViewEvent::NewMacro => view.open_new_macro(cx),
                ChatViewEvent::ReviewRoles => view.open_library(|_, _, _| {}, cx),
                ChatViewEvent::OpenConnectionSettings => {
                    view.open_settings(Section::Connection, window, cx);
                }
                ChatViewEvent::DisplayRead => view.display = view.chat.read(cx).display(),
            },
        ));
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut view = Self {
            screen: Screen::Main,
            session: Session::default(),
            retry: None,
            backend: BackendState::default(),
            last_export_folder: None,
            display,
            settings,
            theme_store,
            themes,
            theme_watch: None,
            theme_fallback,
            theme_preview: None,
            turn_prompt_previews: Vec::new(),
            update_check,
            update_status: UpdateStatus::NotStarted,
            process,
            token_counter: None,
            probed_connection: None,
            settings_load_error: None,
            settings_failures: SettingsFailures::default(),
            probe: None,
            server_template: ServerTemplate::default(),
            modals: Vec::new(),
            remembered_device_problem: None,
            opening_reports: Vec::new(),
            os_sign_in_work: None,
            os_sign_in: OsSignIn::default(),
            attempt: None,
            opening_turns: Arc::default(),
            _beneath_dialogs: lies_beneath_dialogs(&focus_handle, window, cx),
            field_menu: cx.new(|cx| FieldMenu::new(window, cx)),
            focus_handle,
            panes,
            open: None,
            sessions_opening: None,
            deleted_row: None,
            message_to_reveal: None,
            session_for_draft: None,
            sampling_chip_session: None,
            prompt_chip_session: None,
            macro_lookup_gate: None,
            world_book_chip_session: None,
            sidebar,
            portraits: PortraitCache::default(),
            chat,
            pending_geometry_save: None,
            closing: Closing::default(),
            work: Work::default(),
            data_operations: DataOperations::default(),
            backup_points_reading: None,
            backup_index_unavailable: None,
            window: window.window_handle(),
            hourly_backup: None,
            row_operation: None,
            pending_rebuild: None,
            pending_discard: None,
            loan_progress: None,
            file_drag: None,
            _subscriptions: subscriptions,
            _screen_subscription: None,
            focus_availability: None,
            focus_requests: None,
            _age_redraws: Self::redraw_ages(window, cx),
        };
        view.watch_themes(theme_changes, cx);
        view.start(startup, window, cx);
        view
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// What the attempts to open the directory take turns by, which each holds until it ends.
    #[doc(hidden)]
    pub fn opening_turns(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.opening_turns.clone()
    }

    /// The open database, once the directory is unlocked or was plaintext.
    #[doc(hidden)]
    pub fn database(&self) -> Option<&Database> {
        self.session.open.as_ref().map(|open| &open.database)
    }

    /// The keys of an unlocked encrypted directory.
    pub fn keys(&self) -> Option<&KeySet> {
        self.session
            .open
            .as_ref()
            .and_then(|open| open.keys.as_ref())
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
        self.session
            .directory()
            .or(self.session.opening.as_ref())
            .map(|directory| directory.path())
    }

    /// Leaves the open session for the start screen, unless the session of a message sent there is
    /// about to open, which would then be left empty.
    fn open_start_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session_for_draft.is_some() {
            self.focus_shown_chat(window, cx);
            return;
        }
        self.leave_session(window, cx, |view, window, cx| {
            if view.open.is_some() || view.sessions_opening.is_some() {
                view.show_sessions(Opening::Nothing, cx);
            }
            view.chat.update(cx, |chat, _| chat.keep_start_draft());
            view.focus_shown_chat(window, cx);
        });
    }

    /// Opens the command drawer on the composer of the main screen, unless a modal is open.
    fn open_command_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || window.has_active_dialog(cx) {
            return;
        }
        self.chat
            .update(cx, |chat, cx| chat.open_command_drawer(window, cx));
    }

    /// Opens the attach dialog for the composer of the main screen, unless a modal is open.
    fn attach_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || window.has_active_dialog(cx) {
            return;
        }
        self.chat
            .update(cx, |chat, cx| chat.attach_files(window, cx));
    }

    fn sidebar_event(&mut self, event: SidebarEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            SidebarEvent::OpenStartScreen => self.open_start_screen(window, cx),
            SidebarEvent::OpenLibrary => self.open_library(|_, _, _| {}, cx),
            SidebarEvent::OpenSettings => {
                self.open_settings(Section::General, window, cx);
            }
            SidebarEvent::DismissUpdate(version) => {
                self.edit_window(|window| window.dismissed_release = Some(version), cx);
            }
            SidebarEvent::Open(id) if self.open_session_id() == Some(id.as_str()) => {
                self.show_sessions(Opening::Session(id), cx);
                self.focus_shown_chat(window, cx);
            }
            SidebarEvent::Open(id) => self.leave_session(window, cx, move |view, _, cx| {
                view.show_sessions(Opening::Session(id.clone()), cx)
            }),
            SidebarEvent::Rename { id, name } => self.rename_session(&id, &name, cx),
            SidebarEvent::Delete(id) => self.delete_session(&id, cx),
            SidebarEvent::Export { id, format } => {
                self.export_conversation(id, RangeEnd::Head, format, cx);
            }
            SidebarEvent::SearchMessages(query) => self.search_messages(query, None, cx),
            SidebarEvent::OpenMessage {
                session_id,
                message_id,
                first_match,
            } => self.open_message(session_id, message_id, first_match, window, cx),
        }
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_overlay = self.drop_overlay(window, cx);
        let content = match &self.screen {
            Screen::FirstRun(screen) => screen.clone().into_any_element(),
            Screen::Unlock(screen) => screen.clone().into_any_element(),
            Screen::Error(screen) => screen.clone().into_any_element(),
            Screen::Opening => div()
                .id("opening")
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .role(gpui::Role::Status)
                .child("Opening the database…")
                .into_any_element(),
            Screen::Main => self.render_layout(window, cx),
        };
        let main = div()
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
            .on_action(cx.listener(|view, _: &SearchChats, window, cx| {
                view.search_chats(window, cx);
            }))
            .on_action(cx.listener(|view, _: &Escape, _, cx| {
                if view.chat.read(cx).is_generating() {
                    view.chat.read(cx).stop_generation();
                } else {
                    cx.propagate();
                }
            }))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|view, _: &ToggleSidebar, window, cx| {
                view.toggle_sidebar(window, cx);
            }))
            .on_action(cx.listener(|view, _: &OpenSettings, window, cx| {
                view.open_settings(Section::General, window, cx);
            }))
            .on_action(cx.listener(|view, _: &OpenCommandDrawer, window, cx| {
                view.open_command_drawer(window, cx);
            }))
            .on_action(cx.listener(|view, _: &AttachFiles, window, cx| {
                view.attach_files(window, cx);
            }))
            .on_action(cx.listener(|view, _: &ForgetThisDevice, window, cx| {
                view.forget_this_device(window, cx);
            }))
            .on_drag_move(
                cx.listener(|view, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    view.file_dragged(event.drag(cx).clone(), cx);
                }),
            )
            .size_full()
            .relative()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(crate::import_view::file_drop_layer({
                let view = cx.weak_entity();
                move |window, cx| {
                    view.update(cx, |view, cx| view.files_dropped(window, cx))
                        .ok();
                }
            }))
            .child(
                v_flex()
                    .size_full()
                    .child(self.title_bar(cx))
                    .child(div().flex_1().min_h_0().child(content))
                    .children(self.close_backup_progress(cx)),
            )
            .children(drop_overlay);
        div().size_full().child(main).child(self.field_menu.clone())
    }
}
