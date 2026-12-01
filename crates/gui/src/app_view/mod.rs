//! The root view: the screens that open the data directory, then the three-pane layout, its
//! persisted state, and the connection to the application crate's backend probes.

mod backup_index;
mod backups;
mod closing;
mod database_loan;
mod database_replace;
pub(crate) mod feedback;
mod fork;
mod hourly_backup;
mod import;
mod library;
mod new_chat;
mod passkey_change;
mod rebuild_index;
mod remembered_device;
mod restore;
mod row_operation;
mod sampling_presets;
mod settings;
mod unlock;
mod updates;
mod verify;
mod window_geometry;

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use adamantine_app::backup_points::IndexUnavailable;
use adamantine_app::branches;
use adamantine_app::characters::{self, CharacterEntry, PersonaEntry};
use adamantine_app::chat::{ChatConnection, Direction, ServerReports};
use adamantine_app::data_dir::OpenedDataDir;
use adamantine_app::data_operation::DataOperations;
use adamantine_app::display::{DisplaySettings, shown_branch};
use adamantine_app::message_header::MessageAuthors;
use adamantine_app::presets::PresetLibrary;
use adamantine_app::probes::{self, StartupEvent};
use adamantine_app::prompt::RoleNames;
use adamantine_app::sessions_store::{self, SessionStoreError, SessionSummary};
use adamantine_app::settings::{EffectiveConnectionConfig, EffectiveSettings};
use adamantine_app::update_check::{NewerRelease, UpdateCheck};
use adamantine_core::commands::CommandInfo;
use adamantine_core::config::{CliOverrides, Config};
use adamantine_core::crypto::KeySet;
use adamantine_core::preset::RejectedPresetFile;
use adamantine_core::session::NodeId;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::db::Database;
use gpui::{
    AnyElement, AnyWindowHandle, Context, DragMoveEvent, Entity, ExternalPaths, FocusHandle,
    Focusable as _, Image, IntoElement, Pixels, Render, Subscription, Task, Window, actions, div,
    prelude::*, px,
};
use gpui_component::input::Escape;
use gpui_component::resizable::{
    ResizablePanelEvent, ResizableState, h_resizable, resizable_panel,
};
use gpui_component::{ActiveTheme as _, WindowExt as _, v_flex};
use tokio::sync::mpsc;

pub(crate) use self::closing::CloseTarget;
use self::closing::{CloseBackup, CloseRequest};
pub use self::database_loan::LOAN_PROGRESS_SELECTOR;
pub use self::feedback::{
    BACKUP_INDEX_SETTINGS_SELECTOR, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_SELECTOR,
    FeedbackText, REMEMBERED_DEVICE_SETTINGS_SELECTOR, observe_feedback_text,
};
use self::hourly_backup::HourlyBackupTimer;
use self::rebuild_index::PendingRebuild;
use self::restore::PendingDiscard;
use self::row_operation::RunningRowOperation;
use self::settings::ReturnFocus;
use crate::chain_passkey_dialog::ChainPasskeyDialog;
use crate::chat_view::{ChatMessage, ChatView, ChatViewEvent, ShownSession, visible_messages};
use crate::composer_chips::{ChipEvent, ChipKind, Chosen, ComposerChips, RolePictures};
use crate::keyboard::{APP_CONTEXT, FocusComposer, FocusMessages, FocusSidebar, Pane, SearchChats};
use crate::launch::{Startup, Target};
use crate::library::{EditorStart, Library, PresetDraft};
use crate::new_chat::{NewChatWizard, missing_default_persona};
use crate::panes::{CHAT_MIN_WIDTH, SIDEBAR_MIN_WIDTH};
use crate::passkey_dialog::PasskeyDialog;
use crate::portrait::PortraitCache;
use crate::restore_dialog::RestoreDialog;
use crate::screens::{ErrorScreen, FirstRunScreen, UnlockScreen};
use crate::settings::Settings;
use crate::settings_modal::{Section, SettingsModal};
use crate::sidebar::{self, Sidebar, SidebarEvent};
use crate::single_instance::FocusAvailability;
use crate::slash_commands::{self, Action};
use crate::startup::ProcessInputs;
use crate::{theme, tokio_bridge};

actions!(
    adamantine,
    [
        ToggleSidebar,
        OpenSettings,
        OpenCommandDrawer,
        ForgetThisDevice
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

const SIDEBAR_WIDTH_RANGE: Range<Pixels> = px(SIDEBAR_MIN_WIDTH)..px(480.);

/// The sidebar's position in the horizontal group of panes.
const SIDEBAR_PANEL: usize = 0;

const PROBE_EVENT_CAPACITY: usize = 16;
const TOKENIZER_UPDATE_CAPACITY: usize = 1;

/// Reads the stored session `id` and renders its visible branch as the chat shows it. A card or
/// persona that exists but cannot be read leaves the messages' macros as stored and gives the
/// chat the reason to show above the composer.
fn load_open_session(
    db: &Database,
    id: String,
    display: &DisplaySettings,
) -> Result<OpenSession, SessionStoreError> {
    let session = sessions_store::open_session(db, &id)?;
    let (names, names_error) = match RoleNames::of(&session, Some(db)) {
        Ok(names) => (names, None),
        Err(error) => {
            tracing::error!(session_id = %id, error = %error_chain(&error), "app_view.session_names");
            (
                None,
                Some(format!(
                    "The names in this chat could not be read: {}",
                    error_chain(&error)
                )),
            )
        }
    };
    let (authors, authors_error) = match MessageAuthors::of(&session, Some(db)) {
        Ok(authors) => (authors, None),
        Err(error) => {
            tracing::error!(session_id = %id, error = %error_chain(&error), "app_view.message_authors");
            (
                MessageAuthors::default(),
                Some(format!(
                    "The names in this chat could not be read: {}",
                    error_chain(&error)
                )),
            )
        }
    };
    let shown = shown_branch(&session, names.as_ref(), display);
    Ok(OpenSession {
        id,
        chosen: Chosen {
            character: session.character.clone(),
            persona: session.persona.clone(),
            group: session.is_group(),
        },
        message_count: session.tree.node_count(),
        messages: visible_messages(&session, shown),
        names,
        authors,
        role_problem: names_error.or(authors_error),
    })
}

/// The pictures of the choices with these slugs, reading a picture's bytes only when its content
/// key has no live image. A picture that cannot be read is logged and left out.
fn pictures_by_slug<'a>(
    portraits: &mut PortraitCache,
    slugs: impl Iterator<Item = &'a str>,
    key_of: impl Fn(&str) -> Result<Option<String>, SessionStoreError>,
    png_of: impl Fn(&str, &str) -> Result<Option<Vec<u8>>, SessionStoreError>,
) -> HashMap<String, Arc<Image>> {
    slugs
        .filter_map(|slug| {
            let key = match key_of(slug) {
                Ok(key) => key?,
                Err(error) => {
                    tracing::warn!(slug = %slug, error = %error_chain(&error), "app_view.role_picture");
                    return None;
                }
            };
            let image = portraits.get_or_load(&key, || png_of(slug, &key))?;
            Some((slug.to_owned(), image))
        })
        .collect()
}

/// A new character or persona for the open session, by slug, or none.
enum RoleChange {
    Character(Option<String>),
    Persona(Option<String>),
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
    /// The instruct, context and reasoning presets of the database, set when it is.
    presets: Option<StoredLibrary>,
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

/// The preset library, or why it could not be read. It is read once, as the database opens, so
/// the foreground never queries it. That holds while nothing can edit these presets as the app
/// runs: the app has no editor for them, and the writer lock keeps `admc` from writing. An editor
/// for them has to read the library again off the foreground after each change.
type StoredLibrary = Result<Arc<PresetLibrary>, String>;

fn read_library(db: &Database) -> StoredLibrary {
    PresetLibrary::load(db)
        .map(Arc::new)
        .map_err(|error| error_chain(&error))
}

/// The session the chat pane shows.
struct OpenSession {
    id: String,
    chosen: Chosen,
    message_count: usize,
    messages: Vec<ChatMessage>,
    names: Option<RoleNames>,
    authors: MessageAuthors,
    role_problem: Option<String>,
}

pub struct AppView {
    screen: Screen,
    session: Session,
    retry: Option<Target>,
    backend: BackendState,
    settings: Settings,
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
    settings_modal: Option<Entity<SettingsModal>>,
    passkey_dialog: Option<Entity<PasskeyDialog>>,
    remembered_device_problem: Option<String>,
    /// Preset files the import left on disk that the user has not been told about yet.
    rejected_presets: Vec<RejectedPresetFile>,
    library: Option<Entity<Library>>,
    _library_subscription: Option<Subscription>,
    new_chat: Option<Entity<NewChatWizard>>,
    _new_chat_subscription: Option<Subscription>,
    /// Whether the directory has a remembered device (`[unlock] remember_device`), which is the
    /// only time the credential store is consulted.
    remember_device: bool,
    /// Counts the unlock attempts started, so the result of one the user gave up on is ignored.
    unlock_attempt: u64,
    focus_handle: FocusHandle,
    /// The focus of the button that brings a collapsed sidebar back.
    expand_sidebar_focus: FocusHandle,
    panes: Entity<ResizableState>,
    open: Option<OpenSession>,
    /// Whether a fork is being stored.
    forking: bool,
    /// Whether the new-chat wizard's chat is being stored.
    creating_chat: bool,
    /// Whether a change to the sampling presets, or a question about one, is under way.
    preset_work_running: bool,
    /// The latest readings for the Sampling preset chip and the Library's presets. Replacing one
    /// drops what it would still have shown.
    sampling_chip_reading: Option<Task<()>>,
    library_presets_reading: Option<Task<()>>,
    /// `config.toml` as Settings last read it: what Settings shows, how messages are shown and
    /// whether hourly backups run. A turn reads the file itself, through its `ChatConnection`.
    saved_config: Config,
    display: Arc<DisplaySettings>,
    sidebar: Entity<Sidebar>,
    portraits: PortraitCache,
    chat: Entity<ChatView>,
    pending_geometry_save: Option<Task<()>>,
    close_backup: CloseBackup,
    /// A close requested while the database was lent, answered once it is back.
    held_close: Option<CloseRequest>,
    /// The one data operation that may run at a time.
    data_operations: DataOperations,
    /// Shows the latest read of the backup points in Settings. Replacing it drops what the
    /// read before would still have shown.
    backup_points_reading: Option<Task<()>>,
    /// Why the backup index cannot open, from the last open that failed so, until one succeeds.
    backup_index_unavailable: Option<IndexUnavailable>,
    /// The window this view fills, for feedback withdrawn from where no `Window` is at hand.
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
            this.update(cx, |view, cx| {
                view.close_requested(CloseTarget::Window, window, cx)
            })
            .unwrap_or(true)
        });
        let subscriptions = vec![
            cx.subscribe(&panes, |view, panes, _: &ResizablePanelEvent, cx| {
                view.save_sidebar_width(&panes, cx);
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
        let sidebar = cx.new(|cx| Sidebar::new(window, cx));
        // The reasoning preset lives in the database, so it joins when the directory opens.
        let display = Arc::new(DisplaySettings::new(&config.regex, None));
        let chat = cx.new(|cx| ChatView::new(display.clone(), window, cx));
        chat.update(cx, |chat, cx| {
            chat.set_send_with_enter(config.composer.send_with_enter, cx);
            chat.set_show_thinking(config.messages.show_thinking, cx);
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
                ChatViewEvent::Settled => view.refresh_open_session(cx),
                ChatViewEvent::SwitchBranch { node_id, direction } => {
                    view.switch_branch(node_id, direction, cx);
                }
                ChatViewEvent::Fork { node_id } => view.fork_session(node_id, window, cx),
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
            saved_config: config.clone(),
            display,
            settings: Settings::new(config),
            update_check,
            update_status: UpdateStatus::NotStarted,
            process,
            flags: CliOverrides::default(),
            effective: None,
            client: None,
            token_counter: None,
            probed_connection: None,
            probe: None,
            settings_modal: None,
            passkey_dialog: None,
            remembered_device_problem: None,
            rejected_presets: Vec::new(),
            library: None,
            _library_subscription: None,
            new_chat: None,
            _new_chat_subscription: None,
            remember_device,
            unlock_attempt: 0,
            focus_handle,
            expand_sidebar_focus: cx.focus_handle().tab_stop(true),
            panes,
            open: None,
            forking: false,
            creating_chat: false,
            preset_work_running: false,
            sampling_chip_reading: None,
            library_presets_reading: None,
            sidebar,
            portraits: PortraitCache::default(),
            chat,
            pending_geometry_save: None,
            close_backup: CloseBackup::NotStarted,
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
        view.start(startup, window, cx);
        view
    }

    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// The open database, once the directory is unlocked or was plaintext.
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

    /// Gives the chat pane its current connection settings. The chat reads `config.toml` and
    /// resolves sampling when each request starts, and takes its prompt presets from the
    /// library read here. Without an open database, as while a passkey change re-keys it or a
    /// restore replaces it and nothing else may use it, the chat has no connection.
    fn connect_chat(&mut self, cx: &mut Context<Self>) {
        let connection = match (
            self.session.open.as_ref(),
            self.client.clone(),
            self.session.presets.as_ref(),
        ) {
            (Some(open), Some(client), Some(presets)) => presets.as_ref().map(|presets| {
                Some(ChatConnection {
                    config_path: adamantine_config::config_path(),
                    presets: presets.clone(),
                    client,
                    sampling_overrides: self.flags.sampling.clone(),
                    database_path: open.directory.database_path(),
                    database_key: open.keys.as_ref().map(|keys| keys.db_key().clone()),
                    server: ServerReports {
                        token_counter: self.token_counter.clone(),
                        context_size: self.backend.context_size,
                    },
                })
            }),
            _ => Ok(None),
        };
        self.chat.update(cx, |chat, cx| match connection {
            Ok(connection) => chat.connect(connection, cx),
            Err(error) => {
                tracing::error!(error = %error, "app_view.chat_presets");
                chat.disconnect(error.clone(), cx);
            }
        });
    }

    /// Rebuilds how the chat shows messages, with the reasoning preset of the open database.
    fn load_display(&mut self, cx: &mut Context<Self>) {
        let Some(library) = self.session.presets.clone() else {
            return;
        };
        match library {
            Ok(presets) => {
                for choice in presets.unresolved_choices(&self.saved_config) {
                    tracing::warn!(
                        setting = choice.setting,
                        value = %choice.value,
                        used = %choice.used,
                        "app_view.preset_choice_unresolved"
                    );
                }
                self.display = Arc::new(DisplaySettings::from_config(&self.saved_config, &presets));
                let display = self.display.clone();
                self.chat
                    .update(cx, |chat, cx| chat.set_display(display, cx));
            }
            Err(error) => {
                tracing::error!(error = %error, "app_view.display_presets");
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.fail(error, cx));
            }
        }
    }

    /// Closes every dialog and forgets what was shown in them, which closing them one at a time
    /// would do through their close callbacks.
    fn close_every_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_all_dialogs(cx);
        self.library = None;
        self._library_subscription = None;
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
            Some(Action::Library) => self.open_library(window, cx),
            Some(Action::Config) => {
                self.open_settings(Section::General, ReturnFocus::Current, window, cx);
            }
            Some(Action::Sidebar) => self.toggle_sidebar(cx),
            Some(Action::Composer) => self.focus_pane(Pane::Composer, window, cx),
            Some(Action::Passkey) => self.open_passkey_dialog(window, cx),
            Some(Action::Quit) => self.close_window(CloseTarget::App, window, cx),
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

    /// Moves the open session to the sibling of `node_id` in `direction` and shows the branch
    /// that ends in, or says in the chat why it could not.
    fn switch_branch(&mut self, node_id: NodeId, direction: Direction, cx: &mut Context<Self>) {
        let (Some(id), Some(db)) = (
            self.open_session_id().map(str::to_owned),
            self.session.open.as_mut().map(|open| &mut open.database),
        ) else {
            return;
        };
        match branches::switch_branch(db, &id, node_id, direction) {
            Ok(_) => self.refresh_open_session(cx),
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.switch_branch");
                let message = error_chain(&error);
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
        if target.is_some() {
            self.open_session(target, sessions, cx);
        } else {
            self.publish_sessions(sessions, cx);
        }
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
                self.settings.flush();
            }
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
        let db = self.database()?;
        match sessions_store::list_sessions(db, &self.display) {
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
        tracing::error!(operation, error = %error_chain(&error), "app_view.sessions");
        let message = error_chain(error);
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.fail(message, cx));
    }

    /// The saved config a new chat starts from. One that cannot be read refuses the chat and
    /// says why.
    fn new_chat_config(&mut self, cx: &mut Context<Self>) -> Option<Config> {
        match adamantine_config::load() {
            Ok(saved) => Some(saved),
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.new_chat_config");
                let message = error_chain(&error);
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.fail(message, cx));
                None
            }
        }
    }

    /// Opens a new, empty session with the `default_persona` of the saved config. A default
    /// persona that names no stored persona refuses the chat and says why.
    fn create_session(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.new_chat_config(cx) else {
            return;
        };
        let Some(db) = self.session.open.as_mut().map(|open| &mut open.database) else {
            return;
        };
        let persona = saved.default_persona.as_deref();
        match sessions_store::create_session_with(db, persona) {
            Ok(id) => {
                if let Some(sessions) = self.list_sessions(cx) {
                    self.open_session(Some(id), sessions, cx);
                }
            }
            Err(SessionStoreError::PersonaNotFound { slug }) if persona == Some(slug.as_str()) => {
                tracing::error!(persona = %slug, "app_view.default_persona_missing");
                let message = missing_default_persona(&slug);
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.fail(message, cx));
            }
            Err(error) => self.report_session_error("create", &error, cx),
        }
    }

    /// Stores what the user picked for the open session and shows the result, or opens the
    /// Library at what they asked to manage.
    fn chip_event(&mut self, event: ChipEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.open_session_id().map(str::to_owned) else {
            return;
        };
        match event {
            ChipEvent::Character(character) => {
                self.set_session_role(&id, &RoleChange::Character(character), cx);
            }
            ChipEvent::Persona(persona) => {
                self.set_session_role(&id, &RoleChange::Persona(persona), cx);
            }
            ChipEvent::SamplingPreset(preset) => self.set_session_sampling(&id, preset, cx),
            ChipEvent::EditSamplingPreset(preset) => {
                self.open_preset_editor(EditorStart::Stored(preset), window, cx);
            }
            ChipEvent::DuplicateSamplingPreset(preset) => {
                self.edit_preset_copy(preset, window, cx);
            }
            ChipEvent::NewSamplingPreset => {
                let blank = EditorStart::Unsaved(PresetDraft::default());
                self.open_preset_editor(blank, window, cx);
            }
        }
    }

    fn set_session_role(&mut self, id: &str, change: &RoleChange, cx: &mut Context<Self>) {
        let saved = match adamantine_config::load() {
            Ok(saved) => saved,
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.roles_config");
                return self.report_role_failure(error_chain(&error), cx);
            }
        };
        let Some(db) = self.session.open.as_mut().map(|open| &mut open.database) else {
            return;
        };
        let stored = match change {
            RoleChange::Character(slug) => characters::context_preset(db, &saved)
                .map_err(SessionStoreError::from)
                .and_then(|template| {
                    characters::set_session_character(db, id, slug.as_deref(), &template)
                }),
            RoleChange::Persona(slug) => characters::set_session_persona(db, id, slug.as_deref()),
        };
        match stored {
            Ok(()) => self.refresh_open_session(cx),
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.roles");
                self.report_role_failure(error_chain(&error), cx);
            }
        }
    }

    fn report_role_failure(&mut self, message: String, cx: &mut Context<Self>) {
        self.composer_chips(cx)
            .update(cx, |chips, cx| chips.fail(message, cx));
    }

    fn rename_session(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        let Some(db) = self.database() else {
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
        let Some(db) = self.database() else {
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
        self.open = match (id, self.database()) {
            (Some(id), Some(db)) => match load_open_session(db, id, &self.display) {
                Ok(open) => {
                    self.settings.set_last_session(Some(&open.id));
                    Some(open)
                }
                Err(error) => {
                    self.report_session_error("open", &error, cx);
                    None
                }
            },
            (None, _) => {
                self.settings.set_last_session(None);
                None
            }
            (Some(_), None) => None,
        };
        self.settings.flush();
        self.publish_sessions(sessions, cx);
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
                    authors: open.authors.clone(),
                    role_problem: open.role_problem.clone().map(Into::into),
                })
        });
        self.show_in_sidebar(sessions, cx);
        self.chat.update(cx, |chat, cx| chat.show(shown, cx));
        self.publish_roles(cx);
        self.publish_sampling_chip(cx);
    }

    /// Lists `sessions` in the sidebar with their characters' current pictures.
    fn show_in_sidebar(&mut self, sessions: Vec<SessionSummary>, cx: &mut Context<Self>) {
        let open_id = self.open.as_ref().map(|open| open.id.clone());
        self.portraits.prune();
        let database = self.session.open.as_ref().map(|open| &open.database);
        let pictures = sessions
            .iter()
            .filter_map(|session| {
                let db = database?;
                let slug = session.character_slug.as_deref()?;
                let key = session.character_picture_key.as_deref()?;
                let image = self
                    .portraits
                    .get_or_load(key, || characters::character_picture_for_key(db, slug, key))?;
                Some((session.id.clone(), image))
            })
            .collect();
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.show(sessions, open_id, pictures, cx)
        });
    }

    fn composer_chips(&self, cx: &Context<Self>) -> Entity<ComposerChips> {
        self.chat.read(cx).chips().clone()
    }

    /// The pictures of the listed characters and personas. A choice without one draws a
    /// monogram.
    fn role_pictures(
        &mut self,
        cards: &[CharacterEntry],
        personas: &[PersonaEntry],
    ) -> RolePictures {
        let Some(open) = &self.session.open else {
            return RolePictures::default();
        };
        let db = &open.database;
        let portraits = &mut self.portraits;
        RolePictures {
            characters: pictures_by_slug(
                portraits,
                cards.iter().map(|card| card.slug.as_str()),
                |slug| characters::character_picture_key(db, slug),
                |slug, key| characters::character_picture_for_key(db, slug, key),
            ),
            personas: pictures_by_slug(
                portraits,
                personas.iter().map(|persona| persona.slug.as_str()),
                |slug| characters::persona_picture_key(db, slug),
                |slug, key| characters::persona_picture_for_key(db, slug, key),
            ),
        }
    }

    /// Gives the composer's chips the stored characters and personas, and the open session's
    /// choice.
    fn publish_roles(&mut self, cx: &mut Context<Self>) {
        let Some(db) = self.database() else {
            return;
        };
        let listed = characters::list_characters(db)
            .and_then(|cards| characters::list_personas(db).map(|personas| (cards, personas)));
        let chosen = self.open.as_ref().map(|open| open.chosen.clone());
        let (cards, personas) = match listed {
            Ok(listed) => listed,
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.list_roles");
                let message = format!(
                    "The characters and personas cannot be listed: {}",
                    error_chain(&error)
                );
                self.composer_chips(cx)
                    .update(cx, |chips, cx| chips.show_unavailable(chosen, message, cx));
                return;
            }
        };
        let pictures = self.role_pictures(&cards, &personas);
        self.composer_chips(cx).update(cx, |chips, cx| {
            chips.show(cards, personas, pictures, chosen, cx);
        });
    }

    pub fn backend(&self) -> &BackendState {
        &self.backend
    }

    pub fn sidebar_collapsed(&self) -> bool {
        self.settings.window().sidebar_collapsed
    }

    fn focus_pane(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) {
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
        };
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Focuses the sidebar's search field, bringing a collapsed sidebar back, unless a modal is
    /// open.
    fn search_chats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || window.has_active_dialog(cx) {
            return;
        }
        if self.sidebar_collapsed() {
            self.toggle_sidebar(cx);
        }
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.focus_search(window, cx));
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

    fn expand_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sidebar(cx);
        let collapse = self.sidebar.read(cx).collapse_button_focus().clone();
        window.focus(&collapse, cx);
    }

    /// Persists the sidebar's width once a drag ends. A collapsed sidebar measures zero, so it
    /// keeps the width it had.
    fn save_sidebar_width(&mut self, panes: &Entity<ResizableState>, cx: &mut Context<Self>) {
        let measured = panes
            .read(cx)
            .sizes()
            .get(SIDEBAR_PANEL)
            .filter(|size| **size > px(0.))
            .map(|size| size.as_f32().round());
        self.settings.edit_window(|window| {
            if let Some(width) = measured.filter(|_| !window.sidebar_collapsed) {
                window.sidebar_width = width;
            }
        });
        self.settings.flush();
    }

    /// Probes the backend of `connection` through `client`, unless the latest probe already
    /// asked about this connection. What an earlier probe learned is forgotten.
    fn probe_new_connection(
        &mut self,
        connection: &EffectiveConnectionConfig,
        client: ApiClient,
        cx: &mut Context<Self>,
    ) {
        if self.probed_connection.as_ref() == Some(connection) {
            return;
        }
        self.probed_connection = Some(connection.clone());
        self.backend = BackendState::default();
        self.set_token_counter(None, cx);
        self.probe = Some(self.probe_backend(client, cx));
        cx.notify();
    }

    fn set_token_counter(&mut self, counter: Option<TokenCounter>, cx: &mut Context<Self>) {
        self.token_counter = counter;
        self.chat
            .update(cx, |chat, _| chat.forget_tokenizer_failure());
    }

    /// Runs the application crate's startup probes against `client` on the tokio runtime, folds
    /// each event into the view as it arrives, and then keeps applying the counts the reported
    /// token counter refreshes in the background. The task ends once that counter is dropped.
    fn probe_backend(&mut self, client: ApiClient, cx: &mut Context<Self>) -> Task<()> {
        let (events_tx, mut events_rx) = mpsc::channel(PROBE_EVENT_CAPACITY);
        let (tokenizer_tx, mut tokenizer_rx) = mpsc::channel(TOKENIZER_UPDATE_CAPACITY);
        // The probes call `tokio::spawn`, so they must be started from inside the runtime.
        // No template candidates are passed because the root view does not offer to switch presets.
        let launched = tokio_bridge::spawn(cx, async move {
            probes::spawn_startup_probes(client, tokenizer_tx, events_tx, None);
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = launched.await {
                tracing::error!(error = %error_chain(&error), "app_view.probe_launch");
                let reason = error_chain(&error);
                this.update(cx, |view, cx| {
                    view.backend.model = ModelStatus::Failed(reason);
                    cx.notify();
                })
                .ok();
                return;
            }
            loop {
                let applied = tokio::select! {
                    Some(event) = events_rx.recv() => {
                        this.update(cx, |view, cx| view.apply_startup_event(event, cx))
                    }
                    Some(update) = tokenizer_rx.recv() => this.update(cx, |view, _| {
                        if let Some(counter) = &view.token_counter {
                            counter.apply_update(update);
                        }
                    }),
                    else => return,
                };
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
                self.set_token_counter(Some(counter), cx);
                self.connect_chat(cx);
            }
            StartupEvent::TemplateMatch { .. } => {}
        }
        cx.notify();
    }
}

impl AppView {
    /// The narrow column that stands in for a collapsed sidebar.
    fn collapsed_sidebar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let expand = cx.listener(|view, _, window, cx| view.expand_sidebar(window, cx));
        div()
            .flex_shrink_0()
            .h_full()
            .p_2()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(sidebar::expand_button(&self.expand_sidebar_focus, expand))
    }

    fn render_layout(&self, cx: &Context<Self>) -> AnyElement {
        let layout = self.settings.window();
        let sidebar = resizable_panel()
            .size(px(layout.sidebar_width))
            .size_range(SIDEBAR_WIDTH_RANGE)
            .fixed()
            .visible(!layout.sidebar_collapsed)
            .child(self.sidebar.clone());
        let chat = resizable_panel()
            .size_range(px(CHAT_MIN_WIDTH)..Pixels::MAX)
            .child(self.chat.clone());
        let panes = h_resizable("main-panes")
            .with_state(&self.panes)
            .child(sidebar)
            .child(chat);
        div()
            .flex()
            .size_full()
            .when(layout.sidebar_collapsed, |row| {
                row.child(self.collapsed_sidebar(cx))
            })
            .child(div().flex_1().min_w_0().h_full().child(panes))
            .into_any_element()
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
            Screen::Main => self.render_layout(cx),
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
