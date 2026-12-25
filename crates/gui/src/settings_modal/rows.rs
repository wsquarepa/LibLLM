//! How each row of Settings is drawn: its title, the control, and what the user needs to know
//! about it. A row whose value is overridden has its control locked and says what overrides it.

use adamantine_app::remembered_device::Gate;
use adamantine_app::settings::{NumberSetting, PromptKind, SettingChange};
use gpui::{
    AnyElement, App, ClickEvent, Context, InteractiveElement as _, IntoElement, Length,
    ParentElement, Pixels, SharedString, Styled, Window, div, prelude::FluentBuilder as _, px,
    relative, transparent_black,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::searchable_list::{SearchableListDelegate, SearchableListItem};
use gpui_component::select::Select;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, FocusableExt as _, StyledExt as _, h_flex, v_flex,
};

use std::path::Path;

use super::catalog::{AUTHENTICATION_HEADING, BACKUPS_HEADING, SendKey};
use super::navigation::NAV_WIDTH;
use super::text::TextSetting;
use super::{
    AUTH_SELECTOR, BACK_UP_NOW_SELECTOR, BACKUPS_ENABLED_SELECTOR, CHAT_WIDTH_SELECTOR,
    CONDENSING_ENABLED_SELECTOR, ConnectionReport, ConnectionTest, DEFAULT_PERSONA_EDIT_SELECTOR,
    DEFAULT_PERSONA_MARKER_SELECTOR, DEFAULT_PERSONA_SELECTOR, EXPORT_DATABASE_SELECTOR,
    FILES_ENABLED_SELECTOR, FORGET_DEVICE_SELECTOR, FORGET_DISMISSED_TEMPLATES_SELECTOR, Field,
    OPEN_PASSKEY_DIALOG_SELECTOR, OS_SIGN_IN_SELECTOR, PAGE_PADDING_X, REBUILD_INDEX_SELECTOR,
    REPLACE_DATABASE_SELECTOR, Row, SEND_WITH_ENTER_SELECTOR, SERVER_TEMPLATE_MATCH_SELECTOR,
    SHOW_THINKING_SELECTOR, SettingsEvent, SettingsModal, TEST_CONNECTION_SELECTOR,
    THEME_MARKER_SELECTOR, THEME_SELECT_EDIT_SELECTOR, THEME_SELECTOR, TLS_SELECTOR,
    dismissed_templates_title, preset_edit_selector, preset_select_selector,
    preset_unresolved_selector, prompt_expand_selector, prompt_reset_selector,
    settings_row_selector, settings_status_selector,
};
use crate::app_view::feedback::show_in_folder_button;
use crate::feedback_line::{FeedbackLine, Tone, feedback_line};
use crate::theme::type_scale::{
    BASE_LINE_HEIGHT, SECONDARY_SIZE, SUPPORTING_LINE_HEIGHT, SUPPORTING_SIZE,
};
use crate::tooltip::tooltipped;

/// The error marker of a theme select whose configured theme is missing or invalid.
const THEME_NOT_LOADED: &str = "Could not be loaded";
/// The error marker of the default persona select whose configured persona is not stored.
const PERSONA_NOT_FOUND: &str = "Not found";
/// Wide enough for the longest authentication mode and for typical preset names.
const SELECT_WIDTH: Pixels = px(200.);
const FIELD_WIDTH: Pixels = px(240.);
const NUMBER_WIDTH: Pixels = px(96.);
pub(super) const CONTROL_HEIGHT: Pixels = px(32.);
const ROW_GAP: Pixels = px(16.);
const ROW_PADDING_Y: Pixels = px(10.);
const ROW_DIVIDER: Pixels = px(1.);
const ROW_TEXT_GAP: Pixels = px(2.);
/// Between a row's text and a control on a line of its own below it.
const ROW_WRAP_GAP: Pixels = px(8.);
/// Between controls that stand side by side.
const CONTROL_GAP: Pixels = px(8.);
/// Wide enough for "Collapse", so that "Expand" turning into it moves nothing.
const EXPAND_WIDTH: Pixels = px(96.);
/// Wide enough for "Edit…", and fixed so that [`narrow_below`] is known.
const EDIT_WIDTH: Pixels = px(58.);
/// The least a row's text takes before its control goes to a line of its own.
const TEXT_MIN_WIDTH: Pixels = px(140.);

/// The width of Settings, inside its frame, below which a row's widest control, a select with
/// its Edit… button, goes to a line of its own.
pub(super) fn narrow_below() -> Pixels {
    let widest_control = SELECT_WIDTH + CONTROL_GAP + EDIT_WIDTH;
    NAV_WIDTH + PAGE_PADDING_X * 2. + TEXT_MIN_WIDTH + ROW_GAP + widest_control
}

/// What the Edit… buttons say on hover: what they open, or why they are greyed.
const EDIT_IN_LIBRARY: &str = "Edit in the Library";
const EDIT_COPY_IN_LIBRARY: &str = "Edit a copy in the Library";
const LOCKED_PRESET: &str = "A locked preset cannot be edited";
const NO_PERSONA_TO_EDIT: &str = "Choose a persona to edit it";

/// Whether only room for a reason stands under a row's title, and no description.
fn title_stands_alone(description: Option<&SharedString>) -> bool {
    description.is_some_and(|text| text.is_empty())
}

/// How far above the top of its title a row with only a title starts the box of its control, so
/// that both are centred on one line. Such a row keeps room for a reason under the title, which
/// would otherwise be centred along with it.
fn control_lift() -> Pixels {
    (CONTROL_HEIGHT - BASE_LINE_HEIGHT) / 2.
}

/// Whether a row is divided from the one below it.
#[derive(Clone, Copy)]
pub(super) enum Divider {
    Below,
    /// The last row of a group, which has nothing to be divided from. It stays as tall as the
    /// others.
    Omitted,
}

/// What a row says in place of its description: how an operation runs, how the last one ended,
/// or why the row cannot act.
#[derive(Clone)]
pub(crate) struct RowStatus {
    /// One line, or a report whose first line sums it up.
    pub(crate) text: String,
    pub(crate) tone: Tone,
}

impl RowStatus {
    /// A status that reports no failure.
    pub(crate) fn quiet(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Quiet,
        }
    }

    pub(super) fn failed(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Failed,
        }
    }
}

/// Show in folder for the file an operation wrote, small and beside what its row says.
fn show_in_folder(file: &Path) -> AnyElement {
    div()
        .flex_shrink_0()
        .child(show_in_folder_button(file).link().xsmall())
        .into_any_element()
}

pub(super) fn status_line(row: Row, status: RowStatus) -> FeedbackLine {
    let RowStatus { text, tone } = status;
    feedback_line(settings_status_selector(row), row.title(), text, tone)
}

/// A title over its description and any note, with the control at the right and `divider`
/// below. A `status` is drawn over the description, which keeps its space, so that the row is
/// the same height with it and without. A child added to the line at full width runs under
/// both.
fn line(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    status: Option<AnyElement>,
    note: Option<AnyElement>,
    control: impl IntoElement,
    divider: Divider,
    cx: &App,
) -> gpui::Div {
    let title = title.into();
    let selected = title.clone();
    let title_only = title_stands_alone(description.as_ref());
    let lift = control_lift();
    h_flex()
        .w_full()
        .flex_wrap()
        .gap_x(ROW_GAP)
        .gap_y(ROW_WRAP_GAP)
        // The lift is given back between the lines, so that a wrapped control keeps its gap.
        .when(title_only, |row| {
            row.items_start().gap_y(ROW_WRAP_GAP + lift)
        })
        .py(ROW_PADDING_Y)
        .border_b(ROW_DIVIDER)
        .border_color(match divider {
            Divider::Below => cx.theme().border,
            Divider::Omitted => transparent_black(),
        })
        .child(
            v_flex()
                .flex_1()
                .min_w(TEXT_MIN_WIDTH)
                .gap(ROW_TEXT_GAP)
                .child(
                    div()
                        .debug_selector(move || format!("settings-title-{selected}"))
                        .text_base()
                        .line_height(BASE_LINE_HEIGHT)
                        .font_medium()
                        .child(title),
                )
                .children(description.map(|description| {
                    div()
                        .relative()
                        .min_h(SUPPORTING_LINE_HEIGHT)
                        .children((!description.is_empty()).then(|| {
                            let described = description.clone();
                            div()
                                .debug_selector(move || format!("settings-description-{described}"))
                                .when(status.is_some(), |text| text.invisible())
                                .text_size(SUPPORTING_SIZE)
                                .line_height(SUPPORTING_LINE_HEIGHT)
                                .text_color(cx.theme().muted_foreground)
                                .child(description)
                        }))
                        .children(status.map(|status| {
                            h_flex().absolute().inset_0().items_start().child(status)
                        }))
                }))
                .children(note),
        )
        .child(
            div()
                .max_w_full()
                .flex_shrink_0()
                .when(title_only, |boxed| {
                    boxed.flex().items_center().h(CONTROL_HEIGHT).mt(-lift)
                })
                .child(control),
        )
}

fn note(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let text = text.into();
    let selected = text.clone();
    div()
        .debug_selector(move || format!("settings-note-{selected}"))
        .text_size(SECONDARY_SIZE)
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

/// A note in the danger colour that marks the row's value as at fault.
fn error_marker(selector: &'static str, text: &'static str, cx: &App) -> AnyElement {
    div()
        .debug_selector(move || selector.to_owned())
        .text_size(SECONDARY_SIZE)
        .text_color(cx.theme().danger)
        .child(text)
        .into_any_element()
}

fn select_box<D>(selector: &'static str, width: Pixels, select: Select<D>) -> AnyElement
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    div()
        .debug_selector(move || selector.to_owned())
        .w(width)
        .min_w_0()
        .max_w_full()
        .h(CONTROL_HEIGHT)
        .child(
            // Without the halo, focus and the open state show as the frame's ring-colour border.
            select
                .focus_ring(false)
                .h(CONTROL_HEIGHT)
                .py_0()
                .text_base(),
        )
        .into_any_element()
}

/// A switch named `selector` for `title`. Turning it asks for the `event` of the new state.
fn switch(
    selector: &'static str,
    title: &'static str,
    checked: bool,
    disabled: bool,
    event: fn(bool) -> SettingsEvent,
    cx: &mut Context<SettingsModal>,
) -> AnyElement {
    div()
        .debug_selector(move || selector.to_owned())
        .child(
            Switch::new(selector)
                .checked(checked)
                .disabled(disabled)
                .accessibility_label(title)
                .on_click(cx.listener(move |_, checked: &bool, _, cx| cx.emit(event(*checked)))),
        )
        .into_any_element()
}

fn button(selector: impl Into<SharedString>, button: Button) -> AnyElement {
    let selector = selector.into();
    div()
        .debug_selector(move || selector.to_string())
        .flex_shrink_0()
        .child(button)
        .into_any_element()
}

/// The Edit… button of the select in the row titled `title`, with `tooltip` on hover.
fn edit_button(
    selector: impl Into<SharedString>,
    title: &str,
    tooltip: &'static str,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let selector = selector.into();
    let button = Button::new(selector.clone())
        .label("Edit…")
        .w(EDIT_WIDTH)
        .accessibility_label(format!("Edit the {title}"))
        .disabled(disabled)
        .on_click(on_click);
    tooltipped(selector, Some(tooltip.into()), button)
        .flex_shrink_0()
        .into_any_element()
}

/// `select` with its Edit… button. The select ends at the row's right edge, as selects without
/// a button do; in a `narrow` window, where the control wraps to its own line, the select
/// starts the line, as they do there.
fn select_with_edit(select: AnyElement, edit: AnyElement, narrow: bool) -> AnyElement {
    let [first, second] = if narrow {
        [select, edit]
    } else {
        [edit, select]
    };
    h_flex()
        .max_w_full()
        .gap(CONTROL_GAP)
        .child(first)
        .child(second)
        .into_any_element()
}

fn value(text: &str) -> gpui::Div {
    div().text_base().child(text.to_owned())
}

impl SettingsModal {
    pub(super) fn row(&self, row: Row, divider: Divider, cx: &mut Context<Self>) -> AnyElement {
        let title = row.title();
        let description = row.description(SendKey::of(self.sends_with_enter(cx)));
        let reserves_status = matches!(
            row,
            Row::AuthField(_)
                | Row::TestConnection
                | Row::Number(NumberSetting::PerFileBytes | NumberSetting::PerMessageBytes)
                | Row::BackUpNow
                | Row::Prompt(PromptKind::Conversation)
        );
        let description = (!description.is_empty() || reserves_status).then_some(description);
        let locked = self.locked_reason(row, cx);
        let disabled = locked.is_some();
        // Under "Backups" the heading already says why, with the steps that fix it.
        let said_by_heading = row.heading() == Some(BACKUPS_HEADING)
            && self.backups.index_unavailable_note().is_some();
        // The Passkey row says why in place of its description, so that it keeps its height.
        let (in_place, below) = match row {
            Row::Passkey => (locked, None),
            _ => (None, locked.filter(|_| !said_by_heading)),
        };
        let locked_note = below.map(|reason| note(reason, cx));
        let (extra, control) = match row {
            Row::SendWithEnter => (
                None,
                switch(
                    SEND_WITH_ENTER_SELECTOR,
                    title,
                    self.sends_with_enter(cx),
                    false,
                    |on| SettingsEvent::Change(SettingChange::SendWithEnter(on)),
                    cx,
                ),
            ),
            Row::ShowThinking => (
                None,
                switch(
                    SHOW_THINKING_SELECTOR,
                    title,
                    self.shows_thinking(cx),
                    false,
                    |on| SettingsEvent::Change(SettingChange::ShowThinking(on)),
                    cx,
                ),
            ),
            Row::DefaultPersona => {
                let marker = self
                    .default_persona_missing(cx)
                    .then(|| error_marker(DEFAULT_PERSONA_MARKER_SELECTOR, PERSONA_NOT_FOUND, cx));
                let target = self.stored_default_persona(cx).cloned();
                let select = select_box(
                    DEFAULT_PERSONA_SELECTOR,
                    SELECT_WIDTH,
                    Select::new(&self.default_persona.select).accessibility_label(title),
                );
                let tooltip = if target.is_some() {
                    EDIT_IN_LIBRARY
                } else {
                    NO_PERSONA_TO_EDIT
                };
                let edit = edit_button(
                    DEFAULT_PERSONA_EDIT_SELECTOR,
                    title,
                    tooltip,
                    target.is_none(),
                    cx.listener(move |_, _, _, cx| {
                        if let Some(id) = &target {
                            cx.emit(SettingsEvent::EditPersona(id.clone()));
                        }
                    }),
                );
                (
                    marker,
                    select_with_edit(select, edit, self.backups.is_narrow()),
                )
            }
            Row::Theme => {
                let select = Select::new(&self.theme.select).accessibility_label(title);
                let (marker, select) = match self.unavailable_theme(cx) {
                    Some(name) => (
                        Some(error_marker(THEME_MARKER_SELECTOR, THEME_NOT_LOADED, cx)),
                        select.placeholder(name.to_owned()),
                    ),
                    None => (None, select),
                };
                // A built-in, or a theme that is not listed, is edited as a new copy.
                let tooltip = if self.custom_theme_shown(cx) {
                    EDIT_IN_LIBRARY
                } else {
                    EDIT_COPY_IN_LIBRARY
                };
                let edit = edit_button(
                    THEME_SELECT_EDIT_SELECTOR,
                    title,
                    tooltip,
                    false,
                    cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::EditTheme)),
                );
                let select = select_box(THEME_SELECTOR, SELECT_WIDTH, select);
                (
                    marker,
                    select_with_edit(select, edit, self.backups.is_narrow()),
                )
            }
            Row::ChatWidth => (
                None,
                select_box(
                    CHAT_WIDTH_SELECTOR,
                    SELECT_WIDTH,
                    Select::new(&self.chat_width_select).accessibility_label(title),
                ),
            ),
            Row::Authentication => (
                locked_note,
                select_box(
                    AUTH_SELECTOR,
                    SELECT_WIDTH,
                    Select::new(&self.auth_select)
                        .disabled(disabled)
                        .accessibility_label(AUTHENTICATION_HEADING),
                ),
            ),
            Row::ApiUrl => (
                locked_note,
                self.text_control(
                    TextSetting::Field(Field::ApiUrl),
                    FIELD_WIDTH,
                    title,
                    disabled,
                ),
            ),
            Row::AuthField(field) => (
                locked_note,
                self.text_control(TextSetting::Field(field), FIELD_WIDTH, title, disabled),
            ),
            Row::TlsSkipVerify => (
                locked_note,
                switch(
                    TLS_SELECTOR,
                    title,
                    self.settings.read(cx).connection().tls_skip_verify,
                    disabled,
                    |on| SettingsEvent::Change(SettingChange::TlsSkipVerify(on)),
                    cx,
                ),
            ),
            Row::TestConnection => (
                None,
                button(
                    TEST_CONNECTION_SELECTOR,
                    Button::new(TEST_CONNECTION_SELECTOR)
                        .label("Test")
                        .accessibility_label(title)
                        .disabled(self.test == ConnectionTest::Running)
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::TestConnection)),
                        ),
                ),
            ),
            Row::DefaultPreset(kind) => {
                // The kind's locked preset has no editor.
                let locked = self
                    .preset_in_use(kind, cx)
                    .is_some_and(|id| kind.locked_id() == Some(id));
                let warning = self.preset_warning(kind, cx).map(|warning| {
                    div()
                        .debug_selector(move || preset_unresolved_selector(kind))
                        .text_size(SECONDARY_SIZE)
                        .text_color(cx.theme().danger)
                        .child(warning)
                        .into_any_element()
                });
                let select = select_box(
                    preset_select_selector(kind),
                    SELECT_WIDTH,
                    Select::new(self.presets.get(kind)).accessibility_label(title),
                );
                let edit = edit_button(
                    preset_edit_selector(kind),
                    title,
                    if locked {
                        LOCKED_PRESET
                    } else {
                        EDIT_IN_LIBRARY
                    },
                    locked,
                    cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::EditPreset(kind))),
                );
                (
                    warning,
                    select_with_edit(select, edit, self.backups.is_narrow()),
                )
            }
            Row::ServerTemplateMatch => (
                None,
                select_box(
                    SERVER_TEMPLATE_MATCH_SELECTOR,
                    SELECT_WIDTH,
                    Select::new(&self.template_match_select).accessibility_label(title),
                ),
            ),
            Row::DismissedTemplates => {
                let shown_title = dismissed_templates_title(self.dismissed_templates);
                let forget = button(
                    FORGET_DISMISSED_TEMPLATES_SELECTOR,
                    Button::new(FORGET_DISMISSED_TEMPLATES_SELECTOR)
                        .label("Forget")
                        .accessibility_label(format!("Forget the {title}"))
                        .disabled(self.dismissed_templates.unwrap_or_default() == 0)
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SettingsEvent::ForgetDismissedTemplates);
                        })),
                );
                return line(shown_title, description, None, None, forget, divider, cx)
                    .debug_selector(move || settings_row_selector(row))
                    .into_any_element();
            }
            Row::FilesEnabled => (
                locked_note,
                switch(
                    FILES_ENABLED_SELECTOR,
                    title,
                    self.saved(cx).files.enabled,
                    disabled,
                    |on| SettingsEvent::Change(SettingChange::FilesEnabled(on)),
                    cx,
                ),
            ),
            Row::CondensingEnabled => (
                locked_note,
                switch(
                    CONDENSING_ENABLED_SELECTOR,
                    title,
                    self.saved(cx).summarization.enabled,
                    disabled,
                    |on| SettingsEvent::Change(SettingChange::CondensingEnabled(on)),
                    cx,
                ),
            ),
            Row::Number(number) => (
                locked_note,
                self.text_control(TextSetting::Number(number), NUMBER_WIDTH, title, disabled),
            ),
            Row::SummaryApiUrl => (
                locked_note,
                self.text_control(TextSetting::SummaryUrl, FIELD_WIDTH, title, disabled),
            ),
            Row::Prompt(kind) => (
                locked_note,
                self.prompt_buttons(kind, disabled, cx).into_any_element(),
            ),
            Row::Passkey => (
                locked_note,
                button(
                    OPEN_PASSKEY_DIALOG_SELECTOR,
                    Button::new(OPEN_PASSKEY_DIALOG_SELECTOR)
                        .label("Change passkey")
                        .track_focus(&self.passkey_button_focus)
                        .disabled(disabled)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ChangePasskey))),
                ),
            ),
            Row::RememberedDevice => (
                None,
                button(
                    FORGET_DEVICE_SELECTOR,
                    Button::new(FORGET_DEVICE_SELECTOR)
                        .label("Forget this device")
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ForgetThisDevice)),
                        ),
                ),
            ),
            Row::OsSignIn => (
                None,
                switch(
                    OS_SIGN_IN_SELECTOR,
                    title,
                    self.os_sign_in.gate == Gate::Gated,
                    !self.os_sign_in.can_turn(match self.os_sign_in.gate {
                        Gate::Gated => Gate::Ungated,
                        Gate::Ungated => Gate::Gated,
                    }),
                    |on| {
                        SettingsEvent::RequireOsSignIn(if on { Gate::Gated } else { Gate::Ungated })
                    },
                    cx,
                ),
            ),
            Row::BackUpNow => (
                locked_note,
                self.operation_button(
                    row,
                    BACK_UP_NOW_SELECTOR,
                    "Back up",
                    self.backups.actions_blocked(),
                    SettingsEvent::BackUpNow,
                    cx,
                ),
            ),
            Row::Verify => (locked_note, self.verify_control(cx)),
            Row::RebuildIndex => (
                locked_note,
                self.operation_button(
                    row,
                    REBUILD_INDEX_SELECTOR,
                    "Rebuild",
                    self.backups.actions_blocked(),
                    SettingsEvent::RebuildIndex,
                    cx,
                ),
            ),
            Row::ReplaceDatabase => (
                locked_note,
                self.operation_button(
                    row,
                    REPLACE_DATABASE_SELECTOR,
                    "Replace…",
                    self.backups.actions_blocked(),
                    SettingsEvent::ReplaceDatabase,
                    cx,
                ),
            ),
            Row::ExportDatabase => (
                locked_note,
                // The export needs no backup index, so only a running data operation disables it.
                self.operation_button(
                    row,
                    EXPORT_DATABASE_SELECTOR,
                    "Export…",
                    self.backups.running().is_some(),
                    SettingsEvent::ExportDatabase,
                    cx,
                ),
            ),
            // The group's heading names the list, so the row draws no title of its own.
            Row::BackupPoints => {
                return div()
                    .w_full()
                    .debug_selector(move || settings_row_selector(row))
                    .child(self.backup_point_list(cx))
                    .into_any_element();
            }
            Row::BackupsEnabled => (
                locked_note,
                switch(
                    BACKUPS_ENABLED_SELECTOR,
                    title,
                    self.saved(cx).backup.enabled,
                    disabled,
                    |on| SettingsEvent::Change(SettingChange::BackupsEnabled(on)),
                    cx,
                ),
            ),
            Row::Version => (None, value(&self.about.version).into_any_element()),
            Row::UpdateChannel => (None, value(&self.about.channel).into_any_element()),
        };
        let status = match row {
            // Why OS sign-in is locked is read after Settings opens, so it is said here too.
            Row::OsSignIn => self.os_sign_in_status(),
            Row::Passkey => in_place.map(RowStatus::quiet),
            // Why nothing was replaced stays, also when it is the index that now locks the row.
            Row::ReplaceDatabase => self.operation_status(row),
            // A locked row says why instead, below its description for as long as it is locked.
            _ if disabled => None,
            Row::BackUpNow | Row::Verify | Row::RebuildIndex | Row::ExportDatabase => {
                self.operation_status(row)
            }
            Row::TestConnection => self
                .not_started_status(row)
                .or_else(|| self.connection_status()),
            _ => self.refusal_in_row(row).map(RowStatus::failed),
        };
        let action = match row {
            Row::OsSignIn => self.polkit_install_control(cx),
            Row::ExportDatabase => self.result_file(row).map(show_in_folder),
            _ => None,
        };
        // Only a row with an input has a refusal, and it has no other status.
        let spoken = self.row_refusal(row).map(|refusal| refusal.spoken.clone());
        let status = status.map(|status| {
            status_line(row, status)
                .spoken(spoken)
                .action(action)
                .into_any_element()
        });
        // A prompt's text area runs under its buttons, which stay put when it grows.
        let area = match row {
            Row::Prompt(kind) => {
                let setting = TextSetting::Prompt(kind);
                let area = self.text_control(setting, relative(1.), title, disabled);
                // Under a title alone, the gap between lines also gives back the lift.
                let below_title = title_stands_alone(description.as_ref());
                Some(
                    div()
                        .w_full()
                        .when(below_title, |boxed| boxed.mt(-control_lift()))
                        .child(area),
                )
            }
            _ => None,
        };
        let drawn = line(title, description, status, extra, control, divider, cx)
            .children(area)
            .debug_selector(move || settings_row_selector(row));
        self.revealed(row, drawn, cx)
    }

    /// The input of `setting`, `width` wide.
    fn text_control(
        &self,
        setting: TextSetting,
        width: impl Into<Length> + Clone,
        title: &'static str,
        read_only: bool,
    ) -> AnyElement {
        div()
            .debug_selector(move || setting.selector().to_owned())
            .w(width)
            .max_w_full()
            .child(self.entry(setting).element(read_only, title))
            .into_any_element()
    }

    /// Expand and Reset to default, which sit beside a prompt's title.
    fn prompt_buttons(
        &self,
        kind: PromptKind,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let entry = self.entry(TextSetting::Prompt(kind));
        let expanded = entry.expanded;
        let is_default = entry.text(cx) == kind.default_text();
        h_flex()
            .gap(CONTROL_GAP)
            .child(button(
                prompt_expand_selector(kind),
                Button::new(prompt_expand_selector(kind))
                    .w(EXPAND_WIDTH)
                    .label(if expanded { "Collapse" } else { "Expand" })
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_prompt(kind, cx))),
            ))
            .child(button(
                prompt_reset_selector(kind),
                Button::new(prompt_reset_selector(kind))
                    .label("Reset to default")
                    .disabled(disabled || is_default)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.reset_prompt(kind, window, cx);
                    })),
            ))
    }

    fn connection_status(&self) -> Option<RowStatus> {
        let tone = match &self.test {
            ConnectionTest::Idle => return None,
            ConnectionTest::Running | ConnectionTest::Done(ConnectionReport::Reachable { .. }) => {
                Tone::Quiet
            }
            ConnectionTest::Done(ConnectionReport::Failed { .. }) => Tone::Failed,
        };
        self.test.message().map(|text| RowStatus { text, tone })
    }
}
