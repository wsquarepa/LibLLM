//! How each row of Settings is drawn: its title, the control, and what the user needs to know
//! about it. A row whose value is overridden has its control locked and says what overrides it.

use adamantine_app::remembered_device::Gate;
use adamantine_app::settings::{EffectiveSettings, PromptKind, RetentionNumber, SettingChange};
use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement, Pixels, Role,
    SharedString, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::searchable_list::{SearchableListDelegate, SearchableListItem};
use gpui_component::select::Select;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, FocusableExt as _, Sizable as _, StyledExt as _, h_flex,
    v_flex,
};

use super::catalog::SendKey;
use super::{
    AUTH_SELECTOR, BACK_UP_NOW_SELECTOR, BACKUPS_ENABLED_SELECTOR, CHAT_WIDTH_SELECTOR,
    CONDENSING_ENABLED_SELECTOR, CONNECTION_RESULT_SELECTOR, ConnectionTest,
    DEFAULT_PERSONA_EDIT_SELECTOR, DEFAULT_PERSONA_MARKER_SELECTOR, DEFAULT_PERSONA_SELECTOR,
    FILES_ENABLED_SELECTOR, FORGET_DEVICE_SELECTOR, FORGET_DISMISSED_TEMPLATES_SELECTOR, Field,
    OPEN_PASSKEY_DIALOG_SELECTOR, OS_SIGN_IN_SELECTOR, REPLACE_DATABASE_SELECTOR, Row,
    SEND_WITH_ENTER_SELECTOR, SERVER_TEMPLATE_MATCH_SELECTOR, SHOW_THINKING_SELECTOR,
    SUMMARY_API_URL_SELECTOR, SettingsEvent, SettingsModal, TEST_CONNECTION_SELECTOR,
    THEME_MARKER_SELECTOR, THEME_SELECT_EDIT_SELECTOR, THEME_SELECTOR, TLS_SELECTOR,
    dismissed_templates_title, limit_selector, preset_edit_selector, preset_select_selector,
    preset_unresolved_selector, prompt_expand_selector, prompt_reset_selector, prompt_selector,
    retention_selector, settings_row_selector, settings_status_details_selector,
    settings_status_selector, unresolved_warning,
};
use crate::app_view::feedback;
use crate::form::CommitInput;
use crate::theme::type_scale::{
    BASE_LINE_HEIGHT, SECONDARY_SIZE, SUPPORTING_LINE_HEIGHT, SUPPORTING_SIZE,
};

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
const STATUS_DETAILS_GAP: Pixels = px(8.);

/// What a row says of a data operation: that it runs or waits, or how the last one ended.
pub(super) struct RowStatus {
    /// One line, or a report whose first line sums it up.
    pub(super) text: String,
    pub(super) failed: bool,
}

impl RowStatus {
    /// A status that reports no failure.
    pub(super) fn quiet(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            failed: false,
        }
    }
}

/// One line of `status`, cut off when too long, with Details showing all of a failure or a
/// report of several lines.
fn status_line(row: Row, status: RowStatus, cx: &App) -> AnyElement {
    let RowStatus { text, failed } = status;
    let mut lines = text.lines();
    let summary = lines.next().unwrap_or_default().to_owned();
    let has_details = failed || lines.next().is_some();
    let report = SharedString::from(text);
    h_flex()
        .id(SharedString::from(settings_status_selector(row)))
        .debug_selector(move || settings_status_selector(row))
        .role(Role::Status)
        .aria_label(report.clone())
        .size_full()
        .gap(STATUS_DETAILS_GAP)
        .text_size(SECONDARY_SIZE)
        .text_color(if failed {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        })
        .child(div().min_w_0().truncate().child(summary))
        .when(has_details, |line| {
            line.child(
                div()
                    .debug_selector(move || settings_status_details_selector(row))
                    .flex_shrink_0()
                    .child(
                        Button::new(SharedString::from(settings_status_details_selector(row)))
                            .link()
                            .xsmall()
                            .label("Details")
                            .accessibility_label(format!("Details of {}", row.title()))
                            .on_click(move |_, window, cx| {
                                feedback::show_report(row.title(), report.clone(), window, cx);
                            }),
                    ),
            )
        })
        .into_any_element()
}

/// A title over its description and any note, with the control at the right and a divider
/// below. A `status` is drawn over the description, which keeps its space, so that the row is
/// the same height with it and without.
fn line(
    title: impl Into<SharedString>,
    description: &'static str,
    status: Option<AnyElement>,
    note: Option<AnyElement>,
    control: impl IntoElement,
    cx: &App,
) -> gpui::Div {
    let title = title.into();
    let selected = title.clone();
    h_flex()
        .w_full()
        .gap(ROW_GAP)
        .py(ROW_PADDING_Y)
        .border_b(ROW_DIVIDER)
        .border_color(cx.theme().border)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(ROW_TEXT_GAP)
                .child(
                    div()
                        .debug_selector(move || format!("settings-title-{selected}"))
                        .text_base()
                        .line_height(BASE_LINE_HEIGHT)
                        .font_medium()
                        .child(title),
                )
                .child(
                    div()
                        .relative()
                        .child(
                            div()
                                .debug_selector(move || {
                                    format!("settings-description-{description}")
                                })
                                .when(status.is_some(), |text| text.invisible())
                                .text_size(SUPPORTING_SIZE)
                                .line_height(SUPPORTING_LINE_HEIGHT)
                                .text_color(cx.theme().muted_foreground)
                                .child(description),
                        )
                        .children(status.map(|status| div().absolute().inset_0().child(status))),
                )
                .children(note),
        )
        .child(div().flex_shrink_0().child(control))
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

fn select_box<D>(selector: &'static str, width: Pixels, select: Select<D>) -> gpui::Div
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    div()
        .debug_selector(move || selector.to_owned())
        .w(width)
        .h(CONTROL_HEIGHT)
        .child(
            // Without the halo, focus and the open state show as the frame's ring-colour border.
            select
                .focus_ring(false)
                .h(CONTROL_HEIGHT)
                .py_0()
                .text_base(),
        )
}

fn switch(selector: &'static str, switch: Switch) -> gpui::Div {
    div()
        .debug_selector(move || selector.to_owned())
        .child(switch)
}

fn button(selector: &'static str, button: Button) -> gpui::Div {
    div()
        .debug_selector(move || selector.to_owned())
        .child(button)
}

fn value(text: &str) -> gpui::Div {
    div().text_base().child(text.to_owned())
}

impl SettingsModal {
    pub(super) fn row(
        &self,
        row: Row,
        settings: &EffectiveSettings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = row.title();
        let description = row.description(SendKey::of(self.sends_with_enter()));
        let locked = self.locked_reason(row);
        let disabled = locked.is_some();
        let locked_note = locked.map(|reason| note(reason, cx));
        let (extra, control) = match row {
            Row::SendWithEnter => (
                None,
                switch(
                    SEND_WITH_ENTER_SELECTOR,
                    Switch::new("settings-send-with-enter")
                        .checked(self.sends_with_enter())
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::Change(SettingChange::SendWithEnter(
                                *checked,
                            )));
                        })),
                )
                .into_any_element(),
            ),
            Row::ShowThinking => (
                None,
                switch(
                    SHOW_THINKING_SELECTOR,
                    Switch::new("settings-show-thinking")
                        .checked(self.shows_thinking())
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::Change(SettingChange::ShowThinking(*checked)));
                        })),
                )
                .into_any_element(),
            ),
            Row::DefaultPersona => {
                let marker = self
                    .default_persona_missing()
                    .then(|| error_marker(DEFAULT_PERSONA_MARKER_SELECTOR, PERSONA_NOT_FOUND, cx));
                let target = self.stored_default_persona().cloned();
                (
                    marker,
                    h_flex()
                        .gap(ROW_TEXT_GAP)
                        .child(select_box(
                            DEFAULT_PERSONA_SELECTOR,
                            SELECT_WIDTH,
                            Select::new(&self.default_persona.select).accessibility_label(title),
                        ))
                        .child(button(
                            DEFAULT_PERSONA_EDIT_SELECTOR,
                            Button::new(DEFAULT_PERSONA_EDIT_SELECTOR)
                                .label("Edit…")
                                .accessibility_label(format!("Edit the {title}"))
                                .disabled(target.is_none())
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    if let Some(id) = &target {
                                        cx.emit(SettingsEvent::EditPersona(id.clone()));
                                    }
                                })),
                        ))
                        .into_any_element(),
                )
            }
            Row::Theme => {
                let select = Select::new(&self.theme.select).accessibility_label(title);
                let (marker, select) = match &self.theme.unavailable {
                    Some(name) => (
                        Some(error_marker(THEME_MARKER_SELECTOR, THEME_NOT_LOADED, cx)),
                        select.placeholder(name.clone()),
                    ),
                    None => (None, select),
                };
                (
                    marker,
                    h_flex()
                        .gap(ROW_TEXT_GAP)
                        .child(select_box(THEME_SELECTOR, SELECT_WIDTH, select))
                        .child(button(
                            THEME_SELECT_EDIT_SELECTOR,
                            Button::new(THEME_SELECT_EDIT_SELECTOR)
                                .label("Edit…")
                                .accessibility_label(format!("Edit the {title}"))
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(SettingsEvent::EditTheme);
                                })),
                        ))
                        .into_any_element(),
                )
            }
            Row::ChatWidth => (
                None,
                select_box(
                    CHAT_WIDTH_SELECTOR,
                    SELECT_WIDTH,
                    Select::new(&self.chat_width_select).accessibility_label(title),
                )
                .into_any_element(),
            ),
            Row::Authentication => (
                locked_note,
                select_box(
                    AUTH_SELECTOR,
                    SELECT_WIDTH,
                    Select::new(&self.auth_select)
                        .disabled(disabled)
                        .accessibility_label(title),
                )
                .into_any_element(),
            ),
            Row::ApiUrl => (
                locked_note,
                self.field_control(Field::ApiUrl, disabled)
                    .into_any_element(),
            ),
            Row::AuthField(field) => (
                locked_note,
                self.field_control(field, disabled).into_any_element(),
            ),
            Row::TlsSkipVerify => (
                locked_note,
                switch(
                    TLS_SELECTOR,
                    Switch::new("settings-tls")
                        .checked(settings.tls_skip_verify.value)
                        .disabled(disabled)
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::Change(SettingChange::TlsSkipVerify(
                                *checked,
                            )));
                        })),
                )
                .into_any_element(),
            ),
            Row::TestConnection => (
                self.test_report(cx),
                button(
                    TEST_CONNECTION_SELECTOR,
                    Button::new("settings-test")
                        .label("Test")
                        .accessibility_label(title)
                        .disabled(self.test == ConnectionTest::Running)
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SettingsEvent::TestConnection);
                        })),
                )
                .into_any_element(),
            ),
            Row::DefaultPreset(kind) => {
                let preset = self.presets.get(kind);
                let warning = preset.unresolved.as_deref().map(|used| {
                    let selector = preset_unresolved_selector(kind);
                    div()
                        .debug_selector(move || selector.to_owned())
                        .text_size(SECONDARY_SIZE)
                        .text_color(cx.theme().danger)
                        .child(unresolved_warning(used))
                        .into_any_element()
                });
                let selector = preset_edit_selector(kind);
                let edit = button(
                    selector,
                    Button::new(selector)
                        .label("Edit…")
                        .accessibility_label(format!("Edit the {title}"))
                        .disabled(preset.locked)
                        .tooltip(if preset.locked {
                            "A locked preset cannot be edited"
                        } else {
                            "Edit in the Library"
                        })
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(SettingsEvent::EditPreset(kind));
                        })),
                );
                (
                    warning,
                    h_flex()
                        .gap(ROW_TEXT_GAP)
                        .child(select_box(
                            preset_select_selector(kind),
                            SELECT_WIDTH,
                            Select::new(&preset.select).accessibility_label(title),
                        ))
                        .child(edit)
                        .into_any_element(),
                )
            }
            Row::ServerTemplateMatch => (
                None,
                select_box(
                    SERVER_TEMPLATE_MATCH_SELECTOR,
                    SELECT_WIDTH,
                    Select::new(&self.template_match_select).accessibility_label(title),
                )
                .into_any_element(),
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
                return line(shown_title, description, None, None, forget, cx)
                    .debug_selector(move || settings_row_selector(row))
                    .into_any_element();
            }
            Row::FilesEnabled => (
                locked_note,
                switch(
                    FILES_ENABLED_SELECTOR,
                    Switch::new("settings-files-enabled")
                        .checked(self.saved.files.enabled)
                        .disabled(disabled)
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::Change(SettingChange::FilesEnabled(*checked)));
                        })),
                )
                .into_any_element(),
            ),
            Row::CondensingEnabled => (
                locked_note,
                switch(
                    CONDENSING_ENABLED_SELECTOR,
                    Switch::new("settings-condensing-enabled")
                        .checked(self.saved.summarization.enabled)
                        .disabled(disabled)
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::Change(SettingChange::CondensingEnabled(
                                *checked,
                            )));
                        })),
                )
                .into_any_element(),
            ),
            Row::Limit(number) => (
                locked_note,
                self.number_control(
                    limit_selector(number),
                    self.limit_input(number),
                    title,
                    disabled,
                )
                .into_any_element(),
            ),
            Row::SummaryApiUrl => (
                locked_note,
                div()
                    .debug_selector(|| SUMMARY_API_URL_SELECTOR.to_owned())
                    .w(FIELD_WIDTH)
                    .child(Styled::h(
                        self.summary_url
                            .element(disabled)
                            .py_0()
                            .text_base()
                            .aria_label(title),
                        CONTROL_HEIGHT,
                    ))
                    .into_any_element(),
            ),
            Row::Prompt(kind) => (
                Some(self.prompt_text_area(kind, title, disabled, locked_note)),
                self.prompt_buttons(kind, disabled, cx).into_any_element(),
            ),
            Row::Passkey => (
                locked_note,
                button(
                    OPEN_PASSKEY_DIALOG_SELECTOR,
                    Button::new("settings-change-passkey")
                        .track_focus(&self.passkey_button_focus)
                        .label("Change passkey")
                        .disabled(disabled)
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SettingsEvent::ChangePasskey);
                        })),
                )
                .into_any_element(),
            ),
            Row::RememberedDevice => (
                None,
                button(
                    FORGET_DEVICE_SELECTOR,
                    Button::new("settings-forget-device")
                        .label("Forget this device")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SettingsEvent::ForgetThisDevice);
                        })),
                )
                .into_any_element(),
            ),
            Row::OsSignIn => (
                self.os_sign_in_notes(locked_note, cx),
                switch(
                    OS_SIGN_IN_SELECTOR,
                    Switch::new("settings-os-sign-in")
                        .checked(self.os_sign_in.gate == Gate::Gated)
                        .disabled(!self.os_sign_in.can_turn(match self.os_sign_in.gate {
                            Gate::Gated => Gate::Ungated,
                            Gate::Ungated => Gate::Gated,
                        }))
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            let gate = if *checked { Gate::Gated } else { Gate::Ungated };
                            cx.emit(SettingsEvent::RequireOsSignIn(gate));
                        })),
                )
                .into_any_element(),
            ),
            Row::BackUpNow => (
                locked_note,
                button(
                    BACK_UP_NOW_SELECTOR,
                    Button::new("settings-back-up-now")
                        .label("Back up")
                        .accessibility_label(title)
                        .disabled(self.backups.actions_blocked())
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SettingsEvent::BackUpNow);
                        })),
                )
                .into_any_element(),
            ),
            Row::Verify => (locked_note, self.verify_control(cx)),
            Row::RebuildIndex => (locked_note, self.rebuild_control(cx)),
            Row::ReplaceDatabase => (
                locked_note,
                button(
                    REPLACE_DATABASE_SELECTOR,
                    Button::new("settings-replace-database")
                        .label("Replace…")
                        .accessibility_label(title)
                        .disabled(self.backups.actions_blocked())
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SettingsEvent::ReplaceDatabase);
                        })),
                )
                .into_any_element(),
            ),
            Row::ExportDatabase => (locked_note, self.database_export_control(cx)),
            Row::BackupPoints => {
                return self
                    .backup_point_list(cx)
                    .debug_selector(move || settings_row_selector(row))
                    .into_any_element();
            }
            Row::BackupsEnabled => (
                locked_note,
                switch(
                    BACKUPS_ENABLED_SELECTOR,
                    Switch::new("settings-backups-enabled")
                        .checked(self.saved.backup.enabled)
                        .disabled(disabled)
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::Change(SettingChange::BackupsEnabled(
                                *checked,
                            )));
                        })),
                )
                .into_any_element(),
            ),
            Row::Retention(number) => (
                locked_note,
                self.retention_control(number, title, disabled)
                    .into_any_element(),
            ),
            Row::Version => (None, value(&self.about.version).into_any_element()),
            Row::UpdateChannel => (None, value(&self.about.channel).into_any_element()),
        };
        // A locked row says why instead, below its description for as long as it is locked.
        let status = match row {
            _ if disabled => None,
            Row::BackUpNow => self.backup_status(),
            Row::Verify => self.verify_status(),
            Row::RebuildIndex => self.rebuild_status(),
            Row::ExportDatabase => self.database_export_status(),
            _ => None,
        }
        .map(|status| status_line(row, status, cx));
        line(title, description, status, extra, control, cx)
            .debug_selector(move || settings_row_selector(row))
            .into_any_element()
    }

    fn field_control(&self, field: Field, read_only: bool) -> gpui::Div {
        let input = self
            .inputs
            .get(field)
            .element(read_only)
            .py_0()
            .text_base()
            .aria_label(field.label());
        div()
            .debug_selector(move || field.selector().to_owned())
            .w(FIELD_WIDTH)
            .child(Styled::h(input, CONTROL_HEIGHT))
    }

    fn retention_control(
        &self,
        number: RetentionNumber,
        title: &'static str,
        read_only: bool,
    ) -> gpui::Div {
        self.number_control(
            retention_selector(number),
            self.retention_input(number),
            title,
            read_only,
        )
    }

    /// A short single-line input for a whole number.
    fn number_control(
        &self,
        selector: &'static str,
        input: &CommitInput,
        title: &'static str,
        read_only: bool,
    ) -> gpui::Div {
        let input = input
            .element(read_only)
            .py_0()
            .text_base()
            .aria_label(title);
        div()
            .debug_selector(move || selector.to_owned())
            .w(NUMBER_WIDTH)
            .child(Styled::h(input, CONTROL_HEIGHT))
    }

    /// The text area of a prompt, with what locks it above it.
    fn prompt_text_area(
        &self,
        kind: PromptKind,
        title: &'static str,
        read_only: bool,
        locked_note: Option<AnyElement>,
    ) -> AnyElement {
        v_flex()
            .gap(ROW_TEXT_GAP)
            .children(locked_note)
            .child(
                div()
                    .debug_selector(move || prompt_selector(kind).to_owned())
                    .w_full()
                    .child(
                        self.prompt_field(kind)
                            .element()
                            .disabled(read_only)
                            .aria_label(title),
                    ),
            )
            .into_any_element()
    }

    /// Expand and Reset to default, which sit beside a prompt's title.
    fn prompt_buttons(
        &self,
        kind: PromptKind,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let expanded = self.prompt_field(kind).is_expanded();
        h_flex()
            .gap(ROW_TEXT_GAP)
            .child(button(
                prompt_expand_selector(kind),
                Button::new(prompt_expand_selector(kind))
                    .label(if expanded { "Collapse" } else { "Expand" })
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_prompt(kind, cx))),
            ))
            .child(button(
                prompt_reset_selector(kind),
                Button::new(prompt_reset_selector(kind))
                    .label("Reset to default")
                    .disabled(disabled)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.reset_prompt(kind, window, cx);
                    })),
            ))
    }

    fn test_report(&self, cx: &App) -> Option<AnyElement> {
        self.test.message().map(|message| {
            div()
                .debug_selector(|| CONNECTION_RESULT_SELECTOR.to_owned())
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().foreground)
                .child(message)
                .into_any_element()
        })
    }
}
