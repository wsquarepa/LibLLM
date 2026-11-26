//! The settings view: the API URL, authentication, TLS and theme.
//!
//! The view owns its inputs and what it displays and reports what the user asked for as a
//! [`SettingsEvent`]. [`AppView`](crate::app_view::AppView) writes the change, rebuilds the
//! client from the new effective settings and calls [`SettingsView::show`] with the result, so
//! what the inputs hold is always what was saved. Values forced by the environment or a flag are
//! shown read-only with their source.

use adamantine_app::probes::ConnectionReport;
use adamantine_app::settings::{EffectiveSettings, SettingChange, Source, Sourced};
use adamantine_core::config::{AuthKind, ThemeMode};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement as _, Styled, Window, actions,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariant};
use gpui_component::checkbox::Checkbox;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Selectable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};

use crate::form::{CommitInput, field_row};
use crate::keyboard::SETTINGS_CONTEXT;
use crate::theme;

actions!(adamantine_settings, [CloseSettings]);

pub const SETTINGS_SELECTOR: &str = "settings-view";
pub const CLOSE_SELECTOR: &str = "settings-close";
pub const TEST_CONNECTION_SELECTOR: &str = "settings-test-connection";
pub const CONNECTION_RESULT_SELECTOR: &str = "settings-connection-result";
pub const SWITCH_AUTH_DIALOG_SELECTOR: &str = "settings-switch-auth-dialog";
pub const TLS_SELECTOR: &str = "settings-tls-skip-verify";
pub const FORGET_DEVICE_SELECTOR: &str = "settings-forget-device";

const AUTH_KINDS: [AuthKind; 5] = [
    AuthKind::None,
    AuthKind::Basic,
    AuthKind::Bearer,
    AuthKind::Header,
    AuthKind::Query,
];
const THEME_MODES: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];
const CONTENT_WIDTH: gpui::Pixels = px(560.);

pub fn auth_mode_selector(kind: AuthKind) -> &'static str {
    match kind {
        AuthKind::None => "settings-auth-none",
        AuthKind::Basic => "settings-auth-basic",
        AuthKind::Bearer => "settings-auth-bearer",
        AuthKind::Header => "settings-auth-header",
        AuthKind::Query => "settings-auth-query",
    }
}

pub fn theme_mode_selector(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "settings-theme-system",
        ThemeMode::Light => "settings-theme-light",
        ThemeMode::Dark => "settings-theme-dark",
    }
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

/// A text setting the view edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    ApiUrl,
    BasicUsername,
    BasicPassword,
    BearerToken,
    HeaderName,
    HeaderValue,
    QueryName,
    QueryValue,
}

impl Field {
    /// The fields of the authentication section, in display order.
    pub const AUTH: [Field; 7] = [
        Field::BasicUsername,
        Field::BasicPassword,
        Field::BearerToken,
        Field::HeaderName,
        Field::HeaderValue,
        Field::QueryName,
        Field::QueryValue,
    ];

    const ALL: [Field; 8] = [
        Field::ApiUrl,
        Field::BasicUsername,
        Field::BasicPassword,
        Field::BearerToken,
        Field::HeaderName,
        Field::HeaderValue,
        Field::QueryName,
        Field::QueryValue,
    ];

    pub fn selector(self) -> &'static str {
        match self {
            Field::ApiUrl => "settings-api-url",
            Field::BasicUsername => "settings-basic-username",
            Field::BasicPassword => "settings-basic-password",
            Field::BearerToken => "settings-bearer-token",
            Field::HeaderName => "settings-header-name",
            Field::HeaderValue => "settings-header-value",
            Field::QueryName => "settings-query-name",
            Field::QueryValue => "settings-query-value",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Field::ApiUrl => "API URL",
            Field::BasicUsername => "Username",
            Field::BasicPassword => "Password",
            Field::BearerToken => "Token",
            Field::HeaderName => "Header name",
            Field::HeaderValue => "Header value",
            Field::QueryName => "Parameter name",
            Field::QueryValue => "Parameter value",
        }
    }

    fn is_secret(self) -> bool {
        matches!(
            self,
            Field::BasicPassword | Field::BearerToken | Field::HeaderValue | Field::QueryValue
        )
    }

    fn setting(self, settings: &EffectiveSettings) -> &Sourced<String> {
        match self {
            Field::ApiUrl => &settings.api_url,
            Field::BasicUsername => &settings.auth.basic_username,
            Field::BasicPassword => &settings.auth.basic_password,
            Field::BearerToken => &settings.auth.bearer_token,
            Field::HeaderName => &settings.auth.header_name,
            Field::HeaderValue => &settings.auth.header_value,
            Field::QueryName => &settings.auth.query_name,
            Field::QueryValue => &settings.auth.query_value,
        }
    }

    fn change(self, text: String) -> SettingChange {
        match self {
            Field::ApiUrl => SettingChange::ApiUrl(text),
            Field::BasicUsername => SettingChange::BasicUsername(text),
            Field::BasicPassword => SettingChange::BasicPassword(text),
            Field::BearerToken => SettingChange::BearerToken(text),
            Field::HeaderName => SettingChange::HeaderName(text),
            Field::HeaderValue => SettingChange::HeaderValue(text),
            Field::QueryName => SettingChange::QueryName(text),
            Field::QueryValue => SettingChange::QueryValue(text),
        }
    }

    fn belongs_to(self, kind: AuthKind) -> bool {
        matches!(
            (kind, self),
            (AuthKind::Basic, Field::BasicUsername | Field::BasicPassword)
                | (AuthKind::Bearer, Field::BearerToken)
                | (AuthKind::Header, Field::HeaderName | Field::HeaderValue)
                | (AuthKind::Query, Field::QueryName | Field::QueryValue)
        )
    }
}

/// What a field currently shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldView {
    pub value: String,
    /// Why the field cannot be edited, such as "Set by ADAMANTINE_API_URL".
    pub locked_by: Option<String>,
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
    /// The line shown under the button, or `None` before a test has run.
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

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsEvent {
    Change(SettingChange),
    ThemeMode(ThemeMode),
    TestConnection,
    ForgetThisDevice,
    Close,
}

struct Inputs {
    api_url: CommitInput,
    basic_username: CommitInput,
    basic_password: CommitInput,
    bearer_token: CommitInput,
    header_name: CommitInput,
    header_value: CommitInput,
    query_name: CommitInput,
    query_value: CommitInput,
}

impl Inputs {
    fn get(&self, field: Field) -> &CommitInput {
        match field {
            Field::ApiUrl => &self.api_url,
            Field::BasicUsername => &self.basic_username,
            Field::BasicPassword => &self.basic_password,
            Field::BearerToken => &self.bearer_token,
            Field::HeaderName => &self.header_name,
            Field::HeaderValue => &self.header_value,
            Field::QueryName => &self.query_name,
            Field::QueryValue => &self.query_value,
        }
    }
}

pub struct SettingsView {
    inputs: Inputs,
    effective: Option<EffectiveSettings>,
    theme_mode: ThemeMode,
    error: Option<SharedString>,
    test: ConnectionTest,
    pending_auth_switch: Option<String>,
    device_remembered: bool,
    focus_handle: FocusHandle,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |field: Field, window: &mut Window, cx: &mut Context<Self>| {
            CommitInput::new(field.is_secret(), window, cx, move |view, text, _, cx| {
                view.commit(field, text, cx);
            })
        };
        let inputs = Inputs {
            api_url: input(Field::ApiUrl, window, cx),
            basic_username: input(Field::BasicUsername, window, cx),
            basic_password: input(Field::BasicPassword, window, cx),
            bearer_token: input(Field::BearerToken, window, cx),
            header_name: input(Field::HeaderName, window, cx),
            header_value: input(Field::HeaderValue, window, cx),
            query_name: input(Field::QueryName, window, cx),
            query_value: input(Field::QueryValue, window, cx),
        };
        Self {
            inputs,
            effective: None,
            theme_mode: ThemeMode::default(),
            error: None,
            test: ConnectionTest::Idle,
            pending_auth_switch: None,
            device_remembered: false,
            focus_handle: cx.focus_handle(),
        }
    }

    /// Whether the open directory has a remembered device, which is when "Forget this device" is
    /// offered.
    pub fn set_device_remembered(&mut self, remembered: bool, cx: &mut Context<Self>) {
        self.device_remembered = remembered;
        cx.notify();
    }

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
            locked_by: self
                .effective
                .as_ref()
                .and_then(|settings| field.setting(settings).source.describe()),
        }
    }

    /// Replaces what the view displays with the saved settings, discarding unsaved text.
    pub fn show(
        &mut self,
        settings: EffectiveSettings,
        theme_mode: ThemeMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for field in Field::ALL {
            let value = &field.setting(&settings).value;
            self.inputs.get(field).set_text(value, window, cx);
        }
        self.effective = Some(settings);
        self.theme_mode = theme_mode;
        cx.notify();
    }

    /// Shows why the last change was refused.
    pub fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    pub fn clear_error(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    pub fn begin_connection_test(&mut self, cx: &mut Context<Self>) {
        self.test = ConnectionTest::Running;
        cx.notify();
    }

    pub fn finish_connection_test(&mut self, report: ConnectionReport, cx: &mut Context<Self>) {
        self.test = ConnectionTest::Done(report);
        cx.notify();
    }

    /// Emits a change when `text` differs from the saved value of an editable field.
    fn commit(&mut self, field: Field, text: String, cx: &mut Context<Self>) {
        let Some(settings) = &self.effective else {
            return;
        };
        let current = field.setting(settings);
        if current.source != Source::File || current.value == text {
            return;
        }
        cx.emit(SettingsEvent::Change(field.change(text)));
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
            self.emit_change(SettingChange::AuthKind(kind), cx);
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
                        .update(cx, |view, cx| {
                            view.emit_change(SettingChange::AuthKind(kind), cx);
                        })
                        .ok();
                    true
                })
                .on_close(move |_, _, cx| {
                    closed
                        .update(cx, |view, cx| {
                            view.pending_auth_switch = None;
                            cx.notify();
                        })
                        .ok();
                })
        });
        cx.notify();
    }

    fn emit_change(&mut self, change: SettingChange, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::Change(change));
    }

    fn render_auth_modes(&self, settings: &EffectiveSettings, cx: &mut Context<Self>) -> gpui::Div {
        let locked = !settings.auth.kind.source.is_file();
        let buttons = AUTH_KINDS.map(|kind| {
            div()
                .debug_selector(|| auth_mode_selector(kind).to_owned())
                .child(
                    Button::new(auth_mode_selector(kind))
                        .label(auth_label(kind))
                        .selected(settings.auth.kind.value == kind)
                        .disabled(locked)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.choose_auth_mode(kind, window, cx);
                        })),
                )
        });
        section("Authentication", settings.auth.kind.source.describe(), cx)
            .child(h_flex().gap_1().children(buttons))
    }

    fn render_theme_modes(&self, cx: &mut Context<Self>) -> gpui::Div {
        let buttons = THEME_MODES.map(|mode| {
            div()
                .debug_selector(|| theme_mode_selector(mode).to_owned())
                .child(
                    Button::new(theme_mode_selector(mode))
                        .label(theme_label(mode))
                        .selected(self.theme_mode == mode)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(SettingsEvent::ThemeMode(mode));
                        })),
                )
        });
        section("Theme", None, cx).child(h_flex().gap_1().children(buttons))
    }

    fn render_field(&self, field: Field, settings: &EffectiveSettings, cx: &App) -> gpui::Div {
        let reason = field.setting(settings).source.describe();
        field_row(
            field.label(),
            field.selector(),
            self.inputs.get(field),
            reason.map(SharedString::from),
            cx,
        )
    }
}

fn section(title: &'static str, locked_by: Option<String>, cx: &App) -> gpui::Div {
    let heading = div().text_lg().font_semibold().child(title);
    let section = v_flex().gap_2().child(heading);
    match locked_by {
        Some(reason) => section.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(reason),
        ),
        None => section,
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = v_flex()
            .debug_selector(|| SETTINGS_SELECTOR.to_owned())
            .id("settings-view")
            .role(gpui::Role::Form)
            .aria_label("Settings")
            .key_context(SETTINGS_CONTEXT)
            .track_focus(&self.focus_handle)
            .map(|element| theme::focus_ring(element, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|_, _: &CloseSettings, _, cx| cx.emit(SettingsEvent::Close)))
            .size_full()
            .overflow_y_scroll()
            .items_center()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground);
        let Some(settings) = self.effective.clone() else {
            return page;
        };

        let connection = section("Connection", None, cx)
            .child(self.render_field(Field::ApiUrl, &settings, cx))
            .child(
                div()
                    .child(
                        Checkbox::new("tls-skip-verify")
                            .label("Skip TLS certificate verification")
                            .checked(settings.tls_skip_verify.value)
                            .disabled(!settings.tls_skip_verify.source.is_file())
                            .on_click(cx.listener(|view, checked: &bool, _, cx| {
                                view.emit_change(SettingChange::TlsSkipVerify(*checked), cx);
                            })),
                    )
                    .debug_selector(|| TLS_SELECTOR.to_owned()),
            );
        let connection = match settings.tls_skip_verify.source.describe() {
            Some(reason) => connection.child(div().text_xs().child(reason)),
            None => connection,
        };

        let kind = settings.auth.kind.value;
        let auth = Field::AUTH
            .into_iter()
            .filter(|field| field.belongs_to(kind))
            .fold(self.render_auth_modes(&settings, cx), |auth, field| {
                auth.child(self.render_field(field, &settings, cx))
            });

        let test = v_flex()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| TEST_CONNECTION_SELECTOR.to_owned())
                    .child(
                        Button::new("test-connection")
                            .label("Test connection")
                            .disabled(self.test == ConnectionTest::Running)
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(SettingsEvent::TestConnection);
                            })),
                    ),
            )
            .children(self.test.message().map(|message| {
                div()
                    .debug_selector(|| CONNECTION_RESULT_SELECTOR.to_owned())
                    .child(message)
            }));

        let device = self.device_remembered.then(|| {
            section("This device", None, cx)
                .child(div().text_xs().child(
                    "The passkey is not needed to unlock here. Forgetting asks for it again next time.",
                ))
                .child(
                    div()
                        .debug_selector(|| FORGET_DEVICE_SELECTOR.to_owned())
                        .child(
                            Button::new("forget-device")
                                .label("Forget this device")
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(SettingsEvent::ForgetThisDevice);
                                })),
                        ),
                )
        });

        let errors = self
            .error
            .clone()
            .map(|message| div().text_color(cx.theme().danger).child(message));

        page.child(
            v_flex()
                .w(CONTENT_WIDTH)
                .max_w_full()
                .p_4()
                .gap_6()
                .child(
                    h_flex()
                        .justify_between()
                        .child(div().text_xl().font_semibold().child("Settings"))
                        .child(
                            div().debug_selector(|| CLOSE_SELECTOR.to_owned()).child(
                                Button::new("settings-close")
                                    .label("Done")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(SettingsEvent::Close);
                                    })),
                            ),
                        ),
                )
                .children(errors)
                .child(connection)
                .child(auth)
                .child(test)
                .child(self.render_theme_modes(cx))
                .children(device),
        )
    }
}
