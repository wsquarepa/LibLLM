use adamantine_app::probes::{self, ConnectionReport};
use adamantine_app::settings::{self, SettingChange};
use adamantine_core::config::{Config, ThemeMode};
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use gpui::{AppContext as _, Context, Entity, Window, prelude::*, px};
use gpui_component::dialog::DialogEntrance;
use gpui_component::{ActiveTheme as _, WindowExt as _};

use super::passkey_change::NOT_ENCRYPTED_NOTE;
use super::{AppView, Screen};
use crate::library::Leave;
use crate::settings_modal::{About, DIALOG_WIDTH, Section, SettingsEvent, SettingsModal};
use crate::{theme, tokio_bridge};

/// Where the focus goes when Settings closes.
#[derive(Clone, Copy)]
pub(super) enum ReturnFocus {
    /// The sidebar's Settings button, or what is focused now while the sidebar is collapsed.
    Gear,
    /// What is focused now.
    Current,
}

impl AppView {
    /// Settings, while it is open.
    pub fn settings_modal(&self) -> Option<&Entity<SettingsModal>> {
        self.settings_modal.as_ref()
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
    /// them in Settings. A file that no longer parses keeps the previous settings and says
    /// why.
    pub(super) fn refresh_effective_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match adamantine_config::load() {
            Ok(file) => {
                let effective =
                    settings::effective_settings(&file, &self.process.environment, &self.flags);
                let client = effective.connection().build_client();
                self.client = Some(client.clone());
                self.probe_new_connection(effective.connection(), client, cx);
                self.effective = Some(effective);
                self.adopt_chat_settings(file, cx);
                self.connect_chat(cx);
                self.publish_settings(window, cx);
            }
            Err(error) => {
                tracing::error!(error = %error, "app_view.settings_load");
                if self.client.is_none() {
                    self.chat
                        .update(cx, |chat, cx| chat.disconnect(error_chain(&error), cx));
                }
                self.show_settings_error(error_chain(&error), cx);
            }
        }
    }

    /// Takes from `file` what Settings can change about chatting: how the composer sends,
    /// whether reasoning starts expanded, and the default presets, which shape the next prompt
    /// and how replies are shown. The `[backup]` settings come along, for Settings to show.
    fn adopt_chat_settings(&mut self, file: Config, cx: &mut Context<Self>) {
        let send_with_enter = file.composer.send_with_enter;
        let show_thinking = file.messages.show_thinking;
        self.chat.update(cx, |chat, cx| {
            chat.set_send_with_enter(send_with_enter, cx);
            chat.set_show_thinking(show_thinking, cx);
        });
        self.chat_config.composer = file.composer;
        self.chat_config.messages = file.messages;
        self.chat_config.backup = file.backup;
        let reasoning_changed = self.chat_config.reasoning_preset != file.reasoning_preset;
        self.chat_config.instruct_preset = file.instruct_preset;
        self.chat_config.template_preset = file.template_preset;
        self.chat_config.reasoning_preset = file.reasoning_preset;
        if reasoning_changed {
            self.load_display(cx);
        }
    }

    fn publish_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(effective) = self.effective.clone() else {
            return;
        };
        let Some(modal) = self.settings_modal.clone() else {
            return;
        };
        let mode = self.settings.theme_mode();
        let config = &self.chat_config;
        modal.update(cx, |modal, cx| {
            modal.show(effective, mode, config, window, cx);
        });
        self.publish_presets(&modal, window, cx);
        self.publish_security(cx);
    }

    pub(super) fn publish_presets(
        &self,
        modal: &Entity<SettingsModal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(library) = &self.session.presets else {
            return;
        };
        modal.update(cx, |modal, cx| match library {
            Ok(library) => modal.show_presets(library, &self.chat_config, window, cx),
            Err(error) => {
                tracing::error!(error = %error, "app_view.settings_presets");
                modal.fail(error.clone(), cx);
            }
        });
    }

    /// Shows the open Settings whether there is a passkey to change and a device to forget.
    pub(super) fn publish_security(&mut self, cx: &mut Context<Self>) {
        let remembered = self.remember_device;
        let passkey_locked = self.keys().is_none().then_some(NOT_ENCRYPTED_NOTE);
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| {
                modal.show_security(remembered, passkey_locked, cx);
            });
        }
        cx.notify();
    }

    fn show_settings_error(&mut self, message: String, cx: &mut Context<Self>) {
        match &self.settings_modal {
            Some(modal) => modal.update(cx, |modal, cx| modal.fail(message, cx)),
            None => self
                .sidebar
                .update(cx, |sidebar, cx| sidebar.fail(message, cx)),
        }
    }

    fn apply_setting(
        &mut self,
        change: SettingChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = settings::write_settings(&self.process.environment, &self.flags, &[change]);
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.clear_error(cx));
        }
        self.refresh_effective_settings(window, cx);
        if let Err(error) = outcome {
            tracing::warn!(error = %error, "app_view.settings_write");
            self.show_settings_error(error_chain(&error), cx);
        }
    }

    /// Opens Settings at `section` over the main screen, replacing any other dialog. While it
    /// is open already, only the section changes.
    pub(super) fn open_settings(
        &mut self,
        section: Section,
        return_focus: ReturnFocus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.screen, Screen::Main) {
            return;
        }
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.select_section(section, window, cx));
            return;
        }
        // A passkey change running in its own dialog has to finish there.
        let changing_passkey = self.passkey_dialog.as_ref();
        if changing_passkey.is_some_and(|form| form.read(cx).is_busy()) {
            return;
        }
        if self.effective.is_none() {
            self.refresh_effective_settings(window, cx);
        }
        if self.effective.is_none() {
            return;
        }
        // A Library draft that changed comes first, as when the window closes: the
        // unsaved-changes guard asks about it and then asks for Settings again.
        if let Some(library) = self.library.clone()
            && library.read(cx).has_unsaved_draft(cx)
        {
            library.update(cx, |library, cx| {
                library.request_leave(Leave::OpenSettings(section), window, cx);
            });
            return;
        }
        if window.has_active_dialog(cx) {
            self.close_every_dialog(window, cx);
        }
        if matches!(return_focus, ReturnFocus::Gear) && !self.sidebar_collapsed() {
            // The dialog hands the focus back to whatever holds it as it opens.
            let gear = self.sidebar.read(cx).settings_button_focus().clone();
            window.focus(&gear, cx);
        }

        let about = About {
            version: self.update_check.version.clone(),
            channel: self.update_check.channel.clone(),
        };
        let operations = self.data_operations.clone();
        let modal = cx.new(|cx| SettingsModal::new(about, operations, window, cx));
        self._settings_subscription = Some(cx.subscribe_in(
            &modal,
            window,
            |app, _, event: &SettingsEvent, window, cx| {
                app.settings_event(event.clone(), window, cx);
            },
        ));
        let content = modal.clone();
        let this = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let content = content.clone();
            let changing = content.clone();
            let closed = this.clone();
            dialog
                .w(DIALOG_WIDTH)
                .p(px(0.))
                .bg(cx.theme().popover)
                .centered()
                .entrance(DialogEntrance::None)
                .overlay_closable(false)
                .close_button(false)
                // Enter activates the focused control and never closes Settings.
                .on_ok(|_, _, _| false)
                .content(move |body, _, _| body.child(content.clone()))
                .on_cancel(move |_, _, cx| !changing.read(cx).is_changing_passkey(cx))
                .on_close(move |_, window, cx| {
                    closed
                        .update(cx, |view, cx| view.settings_closed(window, cx))
                        .ok();
                })
        });
        window.focus(&modal.read(cx).search_focus(cx), cx);
        modal.update(cx, |modal, cx| modal.select_section(section, window, cx));
        self.settings_modal = Some(modal);
        self.publish_settings(window, cx);
        self.publish_backup_index(cx);
        self.load_backup_points(cx);
        self.show_row_operation(cx);
        cx.notify();
    }

    /// Closing the dialog must not lose what was typed into a field and not yet committed.
    fn settings_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.settings_modal.take() else {
            return;
        };
        self._settings_subscription = None;
        self.forget_passkey_form();
        for change in modal.read(cx).uncommitted_changes(cx) {
            self.apply_setting(change, window, cx);
        }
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
            SettingsEvent::ChangePasskey => self.open_passkey_dialog(window, cx),
            SettingsEvent::ForgetThisDevice => self.forget_this_device(window, cx),
            SettingsEvent::BackUpNow => self.back_up_now(window, cx),
            SettingsEvent::Verify(scope) => self.verify_backups(scope, window, cx),
            SettingsEvent::RebuildIndex => self.rebuild_index(window, cx),
            SettingsEvent::ReplaceDatabase => self.choose_replacement_database(window, cx),
            SettingsEvent::Restore(point) => self.open_restore_dialog(point, window, cx),
            SettingsEvent::CheckWithPasskey(point_id) => {
                self.open_chain_passkey_dialog(point_id, window, cx);
            }
        }
    }

    /// Probes the backend with the saved settings on the tokio runtime and shows the report in
    /// Settings.
    fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(client), Some(modal)) = (self.client.clone(), self.settings_modal.clone()) else {
            return;
        };
        modal.update(cx, |modal, cx| modal.begin_connection_test(cx));
        let url = format!("{}/models", client.base_url());
        let work = tokio_bridge::spawn(cx, async move { probes::test_connection(&client).await });
        cx.spawn_in(window, async move |_, cx| {
            let report = work.await.unwrap_or_else(|error| ConnectionReport::Failed {
                url,
                reason: error_chain(&error),
            });
            modal.update(cx, |modal, cx| modal.finish_connection_test(report, cx));
        })
        .detach();
    }
}
