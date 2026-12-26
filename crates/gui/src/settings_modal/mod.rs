//! Settings: the modal of configuration values, with a search field and a rail of sections beside
//! the rows of the section on screen.
//!
//! Changing the passkey is an editor of its own: its form takes the place of the rail and the
//! rows. Cancel or Escape returns to Data & security.
//!
//! The view owns its controls and what it displays and reports what the user asked for as a
//! [`SettingsEvent`]. The saved settings are read from the [`SettingsStore`] wherever they are
//! shown. [`AppView`](crate::app_view::AppView) opens it in a dialog, writes the change, has the
//! store take up the file that results and calls `SettingsModal::show`, so the controls hold what
//! was saved, except an input with text typed since it was last committed, or with text that was
//! refused, which stays with the reason beside its row. Values forced by the environment are locked
//! with their source.

mod backups;
mod catalog;
pub(crate) mod choices;
mod field;
mod navigation;
mod os_sign_in;
mod page;
mod row_operation;
mod rows;
mod text;
mod verify;

use std::sync::Arc;

use adamantine_app::backup_points::BackupPoint;
use adamantine_app::backup_verify::VerifyScope;
use adamantine_app::chat::failure::FailureKind;
use adamantine_app::data_dir::DataDirState;
use adamantine_app::data_operation::DataOperations;
use adamantine_app::presets::PresetLibrary;
use adamantine_app::probes::ConnectionReport;
use adamantine_app::remembered_device::Gate;
use adamantine_app::settings::{
    Connection, NumberSetting, PromptKind, SettingChange, SettingRefusal, SettingsWriteError,
};
use adamantine_app::theme_store::same_theme_name;
use adamantine_core::config::{AuthKind, ChatWidth, Config, ServerTemplateMatch, ThemeChoice};
use adamantine_core::persona::PersonaId;
use adamantine_core::preset::PresetKind;
use adamantine_core::text::error_chain;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Role, ScrollHandle,
    SharedString, Size, Styled, Subscription, Window, actions, prelude::*, px, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{h_flex, v_flex};
use uuid::Uuid;

use self::backups::Backups;
pub use self::backups::{
    BACK_UP_NOW_SELECTOR, BACKUP_INDEX_NOTICE_SELECTOR, BACKUP_POINTS_NOTICE_SELECTOR,
    INDEX_UNAVAILABLE_NOTE, REPLACE_DATABASE_SELECTOR, backup_point_date_selector,
    backup_point_selector, backup_point_status_selector, check_with_passkey_selector,
    restore_selector,
};
use self::catalog::{Conditions, matching_rows, section_rows, selection_for};
pub use self::catalog::{Row, Section};
pub use self::choices::option_title_selector;
use self::choices::{Choice, ChoiceSelect, choice_select, show_choice};
pub use self::field::{Field, FieldView};
pub use self::page::NOTICE_SELECTOR;
pub use self::row_operation::{
    CANCEL_OPERATION_SELECTOR, EXPORT_DATABASE_SELECTOR, REBUILD_INDEX_SELECTOR,
};
pub(crate) use self::row_operation::{RowOperation, RowResult};
pub(crate) use self::rows::RowStatus;
use self::text::write_failure_text;
use self::text::{Refusal, TextEntry, TextSetting, refusal_text};
pub(crate) use self::text::{
    UnsavedSetting, blocking_text, blocks, left_unsaved, setting_title, unsaved_report,
    unsaved_settings,
};
pub use self::verify::{FULL_CHECK_SELECTOR, VERIFY_SELECTOR};
use crate::confirm;
use crate::dialog_controls::{DIALOG_BORDER, TRAIL_SEPARATOR, dialog_size, room, tab_stop_focus};
use crate::feedback_line;
use crate::keyboard::{SETTINGS_CONTEXT, SETTINGS_PASSKEY_CONTEXT};
use crate::passkey_dialog::{PasskeyDialog, PasskeyDialogEvent};
use crate::settings::SettingsStore;
use crate::tokio_bridge::TokioBridgeError;

pub const SETTINGS_SELECTOR: &str = "settings";
pub const CLOSE_SELECTOR: &str = "settings-close";
pub const SEARCH_SELECTOR: &str = "settings-search";
pub const NAV_SELECTOR: &str = "settings-nav";
/// Names the list of sections, whose frame shows that it has the keyboard.
pub const RAIL_SELECTOR: &str = "settings-rail";
pub const BREADCRUMB_SELECTOR: &str = "settings-breadcrumb";
pub const EMPTY_SEARCH_SELECTOR: &str = "settings-no-match";
pub const SEND_WITH_ENTER_SELECTOR: &str = "settings-send-with-enter";
pub const SHOW_THINKING_SELECTOR: &str = "settings-show-thinking";
pub const THEME_SELECTOR: &str = "settings-theme";
pub const AUTH_SELECTOR: &str = "settings-auth";
pub const TLS_SELECTOR: &str = "settings-tls-skip-verify";
pub const TEST_CONNECTION_SELECTOR: &str = "settings-test-connection";
pub const OPEN_PASSKEY_DIALOG_SELECTOR: &str = "settings-change-passkey";
pub const FORGET_DEVICE_SELECTOR: &str = "settings-forget-device";
pub const OS_SIGN_IN_SELECTOR: &str = "settings-os-sign-in";
pub const OS_SIGN_IN_INSTALL_SELECTOR: &str = "settings-os-sign-in-install";
pub const OS_SIGN_IN_MANUAL_STEPS_SELECTOR: &str = "settings-os-sign-in-manual-steps";
pub const BACKUPS_ENABLED_SELECTOR: &str = "settings-backups-enabled";
pub const FILES_ENABLED_SELECTOR: &str = "settings-files-enabled";
pub const CONDENSING_ENABLED_SELECTOR: &str = "settings-condensing-enabled";
pub const SUMMARY_API_URL_SELECTOR: &str = "settings-summary-api-url";
pub const SERVER_TEMPLATE_MATCH_SELECTOR: &str = "settings-server-template-match";
pub const FORGET_DISMISSED_TEMPLATES_SELECTOR: &str = "settings-forget-dismissed-templates";

/// The smallest the modal is drawn; it grows with the window and shrinks to fit a smaller one.
pub(crate) const DIALOG_MINIMUM_SIZE: Size<Pixels> = size(px(820.), px(540.));
const PAGE_PADDING_X: Pixels = px(20.);
const BODY_PADDING_Y: Pixels = px(8.);

const AUTH_KINDS: [AuthKind; 5] = [
    AuthKind::None,
    AuthKind::Basic,
    AuthKind::Bearer,
    AuthKind::Header,
    AuthKind::Query,
];

actions!(settings_modal, [FocusSearch, LeavePasskeyForm]);

/// Names an authentication mode's option in the open select.
pub fn auth_mode_selector(kind: AuthKind) -> &'static str {
    match kind {
        AuthKind::None => "settings-auth-none",
        AuthKind::Basic => "settings-auth-basic",
        AuthKind::Bearer => "settings-auth-bearer",
        AuthKind::Header => "settings-auth-header",
        AuthKind::Query => "settings-auth-query",
    }
}

/// Names Edit… beside the theme select, which opens the theme chosen or a copy of the built-in
/// shown.
pub const THEME_SELECT_EDIT_SELECTOR: &str = "settings-theme-edit";

/// Names the chat width select.
pub const CHAT_WIDTH_SELECTOR: &str = "settings-chat-width";

/// Names a width's option in the open chat width select.
pub fn chat_width_option_selector(width: ChatWidth) -> &'static str {
    match width {
        ChatWidth::Thin => "settings-chat-width-option-thin",
        ChatWidth::Medium => "settings-chat-width-option-medium",
        ChatWidth::Wide => "settings-chat-width-option-wide",
    }
}

/// Names a theme's option in the open theme select.
pub fn theme_option_selector(choice: &ThemeChoice) -> String {
    match choice {
        ThemeChoice::Default => format!("{THEME_SELECTOR}-option-default"),
        ThemeChoice::Light => format!("{THEME_SELECTOR}-option-light"),
        ThemeChoice::Dark => format!("{THEME_SELECTOR}-option-dark"),
        ThemeChoice::Custom(name) => format!("{THEME_SELECTOR}-option-custom-{}", name.as_str()),
    }
}

/// Names the select of a default preset.
pub fn preset_select_selector(kind: PresetKind) -> &'static str {
    match kind {
        PresetKind::Instruct => "settings-instruct-preset",
        PresetKind::Context => "settings-context-preset",
        PresetKind::Reasoning => "settings-reasoning-preset",
    }
}

/// Names Edit… beside the select of a default preset.
pub fn preset_edit_selector(kind: PresetKind) -> String {
    format!("{}-edit", preset_select_selector(kind))
}

/// The warning of a default preset whose configured preset is not stored, naming `used`, the
/// kind's default in use in its place.
fn unresolved_warning(used: &str) -> String {
    format!("The chosen preset no longer exists; using \"{used}\"")
}

/// Names a preset's option in an open select.
pub fn preset_option_selector(id: Uuid) -> String {
    format!("settings-preset-option-{id}")
}

/// Names the select of the default persona.
pub const DEFAULT_PERSONA_SELECTOR: &str = "settings-default-persona";
/// Names Edit… beside the select of the default persona.
pub const DEFAULT_PERSONA_EDIT_SELECTOR: &str = "settings-default-persona-edit";
/// Names the error marker of the default persona select, drawn while the persona the config
/// names is not stored.
pub const DEFAULT_PERSONA_MARKER_SELECTOR: &str = "settings-default-persona-marker";

/// Names a persona's option, or the "None" option, in the open select of the default persona.
pub fn default_persona_option_selector(persona: Option<&PersonaId>) -> String {
    match persona {
        Some(id) => format!("settings-default-persona-option-{id}"),
        None => "settings-default-persona-option-none".to_owned(),
    }
}

/// Names the input of a number.
pub fn number_selector(number: NumberSetting) -> &'static str {
    match number {
        NumberSetting::KeepAllDays => "settings-keep-all-days",
        NumberSetting::KeepDailyDays => "settings-keep-daily-days",
        NumberSetting::KeepWeeklyDays => "settings-keep-weekly-days",
        NumberSetting::RebaseThresholdPercent => "settings-rebase-threshold-percent",
        NumberSetting::RebaseHardCeiling => "settings-rebase-hard-ceiling",
        NumberSetting::PerFileBytes => "settings-per-file-limit",
        NumberSetting::PerMessageBytes => "settings-per-message-limit",
        NumberSetting::ContextSize => "settings-context-size",
        NumberSetting::TriggerPercent => "settings-trigger-percent",
        NumberSetting::KeptMessages => "settings-kept-messages",
        NumberSetting::MaxConsecutiveReplies => "settings-max-consecutive-replies",
    }
}

/// Names the text area of a prompt.
pub fn prompt_selector(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::File => "settings-file-summary-prompt",
        PromptKind::Session => "settings-session-summary-prompt",
        PromptKind::SpeakerNudge => "settings-speaker-nudge",
    }
}

/// Names the button that expands or collapses a prompt.
pub fn prompt_expand_selector(kind: PromptKind) -> String {
    format!("{}-expand", prompt_selector(kind))
}

/// Names the button that restores the default of a prompt.
pub fn prompt_reset_selector(kind: PromptKind) -> String {
    format!("{}-reset", prompt_selector(kind))
}

/// Names a match behaviour's option in the open select of the server template row.
pub fn server_template_match_option_selector(mode: ServerTemplateMatch) -> &'static str {
    match mode {
        ServerTemplateMatch::Ask => "settings-server-template-match-ask",
        ServerTemplateMatch::Always => "settings-server-template-match-always",
        ServerTemplateMatch::Never => "settings-server-template-match-never",
    }
}

fn server_template_match_label(mode: ServerTemplateMatch) -> &'static str {
    match mode {
        ServerTemplateMatch::Ask => "Suggest it",
        ServerTemplateMatch::Always => "Switch to it",
        ServerTemplateMatch::Never => "Do nothing",
    }
}

/// The title of the dismissed templates row, with their count once it is known.
fn dismissed_templates_title(count: Option<u64>) -> SharedString {
    let title = Row::DismissedTemplates.title();
    match count {
        Some(count) => format!("{title} ({count})").into(),
        None => title.into(),
    }
}

/// Names a section's rail entry.
pub fn section_selector(section: Section) -> &'static str {
    match section {
        Section::General => "settings-section-general",
        Section::Connection => "settings-section-connection",
        Section::Appearance => "settings-section-appearance",
        Section::Generation => "settings-section-generation",
        Section::DataSecurity => "settings-section-data-security",
        Section::About => "settings-section-about",
    }
}

/// Names a row while it is on screen.
pub fn settings_row_selector(row: Row) -> String {
    format!("settings-row-{}", row.key())
}

/// Names the description under a row's title by the words it shows.
pub fn settings_description_selector(description: &str) -> String {
    format!("settings-description-{description}")
}

/// Names a note under a row by the words it shows.
pub fn settings_note_selector(note: &str) -> String {
    format!("settings-note-{note}")
}

/// Names what `row` says in place of its description.
pub fn settings_status_selector(row: Row) -> String {
    format!("settings-status-{}", row.key())
}

/// Names the Details button of [`settings_status_selector`]'s line.
pub fn settings_status_details_selector(row: Row) -> String {
    feedback_line::details_selector(&settings_status_selector(row))
}

fn auth_label(kind: AuthKind) -> &'static str {
    match kind {
        AuthKind::None => "None",
        AuthKind::Basic => "Basic",
        AuthKind::Bearer => "Bearer",
        AuthKind::Header => "Custom header",
        AuthKind::Query => "Query parameter",
    }
}

fn chat_width_label(width: ChatWidth) -> &'static str {
    match width {
        ChatWidth::Thin => "Thin",
        ChatWidth::Medium => "Medium",
        ChatWidth::Wide => "Wide",
    }
}

/// The choice of the listed custom theme called `name`.
fn custom_choice(name: &str) -> ThemeChoice {
    #[expect(
        clippy::expect_used,
        reason = "the theme store lists no empty name, and none that is a keyword"
    )]
    ThemeChoice::try_from(name.to_owned()).expect("a listed theme name is a valid choice")
}

fn theme_choice_title(choice: &ThemeChoice) -> &str {
    match choice {
        ThemeChoice::Default => "Default",
        ThemeChoice::Light => "Light",
        ThemeChoice::Dark => "Dark",
        ThemeChoice::Custom(name) => name.as_str(),
    }
}

/// The last "test connection" request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConnectionTest {
    #[default]
    Idle,
    Running,
    Done(ConnectionReport),
    /// The task that ran the test ended without a report, for this reason.
    Stopped(String),
}

impl ConnectionTest {
    /// What the Test connection row says, or `None` before a test has run.
    pub fn message(&self) -> Option<String> {
        match self {
            ConnectionTest::Idle => None,
            ConnectionTest::Running => Some("Testing the connection…".to_owned()),
            ConnectionTest::Done(ConnectionReport::Reachable { model }) => {
                Some(format!("Connected. Model: {model}"))
            }
            // What happened leads, and the address and the whole answer follow.
            ConnectionTest::Done(ConnectionReport::Failed { url, reason, kind }) => Some(format!(
                "{}\nCould not use {url}: {reason}",
                test_failure_text(kind)
            )),
            ConnectionTest::Stopped(reason) => Some(format!("Could not use the server: {reason}")),
        }
    }
}

/// What a failed connection test says first, ahead of the address and the whole reason.
fn test_failure_text(kind: &FailureKind) -> String {
    let sentence = match kind {
        FailureKind::LoginHeaderName => {
            "The header name is empty or has a character that is not allowed"
        }
        FailureKind::LoginValue => {
            "The header value or token has a character that cannot be sent, such as a line break"
        }
        FailureKind::NotAnAddress => "The API URL is not a whole http or https address",
        FailureKind::NothingListening => {
            "Could not reach the server: nothing is running at this address"
        }
        FailureKind::NotSecure => "Could not make a secure connection",
        FailureKind::NoAnswer => "Could not reach the server: no answer",
        FailureKind::Refused { status, said } if said.is_empty() => {
            return format!("The server answered {status}");
        }
        FailureKind::Refused { status, said } => {
            return format!("The server answered {status}: {said}");
        }
        FailureKind::ServerError { .. } => "The server stopped with an error",
        FailureKind::ConnectionLost => "The connection was lost",
        FailureKind::Unreadable => "The server's answer does not name a model",
    };
    sentence.to_owned()
}

/// What the About section shows of the running build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct About {
    pub version: String,
    /// The channel update checks compare this build against.
    pub channel: String,
}

#[derive(Clone, PartialEq)]
pub enum SettingsEvent {
    Change(SettingChange),
    /// Edit… beside the theme select.
    EditTheme,
    /// Edit… beside the select of the default persona, with the persona it names.
    EditPersona(PersonaId),
    /// Edit… beside the select of the default preset of this kind.
    EditPreset(PresetKind),
    /// Forget beside the dismissed template suggestions.
    ForgetDismissedTemplates,
    TestConnection,
    ChangePasskey,
    ForgetThisDevice,
    /// The "Require OS sign-in to unlock" switch, turned to this gate.
    RequireOsSignIn(Gate),
    /// Set up OS sign-in… on the locked OS sign-in row.
    InstallPolkitAction,
    BackUpNow,
    Verify(VerifyScope),
    RebuildIndex,
    /// Replace database's Replace…, before its file is chosen.
    ReplaceDatabase,
    /// Export database's Export…, before its destination is chosen.
    ExportDatabase,
    /// Restore… on this backup point, which the list says was taken at `taken`.
    Restore {
        point: BackupPoint,
        taken: String,
    },
    /// "Check with its passkey…" on the backup point with this id.
    CheckWithPasskey(String),
}

/// The theme select.
struct ThemeSelect {
    select: ChoiceSelect<ThemeChoice>,
    /// The names of the custom themes, which the select lists in order after Default, Light and
    /// Dark.
    names: Vec<String>,
}

/// The select of the default persona.
struct PersonaSelect {
    select: ChoiceSelect<Option<PersonaId>>,
    /// The stored personas as last read, in the select's order, or `None` until they are.
    stored: Option<Vec<(PersonaId, String)>>,
}

const PRESET_KINDS: [PresetKind; 3] = [
    PresetKind::Instruct,
    PresetKind::Context,
    PresetKind::Reasoning,
];

/// The selects of the default presets.
struct PresetSelects {
    instruct: ChoiceSelect<Uuid>,
    context: ChoiceSelect<Uuid>,
    reasoning: ChoiceSelect<Uuid>,
    /// The stored presets they list, or `None` until they are read.
    stored: Option<Arc<PresetLibrary>>,
    /// Why the stored presets could not be read, for as long as they cannot.
    unread: Option<SharedString>,
}

impl PresetSelects {
    fn get(&self, kind: PresetKind) -> &ChoiceSelect<Uuid> {
        match kind {
            PresetKind::Instruct => &self.instruct,
            PresetKind::Context => &self.context,
            PresetKind::Reasoning => &self.reasoning,
        }
    }
}

/// The change-passkey form while it is shown in place, redrawn as its state changes.
struct ShownPasskeyForm {
    form: Entity<PasskeyDialog>,
    _redraw: Subscription,
}

/// What the "Require OS sign-in to unlock" row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsSignIn {
    /// Whether the remembered entry requires OS re-authentication: the switch is on.
    pub gate: Gate,
    /// Why the switch cannot be turned on, or `None` when it can.
    pub lock: Option<OsSignInLock>,
    /// Why the last change or install was not made, shown inline in the row.
    pub problem: Option<String>,
    /// What runs for the row.
    pub activity: OsSignInActivity,
}

impl Default for OsSignIn {
    fn default() -> Self {
        Self {
            gate: Gate::Ungated,
            lock: None,
            problem: None,
            activity: OsSignInActivity::Idle,
        }
    }
}

impl OsSignIn {
    /// Whether anything runs for the row, so that nothing else can start.
    pub fn busy(&self) -> bool {
        self.activity != OsSignInActivity::Idle
    }

    /// Whether the switch can be turned to `gate`. A lock stops turning it on, which needs the
    /// check, but never turning it off, which needs none: that would trap a gated entry.
    pub(crate) fn can_turn(&self, gate: Gate) -> bool {
        !self.busy() && (self.lock.is_none() || gate == Gate::Ungated)
    }

    /// What the lock offers about a missing polkit action.
    pub(crate) fn install(&self) -> PolkitInstall {
        self.lock
            .as_ref()
            .map_or(PolkitInstall::NotOffered, |lock| lock.install)
    }

    /// Whether Set up OS sign-in… can start: it is offered and nothing else runs, so two
    /// installs never run at once.
    pub(crate) fn can_install(&self) -> bool {
        !self.busy() && self.install() == PolkitInstall::Offered
    }
}

/// Why the OS sign-in switch cannot be turned on: the check cannot run here, or the entry
/// cannot be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsSignInLock {
    /// The reason, shown in the row.
    pub reason: String,
    /// What the row offers when the reason is a missing polkit action.
    pub install: PolkitInstall,
}

/// What runs for the OS sign-in row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsSignInActivity {
    Idle,
    /// The entry is being read or rewritten, or the check is running.
    Working,
    /// The polkit action is being installed, and the row shows its progress.
    Installing,
}

/// What the OS sign-in row offers about a missing polkit action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolkitInstall {
    /// Nothing to install, or this build has no way to install it.
    NotOffered,
    /// The action is missing: the row offers Set up OS sign-in….
    Offered,
    /// There is no `pkexec` to install it, so the row links to the manual steps.
    ManualSteps,
}

pub struct SettingsModal {
    settings: Entity<SettingsStore>,
    section: Section,
    search: Entity<InputState>,
    theme: ThemeSelect,
    chat_width_select: ChoiceSelect<ChatWidth>,
    auth_select: ChoiceSelect<AuthKind>,
    presets: PresetSelects,
    default_persona: PersonaSelect,
    template_match_select: ChoiceSelect<ServerTemplateMatch>,
    /// How many templates are dismissed, once read.
    dismissed_templates: Option<u64>,
    about: About,
    test: ConnectionTest,
    /// The connection settings that `test` is about, unless it is [`ConnectionTest::Idle`].
    tested: Option<Connection>,
    os_sign_in: OsSignIn,
    /// Whether the directory has a passkey, which its row and some backup facts depend on.
    encrypted: bool,
    passkey_form: Option<ShownPasskeyForm>,
    /// Where the focus returns when the passkey form is left.
    passkey_button_focus: FocusHandle,
    backups: Backups,
    /// Whether the next check of "Check backups" is a full one.
    full_check: bool,
    /// How the last operation of each of the rows that run one ended.
    results: Vec<(Row, RowResult)>,
    /// The row whose result has just been said, which the next frame scrolls into view.
    reveal: Option<Row>,
    /// The row whose action a refused setting or a failed write kept from starting, and why.
    not_started: Option<(Row, SharedString)>,
    /// Why something that no row owns did not happen. The header, which every page shows, says
    /// it until another section is chosen, a newer one takes its place or a write of settings
    /// ends it.
    notice: Option<SharedString>,
    /// The long data operation that runs, shown in the row that started it.
    operation: Option<RowOperation>,
    /// An input for each of [`TextSetting::all`], in its order.
    texts: Vec<TextEntry>,
    focus: FocusHandle,
    rail_focus: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsModal {}

impl Focusable for SettingsModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsModal {
    /// `directory` says whether the open directory has a passkey. `operations` is the app's data
    /// operation state, which decides whether Back up now can run and what it shows meanwhile.
    pub(crate) fn new(
        about: About,
        settings: Entity<SettingsStore>,
        directory: DataDirState,
        operations: DataOperations,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings"));
        let search_subscription = cx.subscribe(&search, |view, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                view.follow_search(cx);
            }
        });
        let texts = TextSetting::all()
            .map(|setting| TextEntry::new(setting, window, cx))
            .collect();

        let modes =
            AUTH_KINDS.map(|kind| Choice::new(kind, auth_label(kind), auth_mode_selector(kind)));
        let (auth_select, auth_subscription) =
            choice_select(modes.to_vec(), window, cx, Self::choose_auth_mode);

        let match_modes = ServerTemplateMatch::ALL.map(|mode| {
            Choice::new(
                mode,
                server_template_match_label(mode),
                server_template_match_option_selector(mode),
            )
        });
        let (template_match_select, template_match_subscription) =
            choice_select(match_modes.to_vec(), window, cx, |_, mode, _, cx| {
                cx.emit(SettingsEvent::Change(SettingChange::ServerTemplateMatch(
                    mode,
                )));
            });

        let mut subscriptions = vec![
            cx.observe(&settings, |_, _, cx| cx.notify()),
            search_subscription,
            auth_subscription,
            template_match_subscription,
        ];
        let mut preset_select = |kind: PresetKind| {
            let (select, subscription) =
                choice_select(Vec::new(), window, cx, move |_, id, _, cx| {
                    cx.emit(SettingsEvent::Change(SettingChange::DefaultPreset(
                        kind, id,
                    )));
                });
            subscriptions.push(subscription);
            select
        };
        let presets = PresetSelects {
            instruct: preset_select(PresetKind::Instruct),
            context: preset_select(PresetKind::Context),
            reasoning: preset_select(PresetKind::Reasoning),
            stored: None,
            unread: None,
        };
        let (persona_select, persona_subscription) =
            choice_select(Vec::new(), window, cx, |_, persona, _, cx| {
                cx.emit(SettingsEvent::Change(SettingChange::DefaultPersona(
                    persona,
                )));
            });
        subscriptions.push(persona_subscription);
        let (theme_select, theme_subscription) =
            choice_select(Vec::new(), window, cx, |_, choice, _, cx| {
                cx.emit(SettingsEvent::Change(SettingChange::Theme(choice)));
            });
        subscriptions.push(theme_subscription);
        let widths = ChatWidth::ALL.map(|width| {
            Choice::new(
                width,
                chat_width_label(width),
                chat_width_option_selector(width),
            )
        });
        let (chat_width_select, chat_width_subscription) =
            choice_select(widths.to_vec(), window, cx, |_, width, _, cx| {
                cx.emit(SettingsEvent::Change(SettingChange::ChatWidth(width)));
            });
        subscriptions.push(chat_width_subscription);

        Self {
            settings,
            section: Section::General,
            search,
            chat_width_select,
            theme: ThemeSelect {
                select: theme_select,
                names: Vec::new(),
            },
            auth_select,
            presets,
            default_persona: PersonaSelect {
                select: persona_select,
                stored: None,
            },
            template_match_select,
            dismissed_templates: None,
            about,
            test: ConnectionTest::Idle,
            tested: None,
            os_sign_in: OsSignIn::default(),
            encrypted: directory == DataDirState::Encrypted,
            passkey_form: None,
            passkey_button_focus: cx.focus_handle().tab_stop(true),
            backups: Backups::new(operations, cx),
            full_check: false,
            notice: None,
            results: Vec::new(),
            reveal: None,
            not_started: None,
            operation: None,
            texts,
            focus: cx.focus_handle(),
            rail_focus: tab_stop_focus(cx),
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn search_focus(&self, cx: &App) -> FocusHandle {
        self.search.read(cx).focus_handle(cx)
    }

    /// Shows `section`, ending any search.
    pub(crate) fn select_section(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.section = section;
        // What it said is about something that the new section does not show.
        self.notice = None;
        self.scroll.set_offset(gpui::Point::default());
        cx.notify();
    }

    /// The trail naming what is on screen: the selected section, the passkey form, or only
    /// Settings over the results of a search, which come from several sections.
    pub fn breadcrumb(&self, cx: &App) -> String {
        let (leading, name) = self.trail(cx);
        [leading, vec![name]].concat().join(TRAIL_SEPARATOR)
    }

    /// The parts of [`Self::breadcrumb`]: what leads to what is on screen, then its own name.
    fn trail(&self, cx: &App) -> (Vec<&'static str>, &'static str) {
        match self.passkey_form {
            Some(_) => (
                vec!["Settings", Section::DataSecurity.label()],
                "Change passkey",
            ),
            None if self.query(cx).is_empty() => (vec!["Settings"], self.section.label()),
            None => (Vec::new(), "Settings"),
        }
    }

    /// The selected section, unless a search that matches nothing leaves no section on screen.
    pub(crate) fn shown_section(&self, cx: &App) -> Option<Section> {
        (!self.visible_rows(cx).is_empty()).then_some(self.section)
    }

    /// The passkey form, while it is shown in place of the sections.
    pub(crate) fn passkey_form(&self) -> Option<&Entity<PasskeyDialog>> {
        self.passkey_form.as_ref().map(|shown| &shown.form)
    }

    pub(crate) fn show_passkey_form(
        &mut self,
        form: Entity<PasskeyDialog>,
        cx: &mut Context<Self>,
    ) {
        let redraw = cx.observe(&form, |_, _, cx| cx.notify());
        self.passkey_form = Some(ShownPasskeyForm {
            form,
            _redraw: redraw,
        });
        self.notice = None;
        cx.notify();
    }

    /// Clears what is typed into the passkey form, if it is shown.
    pub(crate) fn clear_passkey_entries(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.passkey_form() {
            form.update(cx, |form, cx| form.clear_entries(window, cx));
        }
    }

    pub(crate) fn close_passkey_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_passkey_entries(window, cx);
        if self.passkey_form.take().is_some() {
            window.focus(&self.passkey_button_focus, cx);
            cx.notify();
        }
    }

    /// Whether a passkey change is running, which must finish before its form can be left or
    /// Settings closed.
    pub(crate) fn is_changing_passkey(&self, cx: &App) -> bool {
        self.passkey_form
            .as_ref()
            .is_some_and(|shown| shown.form.read(cx).is_busy())
    }

    /// Leaves the passkey form as its Cancel button does.
    fn leave_passkey_form(&mut self, cx: &mut Context<Self>) {
        if self.is_changing_passkey(cx) {
            return;
        }
        if let Some(shown) = &self.passkey_form {
            shown
                .form
                .update(cx, |_, cx| cx.emit(PasskeyDialogEvent::Cancel));
        }
    }

    pub fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().to_string()
    }

    /// The settings as saved: the switches show them, and typed text is compared with them.
    fn saved<'a>(&self, cx: &'a App) -> &'a Config {
        self.settings.read(cx).saved()
    }

    /// Whether the "Send with Enter" switch is on.
    pub fn sends_with_enter(&self, cx: &App) -> bool {
        self.saved(cx).composer.send_with_enter
    }

    /// Whether the "Show thinking by default" switch is on.
    pub fn shows_thinking(&self, cx: &App) -> bool {
        self.saved(cx).messages.show_thinking
    }

    pub fn about(&self) -> &About {
        &self.about
    }

    /// Whether the open directory has a remembered device, which is when "Forget this device" is
    /// offered.
    pub fn device_remembered(&self, cx: &App) -> bool {
        self.saved(cx).unlock.remember_device
    }

    /// What the "Require OS sign-in to unlock" row shows.
    pub fn os_sign_in(&self) -> &OsSignIn {
        &self.os_sign_in
    }

    pub fn connection_test(&self) -> &ConnectionTest {
        &self.test
    }

    /// What the header says: why something that belongs to no section did not happen, else why
    /// the presets could not be read.
    pub fn error(&self) -> Option<String> {
        self.header_message().map(|shown| shown.to_string())
    }

    fn header_message(&self) -> Option<SharedString> {
        self.notice.clone().or_else(|| self.presets.unread.clone())
    }

    pub fn is_masked(&self, field: Field, cx: &App) -> bool {
        self.entry(TextSetting::Field(field)).is_masked(cx)
    }

    /// What `field` shows now and whether it can be edited.
    pub fn field(&self, field: Field, cx: &App) -> FieldView {
        FieldView {
            value: self.entry(TextSetting::Field(field)).text(cx),
            locked_by: self.locked_reason(Row::AuthField(field), cx),
        }
    }

    /// The names the default-preset select of `kind` lists, in order.
    pub fn preset_names(&self, kind: PresetKind) -> Vec<String> {
        let stored = self.presets.stored.iter();
        stored
            .flat_map(|stored| stored.options(kind))
            .map(|option| option.name)
            .collect()
    }

    /// The preset of `kind` in use, once the presets are read.
    fn preset_in_use(&self, kind: PresetKind, cx: &App) -> Option<Uuid> {
        let stored = self.presets.stored.as_ref()?;
        Some(stored.chosen_id(kind, self.saved(cx)))
    }

    /// What the warning in the default-preset row of `kind` says, while it shows one: the
    /// config names no stored preset, and the kind's default is in use in its place.
    pub fn preset_warning(&self, kind: PresetKind, cx: &App) -> Option<String> {
        self.presets
            .stored
            .as_ref()?
            .unresolved_choices(self.saved(cx))
            .into_iter()
            .find(|choice| choice.setting == kind.setting())
            .map(|choice| unresolved_warning(&choice.used))
    }

    /// The preset the default-preset select of `kind` shows as chosen.
    pub fn chosen_preset(&self, kind: PresetKind, cx: &App) -> Option<Uuid> {
        self.presets.get(kind).read(cx).selected_value().copied()
    }

    /// The custom theme names the theme select lists after Default, Light and Dark, in order.
    pub fn theme_names(&self) -> &[String] {
        &self.theme.names
    }

    /// The configured custom theme name the theme select shows with its error marker, because it
    /// is no theme the select lists.
    pub fn unavailable_theme<'a>(&self, cx: &'a App) -> Option<&'a str> {
        let chosen = self.saved(cx).appearance.theme.custom_name()?;
        self.listed_theme(chosen).is_none().then_some(chosen)
    }

    /// The custom theme the select lists as `name`, in the theme's own spelling: names match
    /// whatever their case.
    fn listed_theme(&self, name: &str) -> Option<&String> {
        self.theme
            .names
            .iter()
            .find(|listed| same_theme_name(listed, name))
    }

    /// Whether the saved theme is a custom one that the select lists, which Edit… opens itself.
    fn custom_theme_shown(&self, cx: &App) -> bool {
        self.saved(cx)
            .appearance
            .theme
            .custom_name()
            .is_some_and(|name| self.listed_theme(name).is_some())
    }

    /// The theme the select shows as chosen.
    pub fn chosen_theme(&self, cx: &App) -> Option<ThemeChoice> {
        self.theme.select.read(cx).selected_value().cloned()
    }

    /// The authentication mode the select shows as chosen.
    pub fn selected_auth(&self, cx: &App) -> Option<AuthKind> {
        self.auth_select.read(cx).selected_value().copied()
    }

    fn entry(&self, setting: TextSetting) -> &TextEntry {
        &self.texts[setting.position()]
    }

    fn entry_mut(&mut self, setting: TextSetting) -> &mut TextEntry {
        &mut self.texts[setting.position()]
    }

    /// What the text area of the `kind` prompt holds now, saved or not.
    pub fn prompt_text(&self, kind: PromptKind, cx: &App) -> String {
        self.entry(TextSetting::Prompt(kind)).text(cx)
    }

    /// Why the control of `row` cannot be used, such as "Set by ADAMANTINE_API_URL".
    pub fn locked_reason(&self, row: Row, cx: &App) -> Option<String> {
        match row {
            Row::Passkey
            | Row::BackUpNow
            | Row::Verify
            | Row::RebuildIndex
            | Row::ReplaceDatabase => {
                return self.backups.index_unavailable_note();
            }
            Row::OsSignIn => {
                return self
                    .os_sign_in
                    .lock
                    .as_ref()
                    .map(|lock| lock.reason.clone());
            }
            _ => {}
        }
        let field = match row {
            Row::ApiUrl => Field::ApiUrl,
            Row::AuthField(field) => field,
            _ => return None,
        };
        let variable = field.set_by(self.settings.read(cx).environment())?;
        Some(format!("Set by {variable}"))
    }

    /// Puts the saved settings back into every control, except an input on offer that holds text
    /// of the user's own.
    pub(crate) fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let auth_kind = self.auth_kind(cx);
        for entry in &mut self.texts {
            if !(entry.is_unsaved() && entry.setting.is_offered(auth_kind)) {
                let saved = entry.setting.saved(self.settings.read(cx));
                entry.show(saved, window, cx);
            }
        }
        let in_use = self.settings.read(cx).connection();
        if self.tested.as_ref().is_some_and(|tested| tested != in_use) {
            self.tested = None;
            self.test = ConnectionTest::Idle;
        }
        let saved = self.saved(cx).clone();
        self.show_chosen_persona(window, cx);
        self.show_chosen_theme(window, cx);
        self.show_presets_in_use(window, cx);
        let match_mode = saved.server_template_match;
        let width = saved.appearance.chat_width;
        show_choice(&self.auth_select, &auth_kind, window, cx);
        show_choice(&self.template_match_select, &match_mode, window, cx);
        show_choice(&self.chat_width_select, &width, window, cx);
        cx.notify();
    }

    /// Offers "None" and the stored `personas` as the default persona, showing the one the saved
    /// config names.
    pub(crate) fn show_personas(
        &mut self,
        personas: Vec<(PersonaId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choices: Vec<_> = std::iter::once(Choice::new(
            None,
            "None",
            default_persona_option_selector(None),
        ))
        .chain(personas.iter().map(|(id, name)| {
            Choice::new(
                Some(id.clone()),
                name.clone(),
                default_persona_option_selector(Some(id)),
            )
        }))
        .collect();
        self.default_persona.stored = Some(personas);
        self.default_persona
            .select
            .update(cx, |select, cx| select.set_items(choices, window, cx));
        self.show_chosen_persona(window, cx);
        cx.notify();
    }

    /// Shows the persona the saved config names as chosen, or none chosen when it names one that
    /// is not stored.
    fn show_chosen_persona(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let configured = self.saved(cx).default_persona.clone();
        let stored = self.default_persona.stored.is_some();
        let listed = self.stored_default_persona(cx).is_some();
        self.default_persona.select.update(cx, |select, cx| {
            if listed || configured.is_none() {
                select.set_selected_value(&configured, window, cx);
            } else if stored {
                select.set_selected_index(None, window, cx);
            }
        });
    }

    /// The configured default persona, when it is one of the stored personas.
    fn stored_default_persona<'a>(&self, cx: &'a App) -> Option<&'a PersonaId> {
        let configured = self.saved(cx).default_persona.as_ref()?;
        self.default_persona
            .stored
            .as_ref()?
            .iter()
            .any(|(id, _)| id == configured)
            .then_some(configured)
    }

    /// Whether the config names a default persona that is not stored.
    fn default_persona_missing(&self, cx: &App) -> bool {
        self.saved(cx).default_persona.is_some()
            && self.default_persona.stored.is_some()
            && self.stored_default_persona(cx).is_none()
    }

    /// The names the default persona select lists after "None", in order.
    pub fn persona_names(&self) -> Vec<String> {
        self.default_persona
            .stored
            .iter()
            .flatten()
            .map(|(_, name)| name.clone())
            .collect()
    }

    /// The persona the default persona select shows as chosen: `Some(None)` for "None", and
    /// `None` while it shows no choice.
    pub fn chosen_default_persona(&self, cx: &App) -> Option<Option<PersonaId>> {
        self.default_persona
            .select
            .read(cx)
            .selected_value()
            .cloned()
    }

    /// Shows `count` dismissed templates in their row, which offers Forget while there are any.
    pub(crate) fn show_dismissed_templates(&mut self, count: u64, cx: &mut Context<Self>) {
        self.dismissed_templates = Some(count);
        cx.notify();
    }

    /// Offers the `stored` presets as defaults, showing the ones in use.
    pub(crate) fn show_presets(
        &mut self,
        stored: Arc<PresetLibrary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for kind in PRESET_KINDS {
            let choices: Vec<_> = stored
                .options(kind)
                .into_iter()
                .map(|option| {
                    Choice::new(option.id, option.name, preset_option_selector(option.id))
                })
                .collect();
            self.presets
                .get(kind)
                .update(cx, |select, cx| select.set_items(choices, window, cx));
        }
        self.presets.stored = Some(stored);
        self.presets.unread = None;
        self.show_presets_in_use(window, cx);
        cx.notify();
    }

    /// Says why the stored presets cannot be read.
    pub(crate) fn fail_presets(&mut self, message: String, cx: &mut Context<Self>) {
        self.presets.unread = Some(message.into());
        cx.notify();
    }

    fn show_presets_in_use(&self, window: &mut Window, cx: &mut Context<Self>) {
        for kind in PRESET_KINDS {
            if let Some(id) = self.preset_in_use(kind, cx) {
                show_choice(self.presets.get(kind), &id, window, cx);
            }
        }
    }

    /// Offers Default, Light, Dark and the custom themes called `names`, showing the chosen one.
    pub(crate) fn show_themes(
        &mut self,
        names: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choices: Vec<_> = [ThemeChoice::Default, ThemeChoice::Light, ThemeChoice::Dark]
            .into_iter()
            .chain(names.iter().map(|name| custom_choice(name)))
            .map(|choice| {
                let title = theme_choice_title(&choice).to_owned();
                let selector = theme_option_selector(&choice);
                Choice::new(choice, title, selector)
            })
            .collect();
        self.theme.names = names;
        self.theme
            .select
            .update(cx, |select, cx| select.set_items(choices, window, cx));
        self.show_chosen_theme(window, cx);
        cx.notify();
    }

    /// Shows the theme the saved config chooses. A custom theme that the select does not list
    /// leaves no option chosen, and is shown with an error marker instead.
    fn show_chosen_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.saved(cx).appearance.theme.clone();
        let shown = match chosen.custom_name() {
            None => Some(chosen),
            Some(name) => self.listed_theme(name).map(|listed| custom_choice(listed)),
        };
        self.theme.select.update(cx, |select, cx| match &shown {
            Some(shown) => select.set_selected_value(shown, window, cx),
            None => select.set_selected_index(None, window, cx),
        });
    }

    /// Shows what the "Require OS sign-in to unlock" row has to say.
    pub(crate) fn show_os_sign_in(&mut self, os_sign_in: OsSignIn, cx: &mut Context<Self>) {
        self.os_sign_in = os_sign_in;
        cx.notify();
    }

    /// Shows why something other than a change of a text setting did not happen.
    pub(crate) fn fail(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some(message.into().into());
        cx.notify();
    }

    /// Takes up that a write of the settings called `asked` is asked for, `refusals` being what it
    /// will refuse. Their inputs hold committed text from now on.
    pub(crate) fn settings_asked(
        &mut self,
        asked: &[&'static str],
        refusals: &[SettingRefusal],
        cx: &mut Context<Self>,
    ) {
        for entry in &mut self.texts {
            let name = entry.setting.name();
            if asked.contains(&name) {
                let refusal = refusals.iter().find(|refusal| refusal.field() == name);
                entry.typed = false;
                entry.refusal = refusal.map(Refusal::of);
            }
        }
        let tried_again = self
            .not_started
            .as_ref()
            .is_some_and(|(row, _)| asked.iter().any(|name| row.reads(name)));
        if tried_again {
            self.not_started = None;
        }
        cx.notify();
    }

    /// Shows how the write of the settings called `asked` went: a refusal beside the text it is
    /// about, or in the header once that is not on offer or not what the input holds. A write that
    /// failed as a whole is said in the header, and beside each text it was to store. A setting
    /// asked for again since is answered by that later write alone.
    pub(crate) fn settings_written(
        &mut self,
        asked: &[&'static str],
        outcome: &anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        self.notice = None;
        let auth_kind = self.auth_kind(cx);
        let settings = self.settings.read(cx);
        let refusals: &[SettingRefusal] = match outcome {
            Ok(()) => &[],
            Err(error) => match error.downcast_ref() {
                Some(SettingsWriteError::Refused(refusals)) => refusals,
                Some(SettingsWriteError::Config(_)) | None => {
                    self.notice = Some(write_failure_text(error).into());
                    for entry in &mut self.texts {
                        let name = entry.setting.name();
                        if asked.contains(&name) && !settings.is_asked(name) {
                            let is_lost = entry.text(cx) != entry.setting.saved(settings);
                            entry.refusal =
                                is_lost.then(|| Refusal::of_failed_write(entry.setting, error));
                        }
                    }
                    return;
                }
            },
        };
        for name in asked.iter().filter(|name| !settings.is_asked(name)) {
            let refusal = refusals.iter().find(|refusal| refusal.field() == *name);
            let mut entries = self.texts.iter_mut();
            if let Some(entry) = entries.find(|entry| entry.setting.name() == *name) {
                entry.refusal = None;
                let setting = entry.setting;
                if setting.is_offered(auth_kind) && entry.text(cx) != setting.saved(settings) {
                    entry.refusal = refusal.map(Refusal::of);
                    continue;
                }
            }
            if let Some(refusal) = refusal {
                self.notice = Some(format!("Not saved: {}", refusal_text(refusal)).into());
            }
        }
    }

    /// Why the last change of the setting of `row` was not saved, until it is written again.
    pub fn refusal(&self, row: Row) -> Option<&str> {
        Some(&self.row_refusal(row)?.full)
    }

    /// Why the action of `row` was not started, as the row says it, until it is tried again or a
    /// setting it reads is changed.
    pub fn not_started(&self, row: Row) -> Option<&str> {
        let (refused, reason) = self.not_started.as_ref()?;
        (*refused == row).then_some(reason)
    }

    /// Says in `row` why its action was not started, in place of how it ended before.
    pub(crate) fn refuse_action(&mut self, row: Row, reason: String, cx: &mut Context<Self>) {
        self.begin_row(row, cx);
        self.not_started = Some((row, reason.into()));
    }

    /// [`Self::refusal`] as the row itself says it.
    pub fn refusal_in_row(&self, row: Row) -> Option<&str> {
        Some(&self.row_refusal(row)?.in_row)
    }

    fn row_refusal(&self, row: Row) -> Option<&Refusal> {
        let entry = self.texts.iter().find(|entry| entry.setting.row() == row)?;
        entry.refusal.as_ref()
    }

    /// Shows a test of the connection settings in use as running, and returns them.
    pub(crate) fn begin_connection_test(&mut self, cx: &mut Context<Self>) -> Connection {
        self.begin_row(Row::TestConnection, cx);
        self.test = ConnectionTest::Running;
        let tested = self.settings.read(cx).connection().clone();
        self.tested = Some(tested.clone());
        cx.notify();
        tested
    }

    /// Shows the `outcome` of the test of `tested`, unless those settings are no longer in use.
    pub(crate) fn finish_connection_test(
        &mut self,
        tested: &Connection,
        outcome: Result<ConnectionReport, TokioBridgeError>,
        cx: &mut Context<Self>,
    ) {
        if self.tested.as_ref() == Some(tested) {
            self.test = outcome.map_or_else(
                |error| ConnectionTest::Stopped(error_chain(&error)),
                ConnectionTest::Done,
            );
            cx.notify();
        }
    }

    /// The changes that save the inputs that hold text of the user's own.
    pub(crate) fn uncommitted_changes(&self, cx: &App) -> Vec<SettingChange> {
        self.changes_of(TextEntry::is_unsaved, cx)
    }

    /// The changes of [`Self::uncommitted_changes`] that no write under way makes already. The
    /// answer to such a write says what became of its texts, also those it will refuse.
    pub(crate) fn changes_to_ask_for(&self, cx: &App) -> Vec<SettingChange> {
        let settings = self.settings.read(cx);
        let is_left = |entry: &TextEntry| {
            entry.typed || entry.is_unsaved() && !settings.is_asked(entry.setting.name())
        };
        self.changes_of(is_left, cx)
    }

    /// The changes that save the inputs `picked`.
    fn changes_of(&self, picked: impl Fn(&TextEntry) -> bool, cx: &App) -> Vec<SettingChange> {
        let entries = self.texts.iter().filter(|entry| picked(entry));
        entries
            .map(|entry| entry.setting.change(entry.text(cx)))
            .collect()
    }

    /// Whether an input holds text typed since its text was last asked to be saved.
    pub(crate) fn holds_uncommitted_text(&self) -> bool {
        self.texts.iter().any(|entry| entry.typed)
    }

    /// Asks to save what was typed into the input of `setting`, if anything was, or what could not
    /// be written before.
    fn commit(&mut self, setting: TextSetting, cx: &mut Context<Self>) {
        let entry = self.entry(setting);
        let retries = entry.refusal.as_ref().is_some_and(|it| it.worth_retrying);
        if entry.typed || retries {
            cx.emit(SettingsEvent::Change(setting.change(entry.text(cx))));
        }
    }

    /// Asks, then puts the default into the text area of `kind` and saves it, which ends a refusal
    /// of this prompt.
    fn reset_prompt(&mut self, kind: PromptKind, window: &mut Window, cx: &mut Context<Self>) {
        let title = TextSetting::Prompt(kind).row().title().to_lowercase();
        let modal = cx.weak_entity();
        confirm::destructive(
            "Reset to default",
            format!("Replace your {title} with the default?"),
            "Reset",
            window,
            cx,
            move |window, cx| {
                modal
                    .update(cx, |view, cx| {
                        let default = kind.default_text();
                        view.entry(TextSetting::Prompt(kind))
                            .set_text(default.clone(), window, cx);
                        cx.emit(SettingsEvent::Change(SettingChange::Prompt(kind, default)));
                    })
                    // A Settings that is gone has no prompt left to reset.
                    .ok();
            },
        );
    }

    fn toggle_prompt(&mut self, kind: PromptKind, cx: &mut Context<Self>) {
        let entry = self.entry_mut(TextSetting::Prompt(kind));
        entry.expanded = !entry.expanded;
        cx.notify();
    }

    /// Switching the mode deletes the saved credentials of the old one, so when there are any it
    /// first asks. Cancelling leaves the file and the mode untouched.
    fn choose_auth_mode(&mut self, kind: AuthKind, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.auth_kind(cx);
        if kind == current {
            return;
        }
        if !self.saved(cx).auth.holds_secret() {
            cx.emit(SettingsEvent::Change(SettingChange::AuthKind(kind)));
            return;
        }
        let message = format!(
            "The saved {} credentials will be deleted. Switch to {} anyway?",
            auth_label(current),
            auth_label(kind)
        );
        let confirmed = cx.weak_entity();
        let cancelled = confirmed.clone();
        confirm::destructive_or_cancelled(
            "Delete saved credentials",
            message,
            "Switch and delete",
            window,
            cx,
            move |window, cx| {
                confirmed
                    .update(cx, |view, cx| {
                        cx.emit(SettingsEvent::Change(SettingChange::AuthKind(kind)));
                        view.show_saved_auth_kind(window, cx);
                    })
                    .ok();
            },
            move |window, cx| {
                cancelled
                    .update(cx, |view, cx| view.show_saved_auth_kind(window, cx))
                    .ok();
            },
        );
    }

    /// The select goes back to the saved mode; a confirmed switch moves it again once saved.
    fn show_saved_auth_kind(&self, window: &mut Window, cx: &mut Context<Self>) {
        show_choice(&self.auth_select, &self.auth_kind(cx), window, cx);
        cx.notify();
    }

    fn auth_kind(&self, cx: &App) -> AuthKind {
        self.settings.read(cx).connection().auth.kind()
    }

    fn conditions(&self, cx: &App) -> Conditions {
        Conditions {
            auth: self.auth_kind(cx),
            encrypted: self.encrypted,
            device_remembered: self.device_remembered(cx),
        }
    }

    /// The rows on screen: those of the selected section, or with a query every match.
    fn visible_rows(&self, cx: &App) -> Vec<(Section, Vec<Row>)> {
        let query = self.query(cx);
        if query.is_empty() {
            vec![(
                self.section,
                section_rows(self.section, self.conditions(cx)),
            )]
        } else {
            matching_rows(&query, self.conditions(cx))
        }
    }

    fn follow_search(&mut self, cx: &mut Context<Self>) {
        self.section = selection_for(self.section, &self.visible_rows(cx));
        self.scroll.set_offset(gpui::Point::default());
        cx.notify();
    }
}

impl Render for SettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.backups
            .fit(dialog_size(DIALOG_MINIMUM_SIZE, window, cx).width - DIALOG_BORDER * 2.);
        let shown_form = self.passkey_form.as_ref().map(|shown| shown.form.clone());
        let navigation = shown_form.is_none().then(|| self.navigation(cx));
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.header(cx))
            .child(match &shown_form {
                Some(form) => room().child(form.clone()),
                None => self.content(cx),
            });
        let key_context = match &shown_form {
            Some(_) => format!("{SETTINGS_CONTEXT} {SETTINGS_PASSKEY_CONTEXT}"),
            None => SETTINGS_CONTEXT.to_owned(),
        };

        h_flex()
            .id("settings")
            .debug_selector(|| SETTINGS_SELECTOR.to_owned())
            .role(Role::Group)
            .aria_label("Settings")
            .key_context(key_context.as_str())
            .track_focus(&self.focus)
            .on_action(cx.listener(|view, _: &FocusSearch, window, cx| {
                if view.passkey_form.is_none() {
                    window.focus(&view.search_focus(cx), cx);
                }
            }))
            .on_action(cx.listener(|view, _: &LeavePasskeyForm, _, cx| {
                view.leave_passkey_form(cx);
            }))
            .size_full()
            .items_start()
            .children(navigation)
            .child(page)
            .child(self.backups.row_menu().clone())
    }
}
