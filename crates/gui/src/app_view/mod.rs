//! The root view: the screens that open the data directory, then the three-pane layout, its
//! persisted state, and the connection to the application crate's backend probes.

mod backend;
mod backup_index;
mod backups;
mod characters;
mod closing;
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
mod macros;
mod new_chat;
mod os_sign_in;
mod passkey_change;
mod personas;
mod presets;
mod rebuild_index;
mod regex_rules;
mod remembered_device;
mod restore;
mod roles;
mod row_operation;
mod sampling_presets;
mod server_template;
mod sessions;
mod settings;
mod system_prompts;
mod themes;
mod turn_prompt_preview;
mod unlock;
mod updates;
mod verify;
mod window_geometry;
mod worker;
mod world_book_chip;
mod world_books;

use std::path::Path;
use std::sync::Arc;

use adamantine_app::backup_points::IndexUnavailable;
use adamantine_app::data_dir::OpenedDataDir;
use adamantine_app::data_operation::DataOperations;
use adamantine_app::display::DisplaySettings;
use adamantine_app::macro_migration::MacroMigrationReport;
use adamantine_app::settings::{EffectiveConnectionConfig, EffectiveSettings};
use adamantine_app::theme_store::ThemeStore;
use adamantine_app::unimported_regex::UnimportedRegexRules;
use adamantine_app::update_check::{NewerRelease, UpdateCheck};
use adamantine_core::commands::CommandInfo;
use adamantine_core::config::{CliOverrides, Config, RESERVED_THEME_NAMES};
use adamantine_core::crypto::KeySet;
use adamantine_core::preset::RejectedPresetFile;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::db::Database;
use gpui::{
    AnyWindowHandle, Context, DragMoveEvent, Entity, ExternalPaths, FocusHandle, IntoElement,
    Render, Subscription, Task, WeakEntity, Window, actions, div, prelude::*, px,
};
use gpui_component::input::Escape;
use gpui_component::resizable::{ResizablePanelEvent, ResizableState};
use gpui_component::{ActiveTheme as _, WindowExt as _, v_flex};
use tokio::sync::oneshot;

pub use self::backend::{BackendState, ModelStatus};
use self::characters::CharacterWork;
use self::closing::{CloseProgress, CloseRequest};
pub use self::database_loan::LOAN_PROGRESS_SELECTOR;
pub use self::feedback::{
    BACKUP_INDEX_SETTINGS_SELECTOR, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_SELECTOR,
    FEEDBACK_REVEAL_SELECTOR, FeedbackText, MACROS_MIGRATED_SELECTOR, REGEX_RULES_SKIPPED_SELECTOR,
    REMEMBERED_DEVICE_SETTINGS_SELECTOR, observe_feedback_text, observe_path_reveals,
};
use self::global_presets::GlobalPresets;
use self::hourly_backup::HourlyBackupTimer;
pub use self::os_sign_in::POLKIT_NOT_RELOADED;
use self::personas::PersonaWork;
use self::presets::StoredLibrary;
use self::rebuild_index::PendingRebuild;
use self::regex_rules::RegexWork;
use self::restore::PendingDiscard;
use self::row_operation::RunningRowOperation;
use self::sampling_presets::PresetWork;
use self::server_template::ServerTemplate;
use self::sessions::{OpenSession, Opening, SessionsReading};
pub(crate) use self::settings::ReturnFocus;
use self::world_books::WorldBookWork;
use crate::chain_passkey_dialog::ChainPasskeyDialog;
use crate::chat_view::{ChatView, ChatViewEvent, PendingWrite};
use crate::composer_chips::{ChipEvent, ChipKind};
use crate::keyboard::{APP_CONTEXT, FocusComposer, FocusMessages, FocusSidebar, Pane, SearchChats};
use crate::launch::{Startup, Target};
use crate::library::{EditorStart, Library, MacroRequest, TurnPromptPreviewPane};
use crate::new_chat::NewChatWizard;
use crate::passkey_dialog::PasskeyDialog;
use crate::portrait::PortraitCache;
use crate::restore_dialog::RestoreDialog;
use crate::screens::{ErrorScreen, FirstRunScreen, UnlockScreen};
use crate::settings::Settings;
use crate::settings_modal::{OsSignIn, Section, SettingsModal};
use crate::sidebar::{Sidebar, SidebarEvent};
use crate::single_instance::FocusAvailability;
use crate::slash_commands::{self, Action};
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
    settings: Settings,
    theme_store: ThemeStore,
    /// The custom themes, as read at startup and again on each change to the themes folder.
    themes: CustomThemes,
    /// Reads the themes folder again on each change the store reports, while it is watched.
    theme_watch: Option<Task<()>>,
    /// Counts the reads of the themes folder asked for, each moving it on as it is asked for, so
    /// a listing can tell that a newer one overtook it while it was read.
    theme_generation: u64,
    /// The theme file writes, and the reads of the folder after the app's own writes, under way.
    theme_tasks: usize,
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
    /// The app takes no connection flags, so nothing on the command line overrides a setting.
    flags: CliOverrides,
    effective: Option<EffectiveSettings>,
    client: Option<ApiClient>,
    /// The counter the server's tokenizer probe chose, once it has answered.
    token_counter: Option<TokenCounter>,
    /// The connection the latest probe asked about.
    probed_connection: Option<EffectiveConnectionConfig>,
    /// Applies what the latest probe reports. Replacing it closes the replaced probe's
    /// channels, so nothing a former server reports is applied.
    probe: Option<Task<()>>,
    /// The Server template match.
    server_template: ServerTemplate,
    settings_modal: Option<Entity<SettingsModal>>,
    passkey_dialog: Option<Entity<PasskeyDialog>>,
    remembered_device_problem: Option<unlock::RememberedProblem>,
    /// Preset files the import left on disk that the user has not been told about yet.
    rejected_presets: Vec<RejectedPresetFile>,
    /// `[[regex]]` entries removed from the config unimported that the user has not been told
    /// about yet.
    unimported_regex_rules: Vec<UnimportedRegexRules>,
    /// `[macros]` entries renamed by the import or removed from the config unimported that the
    /// user has not been told about yet.
    macro_migrations: Vec<MacroMigrationReport>,
    library: Option<Entity<Library>>,
    _library_subscription: Option<Subscription>,
    new_chat: Option<Entity<NewChatWizard>>,
    /// Whether the saved config the new-chat wizard opens with is being read.
    new_chat_config_reading: bool,
    /// The wizard whose "+ New preset" opened the preset editor, which chooses the preset that
    /// editor saves. Forgotten when the Library closes.
    preset_for_wizard: Option<WeakEntity<NewChatWizard>>,
    _new_chat_subscription: Option<Subscription>,
    /// Whether the directory has a remembered device (`[unlock] remember_device`), which is the
    /// only time the credential store is consulted.
    remember_device: bool,
    /// Reads or changes what the open Settings' OS sign-in row shows. Replacing it drops what
    /// the one before would still have shown.
    os_sign_in_work: Option<Task<()>>,
    /// What the OS sign-in row showed last, kept so that a Settings opened while it is busy
    /// shows the work still running.
    os_sign_in: OsSignIn,
    /// Counts the unlock attempts started, so the result of one the user gave up on is ignored.
    unlock_attempt: u64,
    /// How many results arrived for attempts the user had given up on, which nothing else shows.
    dropped_unlock_results: u64,
    focus_handle: FocusHandle,
    /// The focus of the button that brings a collapsed sidebar back.
    expand_sidebar_focus: FocusHandle,
    panes: Entity<ResizableState>,
    open: Option<OpenSession>,
    /// The reading of the sessions whose result the panes will show, if one is under way.
    sessions_reading: Option<SessionsReading>,
    /// The latest reading of the characters and personas for the composer's chips. Replacing it
    /// drops what it would still have shown.
    roles_reading: Option<Task<()>>,
    /// The session whose deletion was confirmed in the sidebar, until a listing without it is
    /// shown.
    deleted_row: Option<String>,
    /// How many changes to the sessions are being stored.
    session_writes: usize,
    /// Told when `session_writes` and `config_writes` next are both zero.
    writes_settled: Vec<oneshot::Sender<()>>,
    /// How many writes of `config.toml` are under way: settings changes and saves of the
    /// window and appearance settings.
    config_writes: usize,
    /// How many of `config_writes` write settings changes.
    setting_writes: usize,
    /// The latest settings change written, which the next one waits for.
    settings_writing: Option<Task<()>>,
    /// The latest change to the sessions, which the next one and every request wait for.
    last_session_write: Option<PendingWrite>,
    /// Whether a fork is being stored.
    forking: bool,
    /// Whether the new-chat wizard's chat is being stored.
    creating_chat: bool,
    /// The change to the sampling presets, or the question about one, that is under way.
    preset_work: Option<PresetWork>,
    /// The work on the instruct, context and reasoning presets.
    global_presets: GlobalPresets,
    /// The changes to the regex rules being stored and the reading of them under way.
    regex_work: RegexWork,
    /// The latest readings for the Sampling preset chip and the Library's presets. Replacing one
    /// drops what it would still have shown.
    sampling_chip_reading: Option<Task<()>>,
    library_presets_reading: Option<Task<()>>,
    /// The session whose preset the Sampling preset chip was last asked to show.
    sampling_chip_session: Option<String>,
    /// The latest reading for the Prompt chip. Replacing it drops what it would still have shown.
    prompt_chip_reading: Option<Task<()>>,
    /// The session whose prompts the Prompt chip was last asked to show.
    prompt_chip_session: Option<String>,
    /// Only the latest Macro submission can still apply an expansion.
    macro_reading: Option<Task<()>>,
    /// Keeps a Macro submission's lookup waiting while a test holds it.
    macro_lookup_gate: Option<macros::LookupGate>,
    /// Only the latest read of the Macros for the command drawer can still show them.
    macro_list_reading: Option<Task<()>>,
    /// The editor the Library opens once its presets are listed, by whichever listing lands.
    pending_preset_editor: Option<EditorStart>,
    /// The change to the World books, or the question about one, that is under way.
    world_book_work: Option<WorldBookWork>,
    /// The read or change of a stored character that is under way.
    character_work: Option<CharacterWork>,
    /// The read or change of a stored persona that is under way.
    persona_work: Option<PersonaWork>,
    /// The save, export or deletion of a Macro that is under way. Another one asked for before
    /// it ends is refused at once.
    macro_work: Option<MacroRequest>,
    /// The latest reading of the Library's Macros. Replacing it drops what it would still have
    /// shown, and a save or deletion drops it once it shows its own listing.
    library_macros_reading: Option<Task<()>>,
    /// The latest reading of the Library's World books. Replacing it drops what it would still
    /// have shown.
    library_world_books_reading: Option<Task<()>>,
    /// The latest reading for the World books chip. Replacing it drops what it would still have
    /// shown.
    world_book_chip_reading: Option<Task<()>>,
    /// The session whose attached books the World books chip was last asked to show.
    world_book_chip_session: Option<String>,
    /// The session that "+ New World book…" opened the editor for, which attaches the book that
    /// editor saves. Forgotten when the Library closes.
    world_book_for_chat: Option<String>,
    /// `config.toml` as Settings last read it: what Settings shows, how messages are shown and
    /// whether hourly backups run. A turn reads the file itself, through its `ChatConnection`.
    saved_config: Config,
    display: Arc<DisplaySettings>,
    sidebar: Entity<Sidebar>,
    portraits: PortraitCache,
    chat: Entity<ChatView>,
    pending_geometry_save: Option<Task<()>>,
    close_progress: CloseProgress,
    /// A close requested while the database was lent, answered once it is back.
    held_close: Option<CloseRequest>,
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
    chain_passkey_dialog: Option<Entity<ChainPasskeyDialog>>,
    _chain_passkey_subscription: Option<Subscription>,
    restore_dialog: Option<Entity<RestoreDialog>>,
    _restore_subscription: Option<Subscription>,
    /// A restore the lost data guard refused, while the question about discarding is open.
    pending_discard: Option<PendingDiscard>,
    /// What the window shows while the database is lent to a worker and it takes no input.
    loan_progress: Option<&'static str>,
    /// The files dragged from the platform, while they are over the window.
    file_drag: Option<ExternalPaths>,
    _import_subscription: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
    _screen_subscription: Option<Subscription>,
    _settings_subscription: Option<Subscription>,
    _passkey_subscription: Option<Subscription>,
    focus_availability: Option<FocusAvailability>,
    focus_requests: Option<Task<()>>,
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
        let panes = cx.new(|_| ResizableState::default());
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |view, cx| view.close_requested(window, cx))
                .unwrap_or(true)
        });
        let subscriptions = vec![
            cx.subscribe(&panes, |view, panes, _: &ResizablePanelEvent, cx| {
                view.save_sidebar_width(&panes, cx);
            }),
            cx.on_app_quit(|view, _| {
                view.app_quitting();
                std::future::ready(())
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
        // Reading the theme files inline keeps the first frame from showing a built-in first;
        // they are few and small.
        let theme_store = ThemeStore::new(&adamantine_config::data_dir(), &RESERVED_THEME_NAMES);
        // Watching before the first read leaves no moment in which a change goes unseen.
        let theme_changes = theme_store.watch();
        let themes = theme::load_custom(theme_store.list(), cx);
        let theme_fallback = theme::apply(&config.appearance, &themes, window, cx);
        // Toasts need the window's root, which holds this view once it is made.
        cx.defer_in(window, |view: &mut Self, window, cx| {
            view.raise_startup_theme_toasts(window, cx);
        });
        let sidebar = cx.new(|cx| Sidebar::new(window, cx));
        // The reasoning preset and the regex rules live in the database, so they join when the
        // directory opens.
        let display = Arc::new(DisplaySettings::new(&[], None));
        let chat = cx.new(|cx| ChatView::new(display.clone(), window, cx));
        chat.update(cx, |chat, cx| {
            chat.set_send_with_enter(config.composer.send_with_enter, cx);
            chat.set_chat_width(config.appearance.chat_width, cx);
            chat.set_show_thinking(config.messages.show_thinking, cx);
            chat.set_files_settings(config.files.clone(), cx);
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
        subscriptions.push(cx.subscribe_in(
            &chips,
            window,
            |view, _, event: &ChipEvent, window, cx| view.chip_event(event.clone(), window, cx),
        ));
        subscriptions.push(cx.subscribe_in(
            &chat,
            window,
            |view, _, event: &ChatViewEvent, window, cx| match *event {
                ChatViewEvent::Settled | ChatViewEvent::Condensed => view.refresh_open_session(cx),
                ChatViewEvent::SwitchBranch { node_id, direction } => {
                    view.switch_branch(node_id, direction, cx);
                }
                ChatViewEvent::Fork { node_id } => view.fork_session(node_id, window, cx),
                ChatViewEvent::Command(command) => view.run_command(command, window, cx),
                ChatViewEvent::TokenizerFailed => view.reprobe_backend(window, cx),
                ChatViewEvent::PromptChanged => view.refresh_turn_prompt_previews(cx),
                ChatViewEvent::Template(action) => {
                    view.template_banner_action(action, window, cx);
                }
                ChatViewEvent::RunMacro(ref invocation) => view.run_macro(invocation, window, cx),
                ChatViewEvent::ListMacros => view.list_macros_for_drawer(window, cx),
                ChatViewEvent::NewMacro => view.open_new_macro(window, cx),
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
            saved_config: config.clone(),
            display,
            settings: Settings::new(config, adamantine_config::config_path()),
            theme_store,
            themes,
            theme_watch: None,
            theme_generation: 0,
            theme_tasks: 0,
            theme_fallback,
            theme_preview: None,
            turn_prompt_previews: Vec::new(),
            update_check,
            update_status: UpdateStatus::NotStarted,
            process,
            flags: CliOverrides::default(),
            effective: None,
            client: None,
            token_counter: None,
            probed_connection: None,
            probe: None,
            server_template: ServerTemplate::default(),
            settings_modal: None,
            passkey_dialog: None,
            remembered_device_problem: None,
            rejected_presets: Vec::new(),
            unimported_regex_rules: Vec::new(),
            macro_migrations: Vec::new(),
            library: None,
            _library_subscription: None,
            new_chat: None,
            new_chat_config_reading: false,
            preset_for_wizard: None,
            _new_chat_subscription: None,
            remember_device,
            os_sign_in_work: None,
            os_sign_in: OsSignIn::default(),
            unlock_attempt: 0,
            dropped_unlock_results: 0,
            focus_handle,
            expand_sidebar_focus: cx.focus_handle().tab_stop(true),
            panes,
            open: None,
            sessions_reading: None,
            roles_reading: None,
            deleted_row: None,
            session_writes: 0,
            writes_settled: Vec::new(),
            config_writes: 0,
            setting_writes: 0,
            settings_writing: None,
            last_session_write: None,
            forking: false,
            creating_chat: false,
            preset_work: None,
            global_presets: GlobalPresets::default(),
            regex_work: RegexWork::default(),
            sampling_chip_reading: None,
            library_presets_reading: None,
            sampling_chip_session: None,
            prompt_chip_reading: None,
            prompt_chip_session: None,
            macro_reading: None,
            macro_lookup_gate: None,
            macro_list_reading: None,
            pending_preset_editor: None,
            world_book_work: None,
            character_work: None,
            persona_work: None,
            macro_work: None,
            library_macros_reading: None,
            library_world_books_reading: None,
            world_book_chip_reading: None,
            world_book_chip_session: None,
            world_book_for_chat: None,
            sidebar,
            portraits: PortraitCache::default(),
            chat,
            pending_geometry_save: None,
            close_progress: CloseProgress::NotStarted,
            held_close: None,
            data_operations: DataOperations::default(),
            backup_points_reading: None,
            backup_index_unavailable: None,
            window: window.window_handle(),
            hourly_backup: None,
            row_operation: None,
            pending_rebuild: None,
            chain_passkey_dialog: None,
            _chain_passkey_subscription: None,
            restore_dialog: None,
            _restore_subscription: None,
            pending_discard: None,
            loan_progress: None,
            file_drag: None,
            _import_subscription: None,
            _subscriptions: subscriptions,
            _screen_subscription: None,
            _settings_subscription: None,
            _passkey_subscription: None,
            focus_availability: None,
            focus_requests: None,
        };
        view.watch_themes(theme_changes, window, cx);
        view.start(startup, window, cx);
        view
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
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

    /// Closes every dialog and forgets what was shown in them, which closing them one at a time
    /// would do through their close callbacks.
    fn close_every_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_all_dialogs(cx);
        self.library = None;
        self._library_subscription = None;
        self.end_theme_preview(window, cx);
        self.new_chat = None;
        self._new_chat_subscription = None;
        self.forget_passkey_form();
        self.forget_chain_passkey_form();
        self.forget_restore_form();
        self.pending_discard = None;
    }

    /// Runs a slash command, whether it was typed in the composer or picked in the command
    /// drawer.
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
        match action {
            Some(Action::NewChat) => self.create_session(cx),
            Some(Action::NewChatWizard) => self.open_new_chat(window, cx),
            Some(Action::Retry) => self.chat.update(cx, |chat, cx| chat.retry_last(window, cx)),
            Some(Action::Continue) => self
                .chat
                .update(cx, |chat, cx| chat.continue_last(window, cx)),
            Some(Action::Branch) => {
                self.chat
                    .update(cx, |chat, cx| chat.focus_branch_controls(window, cx));
            }
            Some(Action::Character) => {
                self.chat.update(cx, |chat, cx| {
                    chat.open_chip_menu(ChipKind::Character, window, cx);
                });
            }
            Some(Action::Persona) => {
                self.chat.update(cx, |chat, cx| {
                    chat.open_chip_menu(ChipKind::Persona, window, cx);
                });
            }
            Some(Action::SamplingPreset) => {
                self.chat.update(cx, |chat, cx| {
                    chat.open_chip_menu(ChipKind::Sampling, window, cx);
                });
            }
            Some(Action::Prompt) => {
                self.chat.update(cx, |chat, cx| {
                    chat.open_chip_menu(ChipKind::Prompt, window, cx);
                });
            }
            Some(Action::Note) => {
                self.chat
                    .update(cx, |chat, cx| chat.open_note_menu(window, cx));
            }
            Some(Action::WorldBooks) => {
                self.chat.update(cx, |chat, cx| {
                    chat.open_chip_menu(ChipKind::WorldBooks, window, cx);
                });
            }
            Some(Action::Library) => self.open_library(window, cx),
            Some(Action::RegexRules) => self.open_regex_rules(window, cx),
            Some(Action::Macro) => self
                .chat
                .update(cx, |chat, cx| chat.start_macro_entry(window, cx)),
            Some(Action::Config) => {
                self.open_settings(Section::General, ReturnFocus::Current, window, cx);
            }
            Some(Action::Sidebar) => self.toggle_sidebar(cx),
            Some(Action::Composer) => self.focus_pane(Pane::Composer, window, cx),
            Some(Action::Attach) => self
                .chat
                .update(cx, |chat, cx| chat.attach_files(window, cx)),
            Some(Action::Passkey) => self.open_passkey_dialog(window, cx),
            Some(Action::Quit) => self.close_window(window, cx),
            None => {
                let note = slash_commands::unavailable_note(command);
                self.chat.update(cx, |chat, cx| chat.show_note(note, cx));
            }
        }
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
            SidebarEvent::NewChat => self.open_new_chat(window, cx),
            SidebarEvent::OpenLibrary => self.open_library(window, cx),
            SidebarEvent::Collapse => {
                self.toggle_sidebar(cx);
                window.focus(&self.expand_sidebar_focus, cx);
            }
            SidebarEvent::OpenSettings => {
                self.open_settings(Section::General, ReturnFocus::Gear, window, cx);
            }
            SidebarEvent::DismissUpdate(version) => {
                self.settings.edit_window(|settings| {
                    settings.dismissed_release = Some(version);
                });
                self.save_settings(cx);
            }
            SidebarEvent::Open(id) => self.show_sessions(Opening::Session(id), cx),
            SidebarEvent::Rename { id, name } => self.rename_session(&id, &name, cx),
            SidebarEvent::Delete(id) => self.delete_session(&id, cx),
        }
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_overlay = self
            .shows_drop_overlay(window, cx)
            .then(|| crate::import_view::drop_overlay(cx));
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
            .on_action(cx.listener(|view, _: &SearchChats, window, cx| {
                view.search_chats(window, cx);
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
            .on_action(cx.listener(|view, _: &OpenSettings, window, cx| {
                view.open_settings(Section::General, ReturnFocus::Gear, window, cx);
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
                    .child(div().flex_1().min_h_0().child(content))
                    .children(self.close_backup_progress(cx)),
            )
            .child(focus_outline)
            .children(drop_overlay)
    }
}
