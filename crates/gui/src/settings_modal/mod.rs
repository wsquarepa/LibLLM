//! Settings: the modal of configuration values, with a search field and a rail of sections beside
//! the rows of the section on screen.
//!
//! Changing the passkey is an editor of its own: its form takes the place of the rail and the
//! rows, with a way back, so that no second modal stacks over Settings.
//!
//! The view owns its controls and what it displays and reports what the user asked for as a
//! [`SettingsEvent`]. The saved settings are read from the [`SettingsStore`] wherever they are
//! shown. [`AppView`](crate::app_view::AppView) opens it in a dialog, writes the change, has the
//! store take up the file that results and calls `SettingsModal::show`, so what the controls hold
//! is always what was saved. Values forced by the environment are locked with their source.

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

use std::sync::Arc;

use adamantine_app::backup_points::BackupPoint;
use adamantine_app::backup_verify::VerifyScope;
use adamantine_app::data_operation::DataOperations;
use adamantine_app::presets::PresetLibrary;
use adamantine_app::probes::ConnectionReport;
use adamantine_app::remembered_device::Gate;
use adamantine_app::settings::{
    NumberSetting, PromptKind, SettingChange, SettingRefusal, SettingsWriteError,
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
use gpui_component::{WindowExt as _, h_flex, v_flex};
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
use crate::feedback_line;
use crate::form::CommitInput;
use crate::keyboard::{SETTINGS_CONTEXT, SETTINGS_PASSKEY_CONTEXT};
use crate::passkey_dialog::{PasskeyDialog, PasskeyDialogEvent};
use crate::settings::SettingsStore;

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
pub const SWITCH_AUTH_DIALOG_SELECTOR: &str = "settings-switch-auth-dialog";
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
}

impl ConnectionTest {
    /// What the Test connection row says, or `None` before a test has run.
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

/// Why something did not happen, shown in the header.
struct ShownError {
    message: SharedString,
    ended_by: EndedBy,
}

/// The write whose outcome takes the place of an error. A newer error does too.
enum EndedBy {
    /// One of any of these settings, which were refused.
    Settings(Vec<&'static str>),
    /// Any: `config.toml` could not be read or written.
    AnySetting,
    /// None: the error is about something else.
    Nothing,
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
    settings: Entity<SettingsStore>,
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
    about: About,
    error: Option<ShownError>,
    test: ConnectionTest,
    pending_auth_switch: Option<String>,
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
    /// The input of each number, in the order of [`NumberSetting::ALL`].
    numbers: [CommitInput; NumberSetting::ALL.len()],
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
    /// `passkey_locked` is why there is no passkey to change, if there is none. `operations` is the
    /// app's data operation state, which decides whether Back up now can run and what it shows
    /// meanwhile.
    pub(crate) fn new(
        about: About,
        settings: Entity<SettingsStore>,
        passkey_locked: Option<&'static str>,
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
        let numbers = NumberSetting::ALL.map(|number| {
            CommitInput::new(false, window, cx, move |view: &mut Self, text, _, cx| {
                view.commit_number(number, text, cx);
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
            inputs,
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
            error: None,
            test: ConnectionTest::Idle,
            pending_auth_switch: None,
            os_sign_in: OsSignIn::default(),
            passkey_locked,
            passkey_form: None,
            passkey_button_focus: cx.focus_handle().tab_stop(true),
            backups: Backups::new(operations, cx),
            verify: VerifyRow::default(),
            rebuild: RebuildRow::default(),
            database_export: DatabaseExportRow::default(),
            operation: None,
            numbers,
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

    /// The warning the mode-switch confirmation currently shows.
    pub fn pending_auth_switch(&self) -> Option<&str> {
        self.pending_auth_switch.as_deref()
    }

    pub fn error(&self) -> Option<&str> {
        self.shown_error().map(SharedString::as_str)
    }

    fn shown_error(&self) -> Option<&SharedString> {
        let error = self.error.as_ref().map(|error| &error.message);
        error.or(self.presets.unread.as_ref())
    }

    pub fn is_masked(&self, field: Field, cx: &App) -> bool {
        self.inputs.get(field).is_masked(cx)
    }

    /// What `field` shows now and whether it can be edited.
    pub fn field(&self, field: Field, cx: &App) -> FieldView {
        FieldView {
            value: self.inputs.get(field).text(cx),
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

    /// What the warning under the default-preset select of `kind` says, while it shows one: the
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

    /// The theme the select shows as chosen.
    pub fn chosen_theme(&self, cx: &App) -> Option<ThemeChoice> {
        self.theme.select.read(cx).selected_value().cloned()
    }

    /// The authentication mode the select shows as chosen.
    pub fn selected_auth(&self, cx: &App) -> Option<AuthKind> {
        self.auth_select.read(cx).selected_value().copied()
    }

    fn number_input(&self, number: NumberSetting) -> &CommitInput {
        // `NumberSetting::ALL` lists the variants in declaration order.
        &self.numbers[number as usize]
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
    pub fn locked_reason(&self, row: Row, cx: &App) -> Option<String> {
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
        let field = match row {
            Row::ApiUrl => Field::ApiUrl,
            Row::AuthField(field) => field,
            _ => return None,
        };
        let variable = field.set_by(self.settings.read(cx).environment())?;
        Some(format!("Set by {variable}"))
    }

    /// Puts the saved settings back into every control, discarding unsaved text.
    pub(crate) fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings.read(cx);
        let saved = settings.saved().clone();
        let connection = settings.connection().clone();
        for field in Field::ALL {
            let value = field.value(&connection);
            self.inputs.get(field).set_text(value, window, cx);
        }
        for number in NumberSetting::ALL {
            let value = number.value(&saved).to_string();
            self.number_input(number).set_text(&value, window, cx);
        }
        let summary_url = saved.summarization.api_url.as_deref().unwrap_or_default();
        self.summary_url.set_text(summary_url, window, cx);
        for kind in PromptKind::ALL {
            self.prompt_field(kind)
                .set_text(kind.value(&saved), window, cx);
        }
        self.show_chosen_persona(window, cx);
        self.show_chosen_theme(window, cx);
        self.show_presets_in_use(window, cx);
        let match_mode = saved.server_template_match;
        let width = saved.appearance.chat_width;
        show_choice(&self.auth_select, &self.auth_kind(cx), window, cx);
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

    /// The width the chat width select shows as chosen.
    pub fn chosen_chat_width(&self, cx: &App) -> Option<ChatWidth> {
        self.chat_width_select.read(cx).selected_value().copied()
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

    /// Shows why something other than a change of a setting did not happen.
    pub(crate) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(ShownError {
            message: message.into(),
            ended_by: EndedBy::Nothing,
        });
        cx.notify();
    }

    /// Shows how the write of the settings called `asked` went, in place of the error it answers.
    pub(crate) fn settings_written(
        &mut self,
        asked: &[&'static str],
        outcome: &anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        self.error = match outcome {
            Ok(()) => self.error.take().filter(|error| match &error.ended_by {
                EndedBy::Settings(refused) => !refused.iter().any(|field| asked.contains(field)),
                EndedBy::AnySetting => false,
                EndedBy::Nothing => true,
            }),
            Err(error) => Some(ShownError {
                message: format!("{error:#}").into(),
                ended_by: match error.downcast_ref() {
                    Some(SettingsWriteError::Refused(refusals)) => {
                        EndedBy::Settings(refusals.iter().map(SettingRefusal::field).collect())
                    }
                    Some(SettingsWriteError::Config(_)) | None => EndedBy::AnySetting,
                },
            }),
        };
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
        let kind = self.auth_kind(cx);
        let numbers = NumberSetting::ALL
            .into_iter()
            .filter_map(|number| self.number_edit(number, self.number_input(number).text(cx), cx));
        let url = self.summary_url_edit(self.summary_url.text(cx), cx);
        let prompts = PromptKind::ALL
            .into_iter()
            .filter_map(|kind| self.prompt_edit(kind, self.prompt_field(kind).text(cx), cx));
        Field::ALL
            .into_iter()
            .filter(|field| *field == Field::ApiUrl || field.belongs_to(kind))
            .filter_map(|field| self.field_edit(field, self.inputs.get(field).text(cx), cx))
            .chain(numbers)
            .chain(url)
            .chain(prompts)
            .collect()
    }

    /// The change that saves `text` as `number`, or `None` if it reads as the saved value.
    fn number_edit(&self, number: NumberSetting, text: String, cx: &App) -> Option<SettingChange> {
        let saved = number.value(self.saved(cx)).to_string();
        (text.trim() != saved).then_some(SettingChange::Number(number, text))
    }

    fn summary_url_edit(&self, text: String, cx: &App) -> Option<SettingChange> {
        let saved = self
            .saved(cx)
            .summarization
            .api_url
            .as_deref()
            .unwrap_or_default();
        (text.trim() != saved).then_some(SettingChange::SummaryApiUrl(text))
    }

    fn prompt_edit(&self, kind: PromptKind, text: String, cx: &App) -> Option<SettingChange> {
        (text != kind.value(self.saved(cx))).then_some(SettingChange::Prompt(kind, text))
    }

    fn commit_number(&mut self, number: NumberSetting, text: String, cx: &mut Context<Self>) {
        if let Some(change) = self.number_edit(number, text, cx) {
            cx.emit(SettingsEvent::Change(change));
        }
    }

    fn commit_summary_url(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(change) = self.summary_url_edit(text, cx) {
            cx.emit(SettingsEvent::Change(change));
        }
    }

    fn commit_prompt(&mut self, kind: PromptKind, text: String, cx: &mut Context<Self>) {
        if let Some(change) = self.prompt_edit(kind, text, cx) {
            cx.emit(SettingsEvent::Change(change));
        }
    }

    /// Puts the default into the text area of `kind` and saves it, even when it is saved already,
    /// which ends a refusal of this prompt.
    fn reset_prompt(&mut self, kind: PromptKind, window: &mut Window, cx: &mut Context<Self>) {
        let default = kind.default_text();
        self.prompt_field(kind).set_text(&default, window, cx);
        cx.emit(SettingsEvent::Change(SettingChange::Prompt(kind, default)));
    }

    fn toggle_prompt(&mut self, kind: PromptKind, cx: &mut Context<Self>) {
        self.prompts.get_mut(kind).toggle_expanded();
        cx.notify();
    }

    /// The change that saves `text` as `field`, or `None` if it is what is saved already or the
    /// environment sets the field.
    fn field_edit(&self, field: Field, text: String, cx: &App) -> Option<SettingChange> {
        let settings = self.settings.read(cx);
        let editable = field.set_by(settings.environment()).is_none();
        (editable && field.value(settings.connection()) != text).then(|| field.change(text))
    }

    fn commit(&mut self, field: Field, text: String, cx: &mut Context<Self>) {
        if let Some(change) = self.field_edit(field, text, cx) {
            cx.emit(SettingsEvent::Change(change));
        }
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
        show_choice(&self.auth_select, &self.auth_kind(cx), window, cx);
        cx.notify();
    }

    fn auth_kind(&self, cx: &App) -> AuthKind {
        self.settings.read(cx).connection().auth.kind()
    }

    fn conditions(&self, cx: &App) -> Conditions {
        Conditions {
            auth: self.auth_kind(cx),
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
        let height = dialog_size(DIALOG_MINIMUM_SIZE, window, cx).height;

        let shown_form = self.passkey_form.as_ref().map(|shown| shown.form.clone());
        let navigation = shown_form.is_none().then(|| self.navigation(window, cx));
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.header(cx))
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
