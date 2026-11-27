//! How each row of Settings is drawn: its title, the control, and what the user needs to know
//! about it. A row whose value is overridden has its control locked and says what overrides it.

use adamantine_app::presets::PresetKind;
use adamantine_app::settings::{EffectiveSettings, SettingChange};
use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement, Pixels,
    SharedString, Styled, div, px,
};
use gpui_component::button::Button;
use gpui_component::select::Select;
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};

use super::{
    AUTH_SELECTOR, CONNECTION_RESULT_SELECTOR, ConnectionTest, FORGET_DEVICE_SELECTOR, Field,
    OPEN_PASSKEY_DIALOG_SELECTOR, Row, SEND_WITH_ENTER_SELECTOR, SHOW_THINKING_SELECTOR,
    SettingsEvent, SettingsModal, TEST_CONNECTION_SELECTOR, THEME_SELECTOR, TLS_SELECTOR,
    preset_select_selector, settings_row_selector,
};
use crate::form::field_row;

const SELECT_WIDTH: Pixels = px(200.);
const ENTER_SENDS_NOTE: &str = "Shift+Enter adds a new line.";
const SHIFT_ENTER_SENDS_NOTE: &str = "Shift+Enter sends, and Enter adds a new line.";
const PASSKEY_NOTE: &str = "The passkey encrypts this data directory.";
const REMEMBERED_DEVICE_NOTE: &str =
    "The passkey is not needed to unlock here. Forgetting asks for it again next time.";

/// A title with an optional note under it, and the control beside them.
fn line(title: &'static str, note: Option<AnyElement>, control: impl IntoElement) -> gpui::Div {
    h_flex()
        .w_full()
        .justify_between()
        .gap_4()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().text_sm().font_medium().child(title))
                .children(note),
        )
        .child(div().flex_shrink_0().child(control))
}

fn note(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
        .into_any_element()
}

fn select_box(selector: &'static str, select: impl IntoElement) -> gpui::Div {
    div()
        .debug_selector(move || selector.to_owned())
        .w(SELECT_WIDTH)
        .child(select)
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

impl SettingsModal {
    pub(super) fn row(
        &self,
        row: Row,
        settings: &EffectiveSettings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = row.title();
        let locked = self.locked_reason(row);
        let disabled = locked.is_some();
        let locked_note = locked.clone().map(|reason| note(reason, cx));
        let content = match row {
            Row::SendWithEnter => {
                let explanation = if self.send_with_enter {
                    ENTER_SENDS_NOTE
                } else {
                    SHIFT_ENTER_SENDS_NOTE
                };
                line(
                    title,
                    Some(note(explanation, cx)),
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
                    ),
                )
            }
            Row::ShowThinking => line(
                title,
                None,
                switch(
                    SHOW_THINKING_SELECTOR,
                    Switch::new("settings-show-thinking")
                        .checked(self.show_thinking)
                        .accessibility_label(title)
                        .on_click(cx.listener(|_, checked: &bool, _, cx| {
                            cx.emit(SettingsEvent::Change(SettingChange::ShowThinking(*checked)));
                        })),
                ),
            ),
            Row::Theme => line(
                title,
                None,
                select_box(
                    THEME_SELECTOR,
                    Select::new(&self.theme_select).accessibility_label(title),
                ),
            ),
            Row::Authentication => line(
                title,
                locked_note,
                select_box(
                    AUTH_SELECTOR,
                    Select::new(&self.auth_select)
                        .disabled(disabled)
                        .accessibility_label(title),
                ),
            ),
            Row::ApiUrl => self.field_line(Field::ApiUrl, locked, cx),
            Row::AuthField(field) => self.field_line(field, locked, cx),
            Row::TlsSkipVerify => line(
                title,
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
                ),
            ),
            Row::TestConnection => self.test_line(cx),
            Row::DefaultPreset(kind) => self.preset_line(kind),
            Row::Passkey => line(
                title,
                Some(note(locked.unwrap_or_else(|| PASSKEY_NOTE.to_owned()), cx)),
                button(
                    OPEN_PASSKEY_DIALOG_SELECTOR,
                    Button::new("settings-change-passkey")
                        .track_focus(&self.passkey_button_focus)
                        .label("Change passkey")
                        .disabled(disabled)
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SettingsEvent::ChangePasskey);
                        })),
                ),
            ),
            Row::RememberedDevice => line(
                title,
                Some(note(REMEMBERED_DEVICE_NOTE, cx)),
                button(
                    FORGET_DEVICE_SELECTOR,
                    Button::new("settings-forget-device")
                        .label("Forget this device")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(SettingsEvent::ForgetThisDevice);
                        })),
                ),
            ),
            Row::Version => line(
                title,
                None,
                div().text_sm().child(self.about.version.clone()),
            ),
            Row::UpdateChannel => line(
                title,
                None,
                div().text_sm().child(self.about.channel.clone()),
            ),
        };
        content
            .debug_selector(move || settings_row_selector(row))
            .into_any_element()
    }

    fn field_line(&self, field: Field, locked: Option<String>, cx: &App) -> gpui::Div {
        v_flex().w_full().child(field_row(
            field.label(),
            field.selector(),
            self.inputs.get(field),
            locked.map(SharedString::from),
            cx,
        ))
    }

    fn test_line(&self, cx: &mut Context<Self>) -> gpui::Div {
        let report = self.test.message().map(|message| {
            div()
                .debug_selector(|| CONNECTION_RESULT_SELECTOR.to_owned())
                .text_xs()
                .child(message)
                .into_any_element()
        });
        line(
            Row::TestConnection.title(),
            report,
            button(
                TEST_CONNECTION_SELECTOR,
                Button::new("settings-test")
                    .label("Test")
                    .accessibility_label(Row::TestConnection.title())
                    .disabled(self.test == ConnectionTest::Running)
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(SettingsEvent::TestConnection);
                    })),
            ),
        )
    }

    fn preset_line(&self, kind: PresetKind) -> gpui::Div {
        let title = Row::DefaultPreset(kind).title();
        line(
            title,
            None,
            select_box(
                preset_select_selector(kind),
                Select::new(&self.presets.get(kind).select).accessibility_label(title),
            ),
        )
    }
}
