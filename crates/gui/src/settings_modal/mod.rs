//! Settings: the modal of configuration values, with a search field and a rail of sections beside
//! the rows of the section on screen.
//!
//! Changing the passkey is an editor of its own: its form takes the place of the rail and the
//! rows, with a way back, so that no second modal stacks over Settings.
//!
//! The view owns its controls and what it displays and reports what the user asked for as a
//! [`SettingsEvent`]. [`AppView`](crate::app_view::AppView) opens it in a dialog, writes the
//! change, rebuilds the client from the new effective settings and calls `SettingsModal::show`
//! with the result, so what the controls hold is always what was saved. Values forced by the
//! environment or a flag are locked with their source.

mod backups;
mod catalog;
pub(crate) mod choices;
mod database_export;
mod field;
mod navigation;
mod os_sign_in;
mod page;
mod prompt;
mod rebuild_index;
mod row_operation;
mod rows;
mod verify;

use adamantine_app::backup_points::BackupPoint;
use adamantine_app::backup_verify::VerifyScope;
use adamantine_app::data_operation::DataOperations;
use adamantine_app::presets::PresetLibrary;
use adamantine_app::probes::ConnectionReport;
use adamantine_app::remembered_device::Gate;
use adamantine_app::settings::{
    EffectiveSettings, LimitNumber, PromptKind, RetentionNumber, SettingChange,
};
use adamantine_app::theme_store::same_theme_name;
use adamantine_core::config::{AuthKind, ChatWidth, Config, ServerTemplateMatch, ThemeChoice};
use adamantine_core::persona::PersonaId;
use adamantine_core::preset::PresetKind;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Role, ScrollHandle,
    SharedString, Size, Styled, Subscription, Window, actions, div, prelude::*, px, size,
};
use gpui_component::button::ButtonVariant;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use uuid::Uuid;

use self::backups::Backups;
pub use self::backups::{
    BACK_UP_NOW_SELECTOR, INDEX_UNAVAILABLE_NOTE, REPLACE_DATABASE_SELECTOR, backup_point_selector,
    check_with_passkey_selector, restore_selector,
};
use self::catalog::{Conditions, matching_rows, section_rows, selection_for};
pub use self::catalog::{Row, Section};
pub use self::choices::option_title_selector;
use self::choices::{Choice, ChoiceSelect, choice_select, show_choice};
use self::database_export::DatabaseExportRow;
pub use self::database_export::EXPORT_DATABASE_SELECTOR;
pub(crate) use self::database_export::ExportStopped;
use self::field::Inputs;
pub use self::field::{Field, FieldView};
use self::prompt::PromptField;
pub use self::rebuild_index::REBUILD_INDEX_SELECTOR;
use self::rebuild_index::RebuildRow;
pub use self::row_operation::CANCEL_OPERATION_SELECTOR;
pub(crate) use self::row_operation::RowOperation;
use self::verify::VerifyRow;
pub use self::verify::{FULL_CHECK_SELECTOR, VERIFY_SELECTOR};
use crate::dialog_controls::{DIALOG_BORDER, dialog_size, tab_stop_focus};
use crate::form::CommitInput;
use crate::keyboard::{SETTINGS_CONTEXT, SETTINGS_PASSKEY_CONTEXT};
use crate::passkey_dialog::{PasskeyDialog, PasskeyDialogEvent};

pub const SETTINGS_SELECTOR: &str = "settings";
pub const CLOSE_SELECTOR: &str = "settings-close";
pub const SETTINGS_BACK_SELECTOR: &str = "settings-back";
pub const SEARCH_SELECTOR: &str = "settings-search";
pub const NAV_SELECTOR: &str = "settings-nav";
pub const BREADCRUMB_SELECTOR: &str = "settings-breadcrumb";
pub const EMPTY_SEARCH_SELECTOR: &str = "settings-no-match";
pub const SEND_WITH_ENTER_SELECTOR: &str = "settings-send-with-enter";
pub const SHOW_THINKING_SELECTOR: &str = "settings-show-thinking";
pub const THEME_SELECTOR: &str = "settings-theme";
pub const AUTH_SELECTOR: &str = "settings-auth";
pub const TLS_SELECTOR: &str = "settings-tls-skip-verify";
pub const TEST_CONNECTION_SELECTOR: &str = "settings-test-connection";
pub const CONNECTION_RESULT_SELECTOR: &str = "settings-connection-result";
pub const SWITCH_AUTH_DIALOG_SELECTOR: &str = "settings-switch-auth-dialog";
pub const OPEN_PASSKEY_DIALOG_SELECTOR: &str = "settings-change-passkey";
pub const FORGET_DEVICE_SELECTOR: &str = "settings-forget-device";
pub const OS_SIGN_IN_SELECTOR: &str = "settings-os-sign-in";
pub const OS_SIGN_IN_PROBLEM_SELECTOR: &str = "settings-os-sign-in-problem";
pub const OS_SIGN_IN_INSTALL_SELECTOR: &str = "settings-os-sign-in-install";
pub const OS_SIGN_IN_PROGRESS_SELECTOR: &str = "settings-os-sign-in-progress";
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

/// Names the error marker of the theme select, drawn while the custom theme the config chooses
/// is missing or invalid.
pub const THEME_MARKER_SELECTOR: &str = "settings-theme-marker";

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
pub fn preset_edit_selector(kind: PresetKind) -> &'static str {
    match kind {
        PresetKind::Instruct => "settings-instruct-preset-edit",
        PresetKind::Context => "settings-context-preset-edit",
        PresetKind::Reasoning => "settings-reasoning-preset-edit",
    }
}

/// Names the warning under a default preset whose configured preset is not stored.
pub fn preset_unresolved_selector(kind: PresetKind) -> &'static str {
    match kind {
        PresetKind::Instruct => "settings-instruct-preset-unresolved",
        PresetKind::Context => "settings-context-preset-unresolved",
        PresetKind::Reasoning => "settings-reasoning-preset-unresolved",
    }
}

/// The warning under a default preset whose configured preset is not stored, naming `used`, the
/// kind's default in use in its place.
fn unresolved_warning(used: &str) -> String {
    format!("The chosen preset no longer exists; using \u{201c}{used}\u{201d}")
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

/// Names the input of a retention number.
pub fn retention_selector(number: RetentionNumber) -> &'static str {
    match number {
        RetentionNumber::KeepAllDays => "settings-keep-all-days",
        RetentionNumber::KeepDailyDays => "settings-keep-daily-days",
        RetentionNumber::KeepWeeklyDays => "settings-keep-weekly-days",
        RetentionNumber::RebaseThresholdPercent => "settings-rebase-threshold-percent",
        RetentionNumber::RebaseHardCeiling => "settings-rebase-hard-ceiling",
    }
}

/// Names the input of a limit.
pub fn limit_selector(number: LimitNumber) -> &'static str {
    match number {
        LimitNumber::PerFileBytes => "settings-per-file-limit",
        LimitNumber::PerMessageBytes => "settings-per-message-limit",
        LimitNumber::ContextSize => "settings-context-size",
        LimitNumber::TriggerPercent => "settings-trigger-percent",
        LimitNumber::KeptMessages => "settings-kept-messages",
        LimitNumber::MaxConsecutiveReplies => "settings-max-consecutive-replies",
    }
}

/// Names the text area of a prompt.
pub fn prompt_selector(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::File => "settings-file-summary-prompt",
        PromptKind::Conversation => "settings-conversation-summary-prompt",
        PromptKind::SpeakerNudge => "settings-speaker-nudge",
    }
}

/// Names the button that expands or collapses a prompt.
pub fn prompt_expand_selector(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::File => "settings-file-summary-prompt-expand",
        PromptKind::Conversation => "settings-conversation-summary-prompt-expand",
        PromptKind::SpeakerNudge => "settings-speaker-nudge-expand",
    }
}

/// Names the button that restores the default of a prompt.
pub fn prompt_reset_selector(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::File => "settings-file-summary-prompt-reset",
        PromptKind::Conversation => "settings-conversation-summary-prompt-reset",
        PromptKind::SpeakerNudge => "settings-speaker-nudge-reset",
    }
}

/// Names a match behaviour's option in the open "Server template match" select.
pub fn server_template_match_option_selector(mode: ServerTemplateMatch) -> &'static str {
    match mode {
        ServerTemplateMatch::Ask => "settings-server-template-match-ask",
        ServerTemplateMatch::Always => "settings-server-template-match-always",
        ServerTemplateMatch::Never => "settings-server-template-match-never",
    }
}

fn server_template_match_label(mode: ServerTemplateMatch) -> &'static str {
    match mode {
        ServerTemplateMatch::Ask => "Ask",
        ServerTemplateMatch::Always => "Always",
        ServerTemplateMatch::Never => "Never",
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

/// Names what `row` says of its data operation, shown in place of its description.
pub fn settings_status_selector(row: Row) -> String {
    format!("settings-status-{}", row.key())
}

/// Names the Details button of [`settings_status_selector`]'s line.
pub fn settings_status_details_selector(row: Row) -> String {
    format!("settings-status-details-{}", row.key())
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
}

impl ConnectionTest {
    /// The line shown beside the button, or `None` before a test has run.
    pub fn message(&self) -> Option<String> {
        match self {
            ConnectionTest::Idle => None,
            ConnectionTest::Running => Some("Testing the connection...".to_owned()),
            ConnectionTest::Done(ConnectionReport::Reachable { model }) => {
                Some(format!("Connected. Model: {model}"))
            }
            ConnectionTest::Done(ConnectionReport::Failed { url, reason }) => {
                Some(format!("Could not use {url}: {reason}"))
            }
        }
    }
}

/// What the About section shows of the running build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct About {
    pub version: String,
    /// The channel update checks compare this build against.
    pub channel: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsEvent {
    Change(SettingChange),
    /// A theme picked in the theme select.
    Theme(ThemeChoice),
    /// A width picked in the chat width select.
    ChatWidth(ChatWidth),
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
    /// Install polkit action… on the locked OS sign-in row.
    InstallPolkitAction,
    BackUpNow,
    Verify(VerifyScope),
    RebuildIndex,
    /// Replace database from file…, before its file is chosen.
    ReplaceDatabase,
    /// Export database…, before its destination is chosen.
    ExportDatabase,
    /// Restore… on this backup point.
    Restore(BackupPoint),
    /// "Check with its passkey…" on the backup point with this id.
    CheckWithPasskey(String),
}

/// What the theme select offers.
pub(crate) struct ThemeOptions {
    /// The names of the custom themes, in the select's order after Default, Light and Dark.
    pub(crate) names: Vec<String>,
    /// The choice the config holds.
    pub(crate) chosen: ThemeChoice,
}

/// The theme select, with the choice it shows.
struct ThemeSelect {
    select: ChoiceSelect<ThemeChoice>,
    /// The custom theme names the select lists, in order.
    names: Vec<String>,
    /// The chosen custom theme's name while it is no theme the select lists: shown in the select
    /// with an error marker, never replaced by the built-in the window shows instead.
    unavailable: Option<String>,
}

/// The select of the default persona.
struct PersonaSelect {
    select: ChoiceSelect<Option<PersonaId>>,
    /// The stored personas as last read, in the select's order, or `None` until they are.
    stored: Option<Vec<(PersonaId, String)>>,
}

/// The select of one kind of default preset, with the names it lists.
struct PresetSelect {
    select: ChoiceSelect<Uuid>,
    /// The preset the saved config uses, or `None` until the presets are read.
    saved: Option<Uuid>,
    names: Vec<String>,
    /// The name of the kind's default in use because the config names no stored preset.
    unresolved: Option<String>,
    /// Whether the preset in use is the kind's locked one, which has no editor.
    locked: bool,
}

const PRESET_KINDS: [PresetKind; 3] = [
    PresetKind::Instruct,
    PresetKind::Context,
    PresetKind::Reasoning,
];

struct PresetSelects {
    instruct: PresetSelect,
    context: PresetSelect,
    reasoning: PresetSelect,
}

impl PresetSelects {
    fn get(&self, kind: PresetKind) -> &PresetSelect {
        match kind {
            PresetKind::Instruct => &self.instruct,
            PresetKind::Context => &self.context,
            PresetKind::Reasoning => &self.reasoning,
        }
    }

    fn get_mut(&mut self, kind: PresetKind) -> &mut PresetSelect {
        match kind {
            PresetKind::Instruct => &mut self.instruct,
            PresetKind::Context => &mut self.context,
            PresetKind::Reasoning => &mut self.reasoning,
        }
    }
}

/// The change-passkey form while it is shown in place, redrawn as its state changes.
struct ShownPasskeyForm {
    form: Entity<PasskeyDialog>,
    _redraw: Subscription,
}

/// The input of each retention number.
struct RetentionInputs {
    keep_all_days: CommitInput,
    keep_daily_days: CommitInput,
    keep_weekly_days: CommitInput,
    rebase_threshold_percent: CommitInput,
    rebase_hard_ceiling: CommitInput,
}

impl RetentionInputs {
    /// The input `input` makes for each number.
    fn new(mut input: impl FnMut(RetentionNumber) -> CommitInput) -> Self {
        Self {
            keep_all_days: input(RetentionNumber::KeepAllDays),
            keep_daily_days: input(RetentionNumber::KeepDailyDays),
            keep_weekly_days: input(RetentionNumber::KeepWeeklyDays),
            rebase_threshold_percent: input(RetentionNumber::RebaseThresholdPercent),
            rebase_hard_ceiling: input(RetentionNumber::RebaseHardCeiling),
        }
    }

    fn get(&self, number: RetentionNumber) -> &CommitInput {
        match number {
            RetentionNumber::KeepAllDays => &self.keep_all_days,
            RetentionNumber::KeepDailyDays => &self.keep_daily_days,
            RetentionNumber::KeepWeeklyDays => &self.keep_weekly_days,
            RetentionNumber::RebaseThresholdPercent => &self.rebase_threshold_percent,
            RetentionNumber::RebaseHardCeiling => &self.rebase_hard_ceiling,
        }
    }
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

    /// Whether Install polkit action… can start: it is offered and nothing else runs, so two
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
    /// The action is missing: the row offers Install polkit action….
    Offered,
    /// There is no `pkexec` to install it, so the row links to the manual steps.
    ManualSteps,
}

/// The input of each limit.
struct LimitInputs {
    per_file_bytes: CommitInput,
    per_message_bytes: CommitInput,
    context_size: CommitInput,
    trigger_percent: CommitInput,
    kept_messages: CommitInput,
    max_consecutive_replies: CommitInput,
}

impl LimitInputs {
    /// The input `input` makes for each limit.
    fn new(mut input: impl FnMut(LimitNumber) -> CommitInput) -> Self {
        Self {
            per_file_bytes: input(LimitNumber::PerFileBytes),
            per_message_bytes: input(LimitNumber::PerMessageBytes),
            context_size: input(LimitNumber::ContextSize),
            trigger_percent: input(LimitNumber::TriggerPercent),
            kept_messages: input(LimitNumber::KeptMessages),
            max_consecutive_replies: input(LimitNumber::MaxConsecutiveReplies),
        }
    }

    fn get(&self, number: LimitNumber) -> &CommitInput {
        match number {
            LimitNumber::PerFileBytes => &self.per_file_bytes,
            LimitNumber::PerMessageBytes => &self.per_message_bytes,
            LimitNumber::ContextSize => &self.context_size,
            LimitNumber::TriggerPercent => &self.trigger_percent,
            LimitNumber::KeptMessages => &self.kept_messages,
            LimitNumber::MaxConsecutiveReplies => &self.max_consecutive_replies,
        }
    }
}

/// The text area of each prompt.
struct PromptFields {
    file: PromptField,
    conversation: PromptField,
    speaker_nudge: PromptField,
}

impl PromptFields {
    /// The field `field` makes for each prompt.
    fn new(mut field: impl FnMut(PromptKind) -> PromptField) -> Self {
        Self {
            file: field(PromptKind::File),
            conversation: field(PromptKind::Conversation),
            speaker_nudge: field(PromptKind::SpeakerNudge),
        }
    }

    fn get(&self, kind: PromptKind) -> &PromptField {
        match kind {
            PromptKind::File => &self.file,
            PromptKind::Conversation => &self.conversation,
            PromptKind::SpeakerNudge => &self.speaker_nudge,
        }
    }

    fn get_mut(&mut self, kind: PromptKind) -> &mut PromptField {
        match kind {
            PromptKind::File => &mut self.file,
            PromptKind::Conversation => &mut self.conversation,
            PromptKind::SpeakerNudge => &mut self.speaker_nudge,
        }
    }
}

pub struct SettingsModal {
    section: Section,
    search: Entity<InputState>,
    inputs: Inputs,
    theme: ThemeSelect,
    chat_width_select: ChoiceSelect<ChatWidth>,
    auth_select: ChoiceSelect<AuthKind>,
    presets: PresetSelects,
    default_persona: PersonaSelect,
    template_match_select: ChoiceSelect<ServerTemplateMatch>,
    /// How many templates are dismissed, once read.
    dismissed_templates: Option<u64>,
    effective: Option<EffectiveSettings>,
    about: About,
    error: Option<SharedString>,
    test: ConnectionTest,
    pending_auth_switch: Option<String>,
    device_remembered: bool,
    os_sign_in: OsSignIn,
    /// Why there is no passkey to change, if there is none.
    passkey_locked: Option<&'static str>,
    passkey_form: Option<ShownPasskeyForm>,
    /// Where the focus returns when the passkey form is left.
    passkey_button_focus: FocusHandle,
    backups: Backups,
    verify: VerifyRow,
    rebuild: RebuildRow,
    database_export: DatabaseExportRow,
    /// The long data operation that runs, shown in the row that started it.
    operation: Option<RowOperation>,
    retention: RetentionInputs,
    /// The settings as saved: the switches show them, and the retention, limit, summary URL and
    /// prompt text is compared with them.
    saved: Config,
    limits: LimitInputs,
    summary_url: CommitInput,
    prompts: PromptFields,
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
    /// `operations` is the app's data operation state, which decides whether Back up now can
    /// run and what it shows meanwhile.
    pub(crate) fn new(
        about: About,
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
        let inputs = Inputs::new(window, cx, Self::commit);
        let retention = RetentionInputs::new(|number| {
            CommitInput::new(false, window, cx, move |view: &mut Self, text, _, cx| {
                view.commit_retention(number, text, cx);
            })
        });
        let limits = LimitInputs::new(|number| {
            CommitInput::new(false, window, cx, move |view: &mut Self, text, _, cx| {
                view.commit_limit(number, text, cx);
            })
        });
        let summary_url = CommitInput::new(false, window, cx, |view: &mut Self, text, _, cx| {
            view.commit_summary_url(text, cx);
        });
        let prompts = PromptFields::new(|kind| {
            PromptField::new(window, cx, move |view: &mut Self, text, _, cx| {
                view.commit_prompt(kind, text, cx);
            })
        });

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
            PresetSelect {
                select,
                saved: None,
                names: Vec::new(),
                unresolved: None,
                locked: false,
            }
        };
        let presets = PresetSelects {
            instruct: preset_select(PresetKind::Instruct),
            context: preset_select(PresetKind::Context),
            reasoning: preset_select(PresetKind::Reasoning),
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
                cx.emit(SettingsEvent::Theme(choice));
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
                cx.emit(SettingsEvent::ChatWidth(width));
            });
        subscriptions.push(chat_width_subscription);

        Self {
            section: Section::General,
            search,
            inputs,
            chat_width_select,
            theme: ThemeSelect {
                select: theme_select,
                names: Vec::new(),
                unavailable: None,
            },
            auth_select,
            presets,
            default_persona: PersonaSelect {
                select: persona_select,
                stored: None,
            },
            template_match_select,
            dismissed_templates: None,
            effective: None,
            about,
            error: None,
            test: ConnectionTest::Idle,
            pending_auth_switch: None,
            device_remembered: false,
            os_sign_in: OsSignIn::default(),
            passkey_locked: None,
            passkey_form: None,
            passkey_button_focus: cx.focus_handle().tab_stop(true),
            backups: Backups::new(operations, cx),
            verify: VerifyRow::default(),
            rebuild: RebuildRow::default(),
            database_export: DatabaseExportRow::default(),
            operation: None,
            retention,
            saved: Config::default(),
            limits,
            summary_url,
            prompts,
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
        self.scroll.set_offset(gpui::Point::default());
        cx.notify();
    }

    /// The trail naming what is on screen: the selected section, or the passkey form.
    pub fn breadcrumb(&self) -> String {
        match self.passkey_form {
            Some(_) => format!(
                "Settings / {} / Change passkey",
                Section::DataSecurity.label()
            ),
            None => format!("Settings / {}", self.section.label()),
        }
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
        self.error = None;
        cx.notify();
    }

    pub(crate) fn close_passkey_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Whether the "Send with Enter" switch is on.
    pub fn sends_with_enter(&self) -> bool {
        self.saved.composer.send_with_enter
    }

    /// Whether the "Show thinking by default" switch is on.
    pub fn shows_thinking(&self) -> bool {
        self.saved.messages.show_thinking
    }

    pub fn about(&self) -> &About {
        &self.about
    }

    /// Whether the open directory has a remembered device, which is when "Forget this device" is
    /// offered.
    pub fn device_remembered(&self) -> bool {
        self.device_remembered
    }

    /// What the "Require OS sign-in to unlock" row shows.
    pub fn os_sign_in(&self) -> &OsSignIn {
        &self.os_sign_in
    }

    pub fn connection_test(&self) -> &ConnectionTest {
        &self.test
    }

    /// The warning the mode-switch confirmation currently shows.
    pub fn pending_auth_switch(&self) -> Option<&str> {
        self.pending_auth_switch.as_deref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_masked(&self, field: Field, cx: &App) -> bool {
        self.inputs.get(field).is_masked(cx)
    }

    /// What `field` shows now and whether it can be edited.
    pub fn field(&self, field: Field, cx: &App) -> FieldView {
        FieldView {
            value: self.inputs.get(field).text(cx),
            locked_by: self.locked_reason(Row::AuthField(field)),
        }
    }

    /// The names the default-preset select of `kind` lists, in order.
    pub fn preset_names(&self, kind: PresetKind) -> &[String] {
        &self.presets.get(kind).names
    }

    /// What the warning under the default-preset select of `kind` says, while it shows one.
    pub fn preset_warning(&self, kind: PresetKind) -> Option<String> {
        self.presets
            .get(kind)
            .unresolved
            .as_deref()
            .map(unresolved_warning)
    }

    /// The preset the default-preset select of `kind` shows as chosen.
    pub fn chosen_preset(&self, kind: PresetKind, cx: &App) -> Option<Uuid> {
        self.presets
            .get(kind)
            .select
            .read(cx)
            .selected_value()
            .copied()
    }

    /// The custom theme names the theme select lists after Default, Light and Dark, in order.
    pub fn theme_names(&self) -> &[String] {
        &self.theme.names
    }

    /// The configured custom theme name the theme select shows with its error marker, because it
    /// is no theme the select lists.
    pub fn unavailable_theme(&self) -> Option<&str> {
        self.theme.unavailable.as_deref()
    }

    /// The theme the select shows as chosen.
    pub fn chosen_theme(&self, cx: &App) -> Option<ThemeChoice> {
        self.theme.select.read(cx).selected_value().cloned()
    }

    /// The authentication mode the select shows as chosen.
    pub fn selected_auth(&self, cx: &App) -> Option<AuthKind> {
        self.auth_select.read(cx).selected_value().copied()
    }

    fn retention_input(&self, number: RetentionNumber) -> &CommitInput {
        self.retention.get(number)
    }

    fn limit_input(&self, number: LimitNumber) -> &CommitInput {
        self.limits.get(number)
    }

    fn prompt_field(&self, kind: PromptKind) -> &PromptField {
        self.prompts.get(kind)
    }

    /// What the text area of the `kind` prompt holds now, saved or not.
    pub fn prompt_text(&self, kind: PromptKind, cx: &App) -> String {
        self.prompt_field(kind).text(cx)
    }

    /// Whether the text area of the `kind` prompt is expanded.
    pub fn prompt_expanded(&self, kind: PromptKind) -> bool {
        self.prompt_field(kind).is_expanded()
    }

    /// Why the control of `row` cannot be used, such as "Set by ADAMANTINE_API_URL".
    pub fn locked_reason(&self, row: Row) -> Option<String> {
        match row {
            Row::Passkey => {
                return self
                    .passkey_locked
                    .map(str::to_owned)
                    .or_else(|| self.backups.index_unavailable_note());
            }
            Row::BackUpNow | Row::Verify | Row::RebuildIndex | Row::ReplaceDatabase => {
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
        let settings = self.effective.as_ref()?;
        let source = match row {
            Row::ApiUrl => &settings.api_url.source,
            Row::Authentication => &settings.auth.kind.source,
            Row::AuthField(field) => &field.setting(settings).source,
            Row::TlsSkipVerify => &settings.tls_skip_verify.source,
            _ => return None,
        };
        source.describe()
    }

    /// Replaces what every control but the preset selects displays with the saved settings,
    /// discarding unsaved text. `config` supplies the composer, message and `[backup]` settings.
    pub(crate) fn show(
        &mut self,
        settings: EffectiveSettings,
        config: &Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for field in Field::ALL {
            let value = &field.setting(&settings).value;
            self.inputs.get(field).set_text(value, window, cx);
        }
        for number in RetentionNumber::ALL {
            let value = number.value(&config.backup).to_string();
            self.retention_input(number).set_text(&value, window, cx);
        }
        for number in LimitNumber::ALL {
            let value = number.value(config).to_string();
            self.limit_input(number).set_text(&value, window, cx);
        }
        let summary_url = config.summarization.api_url.as_deref().unwrap_or_default();
        self.summary_url.set_text(summary_url, window, cx);
        for kind in PromptKind::ALL {
            self.prompt_field(kind)
                .set_text(kind.value(config), window, cx);
        }
        self.saved = config.clone();
        self.effective = Some(settings);
        self.show_saved_choices(window, cx);
        cx.notify();
    }

    /// Shows the saved default persona, presets, authentication and server template match in
    /// their selects again, for a choice whose write was refused.
    pub(crate) fn show_saved_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_chosen_persona(window, cx);
        for kind in PRESET_KINDS {
            let preset = self.presets.get(kind);
            if let Some(saved) = preset.saved {
                show_choice(&preset.select, &saved, window, cx);
            }
        }
        if let Some(settings) = &self.effective {
            show_choice(&self.auth_select, &settings.auth.kind.value, window, cx);
        }
        show_choice(
            &self.template_match_select,
            &self.saved.server_template_match,
            window,
            cx,
        );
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
        let configured = self.saved.default_persona.clone();
        let stored = self.default_persona.stored.is_some();
        let listed = self.stored_default_persona().is_some();
        self.default_persona.select.update(cx, |select, cx| {
            if listed || configured.is_none() {
                select.set_selected_value(&configured, window, cx);
            } else if stored {
                select.set_selected_index(None, window, cx);
            }
        });
    }

    /// The configured default persona, when it is one of the stored personas.
    fn stored_default_persona(&self) -> Option<&PersonaId> {
        let configured = self.saved.default_persona.as_ref()?;
        self.default_persona
            .stored
            .as_ref()?
            .iter()
            .map(|(id, _)| id)
            .find(|id| *id == configured)
    }

    /// Whether the config names a default persona that is not stored.
    fn default_persona_missing(&self) -> bool {
        self.saved.default_persona.is_some()
            && self.default_persona.stored.is_some()
            && self.stored_default_persona().is_none()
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

    /// Offers the presets of `library` as defaults, showing the ones `config` uses.
    pub(crate) fn show_presets(
        &mut self,
        library: &PresetLibrary,
        config: &Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for kind in PRESET_KINDS {
            let options = library.options(kind);
            let chosen = library.chosen_id(kind, config);
            let unresolved = library
                .unresolved_choices(config)
                .into_iter()
                .find(|choice| choice.setting == kind.setting())
                .map(|choice| choice.used);
            let preset = self.presets.get_mut(kind);
            preset.saved = Some(chosen);
            preset.unresolved = unresolved;
            preset.locked = kind.locked_id() == Some(chosen);
            preset.names = options.iter().map(|option| option.name.clone()).collect();
            let choices: Vec<_> = options
                .into_iter()
                .map(|option| {
                    Choice::new(option.id, option.name, preset_option_selector(option.id))
                })
                .collect();
            preset
                .select
                .update(cx, |select, cx| select.set_items(choices, window, cx));
            show_choice(&preset.select, &chosen, window, cx);
        }
        cx.notify();
    }

    /// Shows `width` as chosen in the chat width select.
    pub(crate) fn show_chat_width(
        &mut self,
        width: ChatWidth,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        show_choice(&self.chat_width_select, &width, window, cx);
    }

    /// The width the chat width select shows as chosen.
    pub fn chosen_chat_width(&self, cx: &App) -> Option<ChatWidth> {
        self.chat_width_select.read(cx).selected_value().copied()
    }

    /// Offers Default, Light, Dark and the custom themes of `options`, showing the chosen one.
    /// Names match case-insensitively, so the option shown carries the theme's own spelling. A
    /// chosen custom theme that is none of them is shown with an error marker and no option
    /// chosen.
    pub(crate) fn show_themes(
        &mut self,
        options: ThemeOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ThemeOptions { names, chosen } = options;
        let (shown, unavailable) = match chosen.custom_name() {
            None => (Some(chosen), None),
            Some(configured) => match names.iter().find(|name| same_theme_name(name, configured)) {
                Some(name) => (Some(custom_choice(name)), None),
                None => (None, Some(configured.to_owned())),
            },
        };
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
        self.theme.unavailable = unavailable;
        self.theme.select.update(cx, |select, cx| {
            select.set_items(choices, window, cx);
            match &shown {
                Some(shown) => select.set_selected_value(shown, window, cx),
                None => select.set_selected_index(None, window, cx),
            }
        });
        cx.notify();
    }

    /// Shows what "Data & security" has to offer for the open directory.
    pub(crate) fn show_security(
        &mut self,
        device_remembered: bool,
        passkey_locked: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.device_remembered = device_remembered;
        self.passkey_locked = passkey_locked;
        cx.notify();
    }

    /// Shows what the "Require OS sign-in to unlock" row has to say.
    pub(crate) fn show_os_sign_in(&mut self, os_sign_in: OsSignIn, cx: &mut Context<Self>) {
        self.os_sign_in = os_sign_in;
        cx.notify();
    }

    /// Shows why the last change was refused.
    pub(crate) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    pub(crate) fn clear_error(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    pub(crate) fn begin_connection_test(&mut self, cx: &mut Context<Self>) {
        self.test = ConnectionTest::Running;
        cx.notify();
    }

    pub(crate) fn finish_connection_test(
        &mut self,
        report: ConnectionReport,
        cx: &mut Context<Self>,
    ) {
        self.test = ConnectionTest::Done(report);
        cx.notify();
    }

    /// The changes typed into the inputs on offer but not yet committed.
    pub(crate) fn uncommitted_changes(&self, cx: &App) -> Vec<SettingChange> {
        let Some(settings) = &self.effective else {
            return Vec::new();
        };
        let kind = settings.auth.kind.value;
        let retention = RetentionNumber::ALL.into_iter().filter_map(|number| {
            self.retention_edit(number, self.retention_input(number).text(cx))
        });
        Field::ALL
            .into_iter()
            .filter(|field| *field == Field::ApiUrl || field.belongs_to(kind))
            .filter_map(|field| field.edit(self.inputs.get(field).text(cx), settings))
            .chain(retention)
            .chain(self.generation_edits(cx))
            .collect()
    }

    /// The changes typed into the limits, the summary URL and the prompts but not yet committed.
    fn generation_edits(&self, cx: &App) -> Vec<SettingChange> {
        let limits = LimitNumber::ALL
            .into_iter()
            .filter_map(|number| self.limit_edit(number, self.limit_input(number).text(cx)));
        let url = self.summary_url_edit(self.summary_url.text(cx));
        let prompts = PromptKind::ALL
            .into_iter()
            .filter_map(|kind| self.prompt_edit(kind, self.prompt_field(kind).text(cx)));
        limits.chain(url).chain(prompts).collect()
    }

    /// The change that saves `text` as `number`, or `None` if it reads as the saved value.
    fn limit_edit(&self, number: LimitNumber, text: String) -> Option<SettingChange> {
        let saved = number.value(&self.saved).to_string();
        (text.trim() != saved).then_some(SettingChange::Limit(number, text))
    }

    fn summary_url_edit(&self, text: String) -> Option<SettingChange> {
        let saved = self
            .saved
            .summarization
            .api_url
            .as_deref()
            .unwrap_or_default();
        (text.trim() != saved).then_some(SettingChange::SummaryApiUrl(text))
    }

    fn prompt_edit(&self, kind: PromptKind, text: String) -> Option<SettingChange> {
        (text != kind.value(&self.saved)).then_some(SettingChange::Prompt(kind, text))
    }

    fn commit_limit(&mut self, number: LimitNumber, text: String, cx: &mut Context<Self>) {
        if let Some(change) = self.limit_edit(number, text) {
            cx.emit(SettingsEvent::Change(change));
        }
    }

    fn commit_summary_url(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(change) = self.summary_url_edit(text) {
            cx.emit(SettingsEvent::Change(change));
        }
    }

    fn commit_prompt(&mut self, kind: PromptKind, text: String, cx: &mut Context<Self>) {
        if let Some(change) = self.prompt_edit(kind, text) {
            cx.emit(SettingsEvent::Change(change));
        }
    }

    /// Puts the default into the text area of `kind`, saves it and drops any error shown.
    fn reset_prompt(&mut self, kind: PromptKind, window: &mut Window, cx: &mut Context<Self>) {
        let default = kind.default_text();
        // A refusal of this prompt is over now, whether or not the default differs from the saved text.
        self.clear_error(cx);
        self.prompt_field(kind).set_text(&default, window, cx);
        self.commit_prompt(kind, default, cx);
    }

    fn toggle_prompt(&mut self, kind: PromptKind, cx: &mut Context<Self>) {
        self.prompts.get_mut(kind).toggle_expanded();
        cx.notify();
    }

    /// The change that saves `text` as `number`, or `None` if it reads as the saved value.
    fn retention_edit(&self, number: RetentionNumber, text: String) -> Option<SettingChange> {
        let saved = number.value(&self.saved.backup).to_string();
        (text.trim() != saved).then_some(SettingChange::Retention(number, text))
    }

    fn commit_retention(&mut self, number: RetentionNumber, text: String, cx: &mut Context<Self>) {
        if let Some(change) = self.retention_edit(number, text) {
            cx.emit(SettingsEvent::Change(change));
        }
    }

    fn commit(&mut self, field: Field, text: String, cx: &mut Context<Self>) {
        let change = self
            .effective
            .as_ref()
            .and_then(|settings| field.edit(text, settings));
        if let Some(change) = change {
            cx.emit(SettingsEvent::Change(change));
        }
    }

    /// Switching the mode deletes the saved credentials of the old one, so when there are any it
    /// first asks. Cancelling leaves the file and the mode untouched.
    fn choose_auth_mode(&mut self, kind: AuthKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = &self.effective else {
            return;
        };
        let current = settings.auth.kind.value;
        if kind == current {
            return;
        }
        if !settings.holds_saved_secret() {
            cx.emit(SettingsEvent::Change(SettingChange::AuthKind(kind)));
            return;
        }
        let message = format!(
            "The saved {} credentials will be deleted. Switch to {} anyway?",
            auth_label(current),
            auth_label(kind)
        );
        let this = cx.entity().downgrade();
        let confirmed = this.clone();
        self.pending_auth_switch = Some(message.clone());
        window.open_alert_dialog(cx, move |alert, _, _| {
            let confirmed = confirmed.clone();
            let closed = this.clone();
            alert
                .title("Delete saved credentials")
                .description(
                    div()
                        .debug_selector(|| SWITCH_AUTH_DIALOG_SELECTOR.to_owned())
                        .child(message.clone()),
                )
                .confirm()
                .ok_text("Switch and delete")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    confirmed
                        .update(cx, |_, cx| {
                            cx.emit(SettingsEvent::Change(SettingChange::AuthKind(kind)));
                        })
                        .ok();
                    true
                })
                .on_close(move |_, window, cx| {
                    closed
                        .update(cx, |view, cx| view.end_auth_switch(window, cx))
                        .ok();
                })
        });
        cx.notify();
    }

    /// The select goes back to the saved mode; a confirmed switch moves it again once saved.
    fn end_auth_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_auth_switch = None;
        if let Some(settings) = &self.effective {
            show_choice(&self.auth_select, &settings.auth.kind.value, window, cx);
        }
        cx.notify();
    }

    fn conditions(&self) -> Conditions {
        Conditions {
            auth: self
                .effective
                .as_ref()
                .map_or(AuthKind::None, |settings| settings.auth.kind.value),
            device_remembered: self.device_remembered,
        }
    }

    /// The rows on screen: those of the selected section, or with a query every match.
    fn visible_rows(&self, cx: &App) -> Vec<(Section, Vec<Row>)> {
        let query = self.query(cx);
        if query.is_empty() {
            vec![(self.section, section_rows(self.section, self.conditions()))]
        } else {
            matching_rows(&query, self.conditions())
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
        let height = dialog_size(DIALOG_MINIMUM_SIZE, window, cx).height;

        let shown_form = self.passkey_form.as_ref().map(|shown| shown.form.clone());
        let navigation = shown_form.is_none().then(|| self.navigation(window, cx));
        let error = self.error.clone().map(|message| {
            div()
                .px(PAGE_PADDING_X)
                .text_color(cx.theme().danger)
                .child(message)
        });
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.header(cx))
            .children(error)
            .child(
                div().flex_1().min_h_0().child(match &shown_form {
                    Some(form) => div()
                        .size_full()
                        .px(PAGE_PADDING_X)
                        .py(BODY_PADDING_Y)
                        .child(form.clone())
                        .into_any_element(),
                    None => self.content(cx).into_any_element(),
                }),
            );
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
            .w_full()
            .h(height - DIALOG_BORDER * 2.)
            .items_start()
            .children(navigation)
            .child(page)
            .child(self.backups.row_menu().clone())
    }
}
