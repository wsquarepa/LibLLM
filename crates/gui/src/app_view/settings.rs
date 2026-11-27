use adamantine_app::probes::{self, ConnectionReport};
use adamantine_app::settings::{self, SettingChange};
use adamantine_core::config::ThemeMode;
use adamantine_protocol::client::ApiClient;
use gpui::{AppContext as _, Context, Entity, Focusable as _, Window};

use super::{AppView, Screen};
use crate::inspector::SamplingEvent;
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::{theme, tokio_bridge};

impl AppView {
    pub fn settings_view(&self) -> Option<&Entity<SettingsView>> {
        self.settings_view.as_ref()
    }

    /// A request client built from the current effective settings; replaced whenever a setting
    /// changes, so the next request uses the new values.
    pub fn client(&self) -> Option<&ApiClient> {
        self.client.as_ref()
    }

    pub fn theme_mode(&self) -> ThemeMode {
        self.settings.theme_mode()
    }

    /// Switches the theme and saves the choice.
    pub fn set_theme_mode(&mut self, mode: ThemeMode, window: &Window, cx: &mut Context<Self>) {
        self.settings.set_theme_mode(mode);
        self.settings.flush();
        theme::apply(mode, window, cx);
    }

    /// The operating system's light/dark preference changed. Only `System` mode follows it.
    pub(super) fn system_appearance_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.settings.theme_mode() == ThemeMode::System {
            theme::apply(ThemeMode::System, window, cx);
        }
    }

    /// Re-reads `config.toml`, rebuilds the request client from the effective settings and shows
    /// them in the settings view and the inspector. A file that no longer parses keeps the
    /// previous settings and says why.
    pub(super) fn refresh_effective_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match settings::load_effective_settings(&self.environment, &self.flags) {
            Ok(effective) => {
                self.client = Some(effective.connection().build_client());
                self.effective = Some(effective);
                self.connect_chat(cx);
                self.publish_settings(window, cx);
            }
            Err(error) => {
                tracing::error!(error = %error, "app_view.settings_load");
                if self.client.is_none() {
                    self.chat
                        .update(cx, |chat, cx| chat.disconnect(error.to_string(), cx));
                }
                self.show_settings_error(error.to_string(), cx);
            }
        }
    }

    fn publish_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(effective) = self.effective.clone() else {
            return;
        };
        self.publish_sampling(window, cx);
        if let Some(view) = self.settings_view.clone() {
            let mode = self.settings.theme_mode();
            view.update(cx, |view, cx| view.show(effective, mode, window, cx));
        }
    }

    fn show_settings_error(&mut self, message: String, cx: &mut Context<Self>) {
        match &self.settings_view {
            Some(view) => view.update(cx, |view, cx| view.fail(message, cx)),
            None => self
                .sidebar
                .update(cx, |sidebar, cx| sidebar.fail(message, cx)),
        }
    }

    fn publish_sampling(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(db) = self.database() else {
            return;
        };
        let outcome = settings::load_default_sampling(db, &self.flags.sampling);
        let editor = self.inspector.read(cx).sampling().clone();
        editor.update(cx, |editor, cx| match outcome {
            Ok(sampling) => editor.show(sampling, window, cx),
            Err(error) => {
                tracing::error!(error = %error, "app_view.sampling_load");
                editor.fail(error.to_string(), cx);
            }
        });
    }

    fn apply_setting(
        &mut self,
        change: SettingChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = settings::write_settings(&self.environment, &self.flags, &[change]);
        if let Some(view) = &self.settings_view {
            view.update(cx, |view, cx| view.clear_error(cx));
        }
        self.refresh_effective_settings(window, cx);
        if let Err(error) = outcome {
            tracing::warn!(error = %error, "app_view.settings_write");
            self.show_settings_error(error.to_string(), cx);
        }
    }

    pub(super) fn sampling_event(
        &mut self,
        event: SamplingEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SamplingEvent::Change(change) = event;
        let Some(db) = self.database() else {
            return;
        };
        let outcome = settings::write_default_sampling(db, &self.flags.sampling, change);
        let editor = self.inspector.read(cx).sampling().clone();
        editor.update(cx, |editor, cx| editor.clear_error(cx));
        self.publish_sampling(window, cx);
        if let Err(error) = outcome {
            tracing::warn!(error = %error, "app_view.sampling_write");
            editor.update(cx, |editor, cx| editor.fail(error.to_string(), cx));
        }
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen, Screen::Main) || self.settings_view.is_some() {
            return;
        }
        if self.effective.is_none() {
            self.refresh_effective_settings(window, cx);
        }
        if self.effective.is_none() {
            return;
        }
        let view = cx.new(|cx| SettingsView::new(window, cx));
        self._settings_subscription = Some(cx.subscribe_in(
            &view,
            window,
            |app, _, event: &SettingsEvent, window, cx| {
                app.settings_event(event.clone(), window, cx);
            },
        ));
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let remembered = self.remember_device;
        view.update(cx, |view, cx| view.set_device_remembered(remembered, cx));
        self.settings_view = Some(view);
        self.publish_settings(window, cx);
        cx.notify();
    }

    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_view = None;
        self._settings_subscription = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn settings_event(
        &mut self,
        event: SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SettingsEvent::Change(change) => {
                self.apply_setting(change, window, cx);
            }
            SettingsEvent::ThemeMode(mode) => {
                self.set_theme_mode(mode, window, cx);
                self.publish_settings(window, cx);
            }
            SettingsEvent::TestConnection => self.test_connection(window, cx),
            SettingsEvent::ForgetThisDevice => self.forget_this_device(window, cx),
            SettingsEvent::Close => self.close_settings(window, cx),
        }
    }

    /// Probes the backend with the saved settings on the tokio runtime and shows the report in
    /// the settings view.
    fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(client), Some(view)) = (self.client.clone(), self.settings_view.clone()) else {
            return;
        };
        view.update(cx, |view, cx| view.begin_connection_test(cx));
        let url = format!("{}/models", client.base_url());
        let work = tokio_bridge::spawn(cx, async move { probes::test_connection(&client).await });
        cx.spawn_in(window, async move |_, cx| {
            let report = work.await.unwrap_or_else(|error| ConnectionReport::Failed {
                url,
                reason: error.to_string(),
            });
            view.update(cx, |view, cx| view.finish_connection_test(report, cx));
        })
        .detach();
    }
}
