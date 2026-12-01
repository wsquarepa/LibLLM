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
mod field;
mod rebuild_index;
mod row_operation;
mod rows;
mod verify;

use adamantine_app::backup_points::BackupPoint;
use adamantine_app::backup_verify::VerifyScope;
use adamantine_app::data_operation::DataOperations;
use adamantine_app::presets::{PresetKind, PresetLibrary};
use adamantine_app::probes::ConnectionReport;
use adamantine_app::settings::{EffectiveSettings, RetentionNumber, SettingChange};
use adamantine_core::config::{AuthKind, BackupConfig, Config, ThemeMode};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle, Pixels,
    Role, ScrollHandle, SharedString, Styled, StyledText, Subscription, Window, actions, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex, window_paddings,
};
use uuid::Uuid;

use self::backups::Backups;
pub use self::backups::{
    BACK_UP_NOW_SELECTOR, INDEX_UNAVAILABLE_NOTE, REPLACE_DATABASE_SELECTOR, backup_point_selector,
    check_with_passkey_selector, restore_selector,
};
use self::catalog::{Conditions, matching_rows, section_rows, selection_for};
pub use self::catalog::{Row, Section};
use self::choices::{Choice, ChoiceSelect, choice_select, show_choice};
use self::field::Inputs;
pub use self::field::{Field, FieldView};
pub use self::rebuild_index::REBUILD_INDEX_SELECTOR;
use self::rebuild_index::RebuildRow;
pub use self::row_operation::CANCEL_OPERATION_SELECTOR;
pub(crate) use self::row_operation::RowOperation;
use self::rows::CONTROL_HEIGHT;
use self::verify::VerifyRow;
pub use self::verify::{FULL_CHECK_SELECTOR, VERIFY_SELECTOR};
use crate::dialog_controls::close_button;
use crate::form::CommitInput;
use crate::keyboard::{
    CursorDirection, NextItem, PreviousItem, SETTINGS_CONTEXT, SETTINGS_PASSKEY_CONTEXT,
    SETTINGS_RAIL_CONTEXT, cursor_index,
};
use crate::passkey_dialog::{PasskeyDialog, PasskeyDialogEvent};
use crate::theme::{
    self,
    type_scale::{BASE_LINE_HEIGHT, HEADING_SIZE, SECONDARY_SIZE},
};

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
pub const BACKUPS_ENABLED_SELECTOR: &str = "settings-backups-enabled";

/// The modal's preferred width; the dialog shrinks it to fit the window.
pub(crate) const DIALOG_WIDTH: Pixels = px(820.);
const DIALOG_MAX_HEIGHT: Pixels = px(540.);
/// The dialog surface's border, on each side.
const DIALOG_BORDER: Pixels = px(1.);
const NAV_WIDTH: Pixels = px(210.);
const NAV_BORDER: Pixels = px(1.);
const NAV_PADDING: Pixels = px(12.);
const NAV_GAP: Pixels = px(2.);
/// With the gap on each side of it, this sets the first section 12 px below the search field.
const SEARCH_SPACER: Pixels = px(8.);
const SEARCH_ICON_SIZE: Pixels = px(14.);
const NAV_ITEM_PADDING_X: Pixels = px(10.);
const NAV_ITEM_PADDING_Y: Pixels = px(7.);
const HEADER_HEIGHT: Pixels = px(56.);
const HEADER_GAP: Pixels = px(8.);
const PAGE_PADDING_X: Pixels = px(20.);
const BODY_PADDING_Y: Pixels = px(8.);
/// Between a heading and its rows, and between rows.
const BODY_GAP: Pixels = px(4.);
const GROUP_GAP: Pixels = px(16.);

const AUTH_KINDS: [AuthKind; 5] = [
    AuthKind::None,
    AuthKind::Basic,
    AuthKind::Bearer,
    AuthKind::Header,
    AuthKind::Query,
];
const THEME_MODES: [ThemeMode; 3] = [ThemeMode::Light, ThemeMode::Dark, ThemeMode::System];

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

/// Names a theme mode's option in the open select.
pub fn theme_mode_selector(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "settings-theme-system",
        ThemeMode::Light => "settings-theme-light",
        ThemeMode::Dark => "settings-theme-dark",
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

/// Names a preset's option in an open select.
pub fn preset_option_selector(id: Uuid) -> String {
    format!("settings-preset-option-{id}")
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

/// Names a section's rail entry.
pub fn section_selector(section: Section) -> &'static str {
    match section {
        Section::General => "settings-section-general",
        Section::Connection => "settings-section-connection",
        Section::Generation => "settings-section-generation",
        Section::DataSecurity => "settings-section-data-security",
        Section::About => "settings-section-about",
    }
}

/// Names a row while it is on screen.
pub fn settings_row_selector(row: Row) -> String {
    format!("settings-row-{}", row.key())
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

fn theme_label(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "System",
        ThemeMode::Light => "Light",
        ThemeMode::Dark => "Dark",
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
    ThemeMode(ThemeMode),
    TestConnection,
    ChangePasskey,
    ForgetThisDevice,
    BackUpNow,
    Verify(VerifyScope),
    RebuildIndex,
    /// Replace database from file…, before its file is chosen.
    ReplaceDatabase,
    /// Restore… on this backup point.
    Restore(BackupPoint),
    /// "Check with its passkey…" on the backup point with this id.
    CheckWithPasskey(String),
}

/// The select of one kind of default preset, with the names it lists.
struct PresetSelect {
    select: ChoiceSelect<Uuid>,
    names: Vec<String>,
}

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

pub struct SettingsModal {
    section: Section,
    search: Entity<InputState>,
    inputs: Inputs,
    theme_select: ChoiceSelect<ThemeMode>,
    auth_select: ChoiceSelect<AuthKind>,
    presets: PresetSelects,
    effective: Option<EffectiveSettings>,
    send_with_enter: bool,
    show_thinking: bool,
    about: About,
    error: Option<SharedString>,
    test: ConnectionTest,
    pending_auth_switch: Option<String>,
    device_remembered: bool,
    /// Why there is no passkey to change, if there is none.
    passkey_locked: Option<&'static str>,
    passkey_form: Option<ShownPasskeyForm>,
    /// Where the focus returns when the passkey form is left.
    passkey_button_focus: FocusHandle,
    backups: Backups,
    verify: VerifyRow,
    rebuild: RebuildRow,
    /// The long data operation that runs, shown in the row that started it.
    operation: Option<RowOperation>,
    /// The `[backup]` settings as saved.
    backup: BackupConfig,
    /// An input per retention number, in the order of [`RetentionNumber::ALL`].
    retention: [CommitInput; RetentionNumber::ALL.len()],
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
        let retention = RetentionNumber::ALL.map(|number| {
            CommitInput::new(false, window, cx, move |view: &mut Self, text, _, cx| {
                view.commit_retention(number, text, cx);
            })
        });

        let themes =
            THEME_MODES.map(|mode| Choice::new(mode, theme_label(mode), theme_mode_selector(mode)));
        let (theme_select, theme_subscription) =
            choice_select(themes.to_vec(), window, cx, |_, mode, _, cx| {
                cx.emit(SettingsEvent::ThemeMode(mode));
            });
        let modes =
            AUTH_KINDS.map(|kind| Choice::new(kind, auth_label(kind), auth_mode_selector(kind)));
        let (auth_select, auth_subscription) =
            choice_select(modes.to_vec(), window, cx, Self::choose_auth_mode);

        let mut subscriptions = vec![search_subscription, theme_subscription, auth_subscription];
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
                names: Vec::new(),
            }
        };
        let presets = PresetSelects {
            instruct: preset_select(PresetKind::Instruct),
            context: preset_select(PresetKind::Context),
            reasoning: preset_select(PresetKind::Reasoning),
        };

        Self {
            section: Section::General,
            search,
            inputs,
            theme_select,
            auth_select,
            presets,
            effective: None,
            send_with_enter: true,
            show_thinking: false,
            about,
            error: None,
            test: ConnectionTest::Idle,
            pending_auth_switch: None,
            device_remembered: false,
            passkey_locked: None,
            passkey_form: None,
            passkey_button_focus: cx.focus_handle().tab_stop(true),
            backups: Backups::new(operations, cx),
            verify: VerifyRow::default(),
            rebuild: RebuildRow::default(),
            operation: None,
            backup: BackupConfig::default(),
            retention,
            focus: cx.focus_handle(),
            // GPUI reads the Tab order from a tracked handle, not from the element.
            rail_focus: cx.focus_handle().tab_stop(true),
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
        self.send_with_enter
    }

    /// Whether the "Show thinking by default" switch is on.
    pub fn shows_thinking(&self) -> bool {
        self.show_thinking
    }

    pub fn about(&self) -> &About {
        &self.about
    }

    /// Whether the open directory has a remembered device, which is when "Forget this device" is
    /// offered.
    pub fn device_remembered(&self) -> bool {
        self.device_remembered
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

    /// The preset the default-preset select of `kind` shows as chosen.
    pub fn chosen_preset(&self, kind: PresetKind, cx: &App) -> Option<Uuid> {
        self.presets
            .get(kind)
            .select
            .read(cx)
            .selected_value()
            .copied()
    }

    /// The authentication mode the select shows as chosen.
    pub fn selected_auth(&self, cx: &App) -> Option<AuthKind> {
        self.auth_select.read(cx).selected_value().copied()
    }

    fn retention_input(&self, number: RetentionNumber) -> &CommitInput {
        // `RetentionNumber::ALL` lists the variants in declaration order.
        &self.retention[number as usize]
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
        theme_mode: ThemeMode,
        config: &Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backup = &config.backup;
        for field in Field::ALL {
            let value = &field.setting(&settings).value;
            self.inputs.get(field).set_text(value, window, cx);
        }
        for number in RetentionNumber::ALL {
            let value = number.value(backup).to_string();
            self.retention_input(number).set_text(&value, window, cx);
        }
        self.backup = backup.clone();
        show_choice(&self.theme_select, &theme_mode, window, cx);
        show_choice(&self.auth_select, &settings.auth.kind.value, window, cx);
        self.effective = Some(settings);
        self.send_with_enter = config.composer.send_with_enter;
        self.show_thinking = config.messages.show_thinking;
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
        for kind in [
            PresetKind::Instruct,
            PresetKind::Context,
            PresetKind::Reasoning,
        ] {
            let options = library.options(kind);
            let chosen = library.chosen_id(kind, config);
            let preset = self.presets.get_mut(kind);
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

    /// The changes typed into the fields on offer but not yet committed.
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
            .collect()
    }

    /// The change that saves `text` as `number`, or `None` if it reads as the saved value.
    fn retention_edit(&self, number: RetentionNumber, text: String) -> Option<SettingChange> {
        let saved = number.value(&self.backup).to_string();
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

    fn move_section(
        &mut self,
        direction: CursorDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = Section::ALL.iter().position(|s| *s == self.section);
        if let Some(index) = cursor_index(current, Section::ALL.len(), direction) {
            self.select_section(Section::ALL[index], window, cx);
        }
    }

    fn rail(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .id("settings-rail")
            .key_context(SETTINGS_RAIL_CONTEXT)
            .track_focus(&self.rail_focus)
            .role(Role::ListBox)
            .aria_label("Settings sections")
            .flex_1()
            .gap(NAV_GAP)
            // Pulled out by the outline's width, so the entries line up with the search field.
            .m(-theme::FOCUS_RING_WIDTH)
            .map(|rail| theme::focus_ring(rail, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|view, _: &PreviousItem, window, cx| {
                view.move_section(CursorDirection::Previous, window, cx);
            }))
            .on_action(cx.listener(|view, _: &NextItem, window, cx| {
                view.move_section(CursorDirection::Next, window, cx);
            }))
            .children(Section::ALL.map(|section| {
                div()
                    .id(section.key())
                    .debug_selector(move || section_selector(section).to_owned())
                    .role(Role::ListBoxOption)
                    .aria_label(section.label())
                    .aria_selected(section == self.section)
                    .px(NAV_ITEM_PADDING_X)
                    .py(NAV_ITEM_PADDING_Y)
                    .text_base()
                    .line_height(BASE_LINE_HEIGHT)
                    .rounded(cx.theme().radius)
                    .cursor_pointer()
                    .map(|entry| {
                        let fill = cx.theme().sidebar_accent;
                        if section == self.section {
                            entry.font_medium().bg(fill)
                        } else {
                            entry.hover(move |entry| entry.bg(fill.opacity(0.5)))
                        }
                    })
                    .child(section.label())
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.select_section(section, window, cx);
                        window.focus(&view.rail_focus, cx);
                    }))
            }))
    }

    /// The grey column on the left: the search field over the rail.
    fn navigation(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let search_focused = self.search_focus(cx).is_focused(window);
        let search = Input::new(&self.search)
            // The halo is replaced by the ring colour on the field's own border.
            .focus_bordered(false)
            .when(search_focused, |search| {
                search.border_color(cx.theme().ring)
            })
            .py_0()
            .text_base()
            .aria_label("Search settings")
            .prefix(
                Icon::new(IconName::Search)
                    .with_size(SEARCH_ICON_SIZE)
                    .text_color(cx.theme().muted_foreground),
            );
        let corner = cx.theme().radius_lg - DIALOG_BORDER;
        v_flex()
            .debug_selector(|| NAV_SELECTOR.to_owned())
            .w(NAV_WIDTH)
            .h_full()
            .flex_shrink_0()
            .p(NAV_PADDING)
            .gap(NAV_GAP)
            .bg(cx.theme().sidebar)
            .border_r(NAV_BORDER)
            .border_color(cx.theme().border)
            // The column's own fill has to follow the dialog's rounded corners.
            .rounded_tl(corner)
            .rounded_bl(corner)
            .child(
                div()
                    .debug_selector(|| SEARCH_SELECTOR.to_owned())
                    .flex_shrink_0()
                    .child(Styled::h(search, CONTROL_HEIGHT)),
            )
            .child(div().h(SEARCH_SPACER).flex_shrink_0())
            .child(self.rail(cx))
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement {
        let back = self.passkey_form.is_some().then(|| {
            div()
                .debug_selector(|| SETTINGS_BACK_SELECTOR.to_owned())
                .child(
                    Button::new("settings-back")
                        .small()
                        .ghost()
                        .icon(IconName::ArrowLeft)
                        .label("Back")
                        .disabled(self.is_changing_passkey(cx))
                        .on_click(cx.listener(|view, _, _, cx| view.leave_passkey_form(cx))),
                )
        });
        let trail = self.breadcrumb();
        // What leads to the shown page is muted; the page's own name is not.
        let name_start = trail.rfind('/').map_or(0, |slash| slash + 1);
        let highlights = [
            (
                0..name_start,
                HighlightStyle {
                    color: Some(cx.theme().muted_foreground),
                    ..Default::default()
                },
            ),
            (
                name_start..trail.len(),
                HighlightStyle {
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            ),
        ];
        h_flex()
            .flex_shrink_0()
            .h(HEADER_HEIGHT)
            .px(PAGE_PADDING_X)
            .justify_between()
            .child(
                h_flex().gap(HEADER_GAP).children(back).child(
                    div()
                        .debug_selector(|| BREADCRUMB_SELECTOR.to_owned())
                        .text_size(HEADING_SIZE)
                        .child(StyledText::new(trail).with_highlights(highlights)),
                ),
            )
            .child(div().debug_selector(|| CLOSE_SELECTOR.to_owned()).child(
                close_button("settings-close", cx.theme().foreground).on_click(cx.listener(
                    |_, _, window, cx| {
                        window.dispatch_action(Box::new(gpui_component::dialog::Cancel), cx);
                    },
                )),
            ))
    }

    /// Rows that share a heading, under it. `rows` must not be empty.
    fn group(
        &self,
        rows: &[Row],
        settings: &EffectiveSettings,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let heading = rows[0].heading();
        let rows = rows
            .iter()
            .map(|&row| self.row(row, settings, cx))
            .collect::<Vec<_>>();
        v_flex()
            .gap(BODY_GAP)
            .child(
                div()
                    .debug_selector(move || format!("settings-heading-{heading}"))
                    .text_base()
                    .line_height(BASE_LINE_HEIGHT)
                    .font_semibold()
                    .child(heading),
            )
            .children(rows)
    }

    fn content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_query = !self.query(cx).is_empty();
        let sections = self.visible_rows(cx);
        let empty = sections.is_empty().then(|| {
            div()
                .debug_selector(|| EMPTY_SEARCH_SELECTOR.to_owned())
                .text_color(cx.theme().muted_foreground)
                .child("No settings match")
        });
        let groups = match self.effective.clone() {
            Some(settings) => sections
                .into_iter()
                .map(|(section, rows)| {
                    let section_label = has_query.then(|| {
                        div()
                            .text_size(SECONDARY_SIZE)
                            .font_medium()
                            .text_color(cx.theme().muted_foreground)
                            .child(section.label())
                    });
                    let groups = rows
                        .chunk_by(|a, b| a.heading() == b.heading())
                        .map(|group| self.group(group, &settings, cx))
                        .collect::<Vec<_>>();
                    v_flex()
                        .gap(GROUP_GAP)
                        .children(section_label)
                        .children(groups)
                })
                .collect(),
            None => Vec::new(),
        };
        v_flex()
            .id("settings-content")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            // The padding also keeps the controls' focus rings clear of the scroll area's clip.
            .px(PAGE_PADDING_X)
            .py(BODY_PADDING_Y)
            .gap(GROUP_GAP)
            .children(groups)
            .children(empty)
    }
}

impl Render for SettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The height the dialog gives its surface: the preferred one, less a margin around it in
        // a window too small for that.
        let viewport = window.viewport_size();
        let padding = window_paddings(window);
        let margins = cx.theme().spacing_tokens().lg * 2.;
        let height =
            DIALOG_MAX_HEIGHT.min(viewport.height - padding.top - padding.bottom - margins);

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
