//! How each row of Settings is drawn: its title, the control, and what the user needs to know
//! about it. A row whose value is overridden has its control locked and says what overrides it.

use adamantine_app::settings::{EffectiveSettings, RetentionNumber, SettingChange};
use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement, Pixels,
    SharedString, Styled, div, px,
};
use gpui_component::button::Button;
use gpui_component::searchable_list::{SearchableListDelegate, SearchableListItem};
use gpui_component::select::Select;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, FocusableExt as _, StyledExt as _, h_flex, v_flex,
};

use super::catalog::SendKey;
use super::{
    AUTH_SELECTOR, BACK_UP_NOW_SELECTOR, BACKUPS_ENABLED_SELECTOR, CONNECTION_RESULT_SELECTOR,
    ConnectionTest, FORGET_DEVICE_SELECTOR, Field, OPEN_PASSKEY_DIALOG_SELECTOR,
    OS_SIGN_IN_PROBLEM_SELECTOR, OS_SIGN_IN_SELECTOR, REPLACE_DATABASE_SELECTOR, Row,
    SEND_WITH_ENTER_SELECTOR, SHOW_THINKING_SELECTOR, SettingsEvent, SettingsModal,
    TEST_CONNECTION_SELECTOR, THEME_SELECTOR, TLS_SELECTOR, preset_select_selector,
    retention_selector, settings_row_selector,
};
use crate::theme::type_scale::{
    BASE_LINE_HEIGHT, SECONDARY_SIZE, SUPPORTING_LINE_HEIGHT, SUPPORTING_SIZE,
};

const THEME_SELECT_WIDTH: Pixels = px(140.);
/// Wide enough for the longest authentication mode and for typical preset names.
const SELECT_WIDTH: Pixels = px(200.);
const FIELD_WIDTH: Pixels = px(240.);
const NUMBER_WIDTH: Pixels = px(96.);
pub(super) const CONTROL_HEIGHT: Pixels = px(32.);
const ROW_GAP: Pixels = px(16.);
const ROW_PADDING_Y: Pixels = px(10.);
const ROW_DIVIDER: Pixels = px(1.);
const ROW_TEXT_GAP: Pixels = px(2.);

/// A title over its description and any notes, with the control at the right and a divider
/// below.
fn line(
    title: &'static str,
    description: &'static str,
    note: Option<AnyElement>,
    control: impl IntoElement,
    cx: &App,
) -> gpui::Div {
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
                        .debug_selector(move || format!("settings-title-{title}"))
                        .text_base()
                        .line_height(BASE_LINE_HEIGHT)
                        .font_medium()
                        .child(title),
                )
                .child(
                    div()
                        .debug_selector(move || format!("settings-description-{description}"))
                        .text_size(SUPPORTING_SIZE)
                        .line_height(SUPPORTING_LINE_HEIGHT)
                        .text_color(cx.theme().muted_foreground)
                        .child(description),
                )
                .children(note),
        )
        .child(div().flex_shrink_0().child(control))
}

fn note(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .text_size(SECONDARY_SIZE)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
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
        let description = row.description(SendKey::of(self.send_with_enter));
        let locked = self.locked_reason(row);
        let disabled = locked.is_some();
        let locked_note = locked.map(|reason| note(reason, cx));
        let (extra, control) = match row {
            Row::SendWithEnter => (
                None,
                switch(
                    SEND_WITH_ENTER_SELECTOR,
                    Switch::new("settings-send-with-enter")
                        .checked(self.send_with_enter)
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
                        .checked(self.show_thinking)
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::Change(SettingChange::ShowThinking(*checked)));
                        })),
                )
                .into_any_element(),
            ),
            Row::Theme => (
                None,
                select_box(
                    THEME_SELECTOR,
                    THEME_SELECT_WIDTH,
                    Select::new(&self.theme_select).accessibility_label(title),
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
            Row::DefaultPreset(kind) => (
                None,
                select_box(
                    preset_select_selector(kind),
                    SELECT_WIDTH,
                    Select::new(&self.presets.get(kind).select).accessibility_label(title),
                )
                .into_any_element(),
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
                locked_note.or_else(|| self.os_sign_in_problem(cx)),
                switch(
                    OS_SIGN_IN_SELECTOR,
                    Switch::new("settings-os-sign-in")
                        .checked(self.os_sign_in.required)
                        .disabled(!self.os_sign_in.can_turn(!self.os_sign_in.required))
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::RequireOsSignIn(*checked));
                        })),
                )
                .into_any_element(),
            ),
            Row::BackUpNow => (
                locked_note.or_else(|| self.backup_note_element(cx)),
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
            Row::Verify => (
                locked_note.or_else(|| self.verify_note(cx)),
                self.verify_control(cx),
            ),
            Row::RebuildIndex => (
                locked_note.or_else(|| self.rebuild_note(cx)),
                self.rebuild_control(cx),
            ),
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
                        .checked(self.backup.enabled)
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
        line(title, description, extra, control, cx)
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
        let input = self
            .retention_input(number)
            .element(read_only)
            .py_0()
            .text_base()
            .aria_label(title);
        div()
            .debug_selector(move || retention_selector(number).to_owned())
            .w(NUMBER_WIDTH)
            .child(Styled::h(input, CONTROL_HEIGHT))
    }

    /// Why the last change to OS sign-in was not made (ADR-0012 channel 1).
    fn os_sign_in_problem(&self, cx: &App) -> Option<AnyElement> {
        self.os_sign_in.problem.clone().map(|problem| {
            div()
                .debug_selector(|| OS_SIGN_IN_PROBLEM_SELECTOR.to_owned())
                .text_size(SECONDARY_SIZE)
                .text_color(cx.theme().danger)
                .child(problem)
                .into_any_element()
        })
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
