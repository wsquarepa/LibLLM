use std::path::PathBuf;
use std::sync::Arc;

use adamantine_app::probes::{self, ConnectionReport};
use adamantine_app::settings::{self, SettingChange, SettingsWriteError};
use adamantine_config::ConfigError;
use adamantine_core::config::{Config, ThemeChoice, WindowConfig};
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use adamantine_storage::db::Database;
use anyhow::anyhow;
use gpui::{App, AppContext as _, Context, Entity, Window, prelude::*};
use gpui_component::{ActiveTheme as _, WindowExt as _};

use super::library::{CardStart, LibraryStart};
use super::passkey_change::NOT_ENCRYPTED_NOTE;
use super::work::{DATABASE_CLOSED, EveryTime, Read};
use super::{AppView, Modal, Screen, feedback};
use crate::chat_view::ChatView;
use crate::dialog_controls::modal_frame;
use crate::library::{Arrival, Leave};
use crate::settings_modal::{About, DIALOG_MINIMUM_SIZE, Section, SettingsEvent, SettingsModal};
use crate::{theme, tokio_bridge};

/// Takes from `config` how the composer sends, whether files can be attached, how wide the
/// messages are and whether reasoning starts expanded. The next prompt is shaped by the file as
/// each turn reads it.
pub(super) fn show_chat_settings(chat: &mut ChatView, config: &Config, cx: &mut Context<ChatView>) {
    chat.set_send_with_enter(config.composer.send_with_enter, cx);
    chat.set_chat_width(config.appearance.chat_width, cx);
    chat.set_show_thinking(config.messages.show_thinking, cx);
    chat.set_files_settings(config.files.clone(), cx);
}

impl AppView {
    /// Settings, while it is open.
    pub fn settings_modal(&self) -> Option<&Entity<SettingsModal>> {
        self.settings_modal.as_ref().map(|modal| &modal.view)
    }

    /// The settings, every change asked for included.
    pub(super) fn saved<'a>(&self, cx: &'a App) -> &'a Config {
        self.settings.read(cx).saved()
    }

    pub(super) fn config_path(&self, cx: &App) -> PathBuf {
        self.settings.read(cx).config_path().to_owned()
    }

    /// Sends requests through the connection in effect, once `config.toml` is read with the
    /// directory open.
    pub fn client<'a>(&self, cx: &'a App) -> Option<&'a ApiClient> {
        self.probed_connection.as_ref()?;
        Some(self.settings.read(cx).client())
    }

    pub fn theme_choice<'a>(&self, cx: &'a App) -> &'a ThemeChoice {
        &self.saved(cx).appearance.theme
    }

    /// Shows `change` and saves it.
    pub fn change_setting(
        &mut self,
        change: SettingChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_settings(vec![change], |_, _, _, _| {}, window, cx);
    }

    /// The operating system's light/dark preference changed. Only the Default theme follows it.
    pub(super) fn system_appearance_changed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.theme_choice(cx) == &ThemeChoice::Default {
            self.apply_theme(window, cx);
        }
    }

    /// Shows the configured theme, raising the fallback toast when the window falls back to a
    /// built-in it did not fall back to already, and withdrawing it once it no longer does. While
    /// the theme editor previews a draft, the window shows the draft instead and the toasts stay
    /// as they are; one that no longer builds is logged, and the configured theme is shown.
    pub(super) fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = &self.theme_preview {
            match theme::install_draft(draft, cx) {
                Ok(()) => return,
                Err(error) => {
                    tracing::warn!(error = %error_chain(&error), "theme.preview");
                }
            }
        }
        let appearance = self.saved(cx).appearance.clone();
        let fallback = theme::apply(&appearance, &self.themes, window, cx);
        if fallback == self.theme_fallback {
            return;
        }
        match &fallback {
            Some(fallback) => feedback::theme_fallback(fallback, window, cx),
            None => feedback::withdraw_theme_fallback(window, cx),
        }
        self.theme_fallback = fallback;
    }

    /// The toasts about the themes read as the window opened: how many files could not be
    /// loaded, if any, and the fallback, if the window shows one.
    pub(super) fn raise_startup_theme_toasts(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.themes.invalid().is_empty() {
            feedback::themes_not_loaded(self.themes.invalid(), window, cx);
        }
        if let Some(fallback) = &self.theme_fallback {
            feedback::theme_fallback(fallback, window, cx);
        }
    }

    /// Takes up `config.toml` as just `read`. A file that does not parse keeps the settings in
    /// effect and says why.
    pub(super) fn settings_read(
        &mut self,
        read: Result<Config, ConfigError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match read {
            Ok(file) => {
                let previous = self
                    .settings
                    .update(cx, |settings, cx| settings.adopt(file, cx));
                self.show_changed_settings(&previous, window, cx);
            }
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.settings_load");
                if self.probed_connection.is_none() {
                    self.chat
                        .update(cx, |chat, cx| chat.disconnect(error_chain(&error), cx));
                }
                self.show_settings_error(error_chain(&error), cx);
            }
        }
    }

    /// Shows every setting that is no longer as in `previous` wherever it shows, and all of them
    /// in Settings.
    fn show_changed_settings(
        &mut self,
        previous: &Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = self.saved(cx).clone();
        self.probe_new_connection(window, cx);
        self.chat
            .update(cx, |chat, cx| show_chat_settings(chat, &saved, cx));
        if previous.appearance.theme != saved.appearance.theme {
            self.apply_theme(window, cx);
            if let Some(library) = self.library.clone() {
                self.show_library_themes(&library, cx);
            }
        }
        if previous.reasoning_preset != saved.reasoning_preset {
            self.load_display(cx);
            // The messages listed were split by the previous preset.
            self.refresh_open_session(cx);
        }
        if previous.server_template_match != saved.server_template_match {
            self.template_match_mode_changed(previous.server_template_match, window, cx);
        } else if previous.instruct_preset != saved.instruct_preset {
            self.instruct_default_changed(cx);
        }
        self.connect_chat(cx);
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.show(window, cx));
        }
    }

    /// Offers the custom themes in the Appearance theme select of `modal`.
    pub(super) fn publish_themes(
        &self,
        modal: &Entity<SettingsModal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let names = self.themes.names();
        modal.update(cx, |modal, cx| modal.show_themes(names, window, cx));
    }

    /// Reads the stored personas off the foreground and offers them in the default persona
    /// select of `modal`.
    pub(super) fn publish_personas(
        &mut self,
        modal: &Entity<SettingsModal>,
        cx: &mut Context<Self>,
    ) {
        if self.session.open.is_none() {
            return;
        }
        let modal = modal.downgrade();
        self.read(
            Read::SettingsPersonas,
            Database::list_personas,
            move |_, listed, window, cx| {
                modal
                    .update(cx, |modal, cx| match listed {
                        Ok(personas) => modal.show_personas(personas, window, cx),
                        Err(error) => {
                            tracing::error!(error = %error_chain(error.as_ref()), "app_view.settings_personas");
                            modal.fail(format!("The personas cannot be listed: {error:#}"), cx);
                        }
                    })
                    .ok();
            },
            cx,
        );
    }

    /// Opens the editor of the default persona `id` in place of Settings, which finishing the
    /// editor opens again.
    fn edit_persona_from_settings(
        &mut self,
        id: PersonaId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = LibraryStart::Card(
            CardStart::EditPersona(id),
            Arrival::Settings(Section::General),
        );
        self.open_library_for_settings(start, window, cx);
    }

    pub(super) fn publish_presets(
        &self,
        modal: &Entity<SettingsModal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(library) = &self.session.library else {
            return;
        };
        modal.update(cx, |modal, cx| match library {
            Ok(library) => modal.show_presets(Arc::clone(&library.presets), window, cx),
            Err(error) => {
                tracing::error!(error = %error_chain(&**error), "app_view.settings_presets");
                let message = format!("The presets cannot be read: {}", error_chain(&**error));
                modal.fail_presets(message, cx);
            }
        });
    }

    pub(super) fn show_settings_error(&mut self, message: String, cx: &mut Context<Self>) {
        match self.settings_modal() {
            Some(modal) => modal.update(cx, |modal, cx| modal.fail(message, cx)),
            None => self
                .sidebar
                .update(cx, |sidebar, cx| sidebar.fail(message, cx)),
        }
    }

    /// Applies `change` to the window settings and saves them.
    pub(super) fn edit_window(
        &mut self,
        change: impl FnOnce(&mut WindowConfig),
        cx: &mut Context<Self>,
    ) {
        self.settings
            .update(cx, |settings, _| settings.edit_window(change));
        self.save_window(cx);
    }

    /// Saves the window edits not written yet off the foreground. A failure is logged, not
    /// raised: losing a window position must not take the app down. The edits stay unsaved, so
    /// the next save retries them.
    pub(super) fn save_window(&mut self, cx: &mut Context<Self>) {
        let Some(save) = self.settings.read(cx).pending_save() else {
            return;
        };
        self.write_files(
            EveryTime,
            move || save.run(),
            |_, saved, _, _| {
                if let Err(error) = saved {
                    tracing::error!(error = %error_chain(error.as_ref()), "settings.save");
                }
            },
            cx,
        );
    }

    /// Saves the window edits not written yet on this thread, for a quit, which can end the
    /// process before a worker's save lands. A failure is logged, as in [`Self::save_window`].
    pub(super) fn save_window_now(&self, cx: &App) {
        if let Some(save) = self.settings.read(cx).pending_save()
            && let Err(error) = save.run()
        {
            tracing::error!(error = %error_chain(&error), "settings.save");
        }
    }

    /// Shows `changes` and writes them in order, in one write off the foreground, in the order of
    /// the other writes. Each stands alone: one refused does not keep the others from being saved.
    /// Then takes up the file that resulted, which undoes what was not written, shows why in
    /// Settings, and hands `then` why not every change was made, if so. Nothing is shown or written
    /// unless the directory is open.
    pub(super) fn apply_settings(
        &mut self,
        changes: Vec<SettingChange>,
        then: impl FnOnce(&mut Self, anyhow::Result<()>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = self.settings.read(cx);
        let Some(file) = settings.file() else {
            self.show_settings_error(DATABASE_CLOSED.to_owned(), cx);
            then(self, Err(anyhow!(DATABASE_CLOSED)), window, cx);
            return;
        };
        let environment = settings.environment().clone();
        let asked: Vec<_> = changes.iter().map(SettingChange::field).collect();
        let (previous, refusals) = self
            .settings
            .update(cx, |settings, cx| settings.ask(changes.clone(), cx));
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.settings_asked(&asked, &refusals, cx));
        }
        self.write_files(
            EveryTime,
            move || -> Result<_, ConfigError> {
                let outcome = settings::write_settings(file.path(), &environment, &changes);
                Ok((outcome, adamantine_config::load_at(file.path())?))
            },
            move |view, written, window, cx| {
                let written = view.settings_written(&asked, written, window, cx);
                then(view, written, window, cx);
            },
            cx,
        );
        self.show_changed_settings(&previous, window, cx);
    }

    /// Takes up what the write of the settings called `asked` left: its outcome and the file, or
    /// why that cannot be read.
    fn settings_written(
        &mut self,
        asked: &[&'static str],
        written: anyhow::Result<(Result<(), SettingsWriteError>, Config)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let (outcome, file) = match written {
            Ok((outcome, file)) => (outcome.map_err(Into::into), Some(file)),
            Err(error) => (Err(error), None),
        };
        let previous = self
            .settings
            .update(cx, |settings, cx| settings.written(file, cx));
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.settings_written(asked, &outcome, cx));
        }
        self.show_changed_settings(&previous, window, cx);
        if let Err(error) = &outcome {
            tracing::warn!(error = %error_chain(error.as_ref()), "app_view.settings_write");
            if self.settings_modal.is_none() {
                let message = format!("A change in Settings was not saved: {error:#}");
                self.fail_in_sidebar(message, cx);
            }
        }
        outcome
    }

    /// Opens Settings at `section` over the main screen, replacing any other dialog. While it
    /// is open already, only the section changes. A `config.toml` that could not be read as the
    /// directory opened is read again first, and Settings opens once it can be.
    pub(super) fn open_settings(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.screen, Screen::Main) {
            return;
        }
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.select_section(section, window, cx));
            return;
        }
        if self.probed_connection.is_none() {
            let config_path = self.config_path(cx);
            self.read_files(
                Read::Settings,
                move || anyhow::Ok(adamantine_config::load_at(&config_path)),
                move |view, read, window, cx| match read {
                    Ok(read) => {
                        view.settings_read(read, window, cx);
                        if view.probed_connection.is_some() {
                            view.open_settings(section, window, cx);
                        }
                    }
                    Err(error) => view.show_settings_error(error_chain(error.as_ref()), cx),
                },
                cx,
            );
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
        let replaces_dialog = window.has_active_dialog(cx);
        self.close_every_dialog(window, cx);
        let returns_focus = if replaces_dialog {
            self.focus_or_composer(window, cx)
        } else {
            self.focus_after_modal(window, cx)
        };
        // The dialog hands the focus back to whatever holds it as it opens.
        window.focus(&returns_focus, cx);

        let about = About {
            version: self.update_check.version.clone(),
            channel: self.update_check.channel.clone(),
        };
        let settings = self.settings.clone();
        let passkey_locked = self.keys().is_none().then_some(NOT_ENCRYPTED_NOTE);
        let operations = self.data_operations.clone();
        let modal = cx
            .new(|cx| SettingsModal::new(about, settings, passkey_locked, operations, window, cx));
        let events = cx.subscribe_in(
            &modal,
            window,
            |app, _, event: &SettingsEvent, window, cx| {
                app.settings_event(event.clone(), window, cx);
            },
        );
        let content = modal.clone();
        let this = cx.weak_entity();
        let dialog = window.open_dialog(cx, move |dialog, window, cx| {
            let changing = content.clone();
            let closed = this.clone();
            modal_frame(dialog, DIALOG_MINIMUM_SIZE, content.clone(), window, cx)
                .bg(cx.theme().popover)
                .on_cancel(move |_, _, cx| !changing.read(cx).is_changing_passkey(cx))
                .on_close(move |_, window, cx| {
                    closed
                        .update(cx, |view, cx| view.settings_closed(window, cx))
                        .ok();
                })
        });
        window.focus(&modal.read(cx).search_focus(cx), cx);
        modal.update(cx, |modal, cx| modal.select_section(section, window, cx));
        self.settings_modal = Some(Modal {
            view: modal.clone(),
            dialog,
            _events: events,
        });
        self.publish_themes(&modal, window, cx);
        self.publish_presets(&modal, window, cx);
        modal.update(cx, |modal, cx| modal.show(window, cx));
        self.publish_personas(&modal, cx);
        self.publish_backup_index(cx);
        self.read_dismissed_templates(cx);
        self.read_os_sign_in(cx);
        self.load_backup_points(cx);
        self.show_row_operation(cx);
        cx.notify();
    }

    /// Closes Settings at its own request. Closing the dialog this way runs none of its close
    /// handlers, so what they do is done here.
    pub(super) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.settings_modal.as_ref().map(|modal| modal.dialog) {
            self.settings_closed(window, cx);
            window.close_dialog_by_id(dialog, cx);
        }
    }

    /// Closing the dialog must not lose what was typed into a field and not yet committed.
    pub(super) fn settings_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal { view: modal, .. }) = self.settings_modal.take() else {
            return;
        };
        self.forget_passkey_form();
        let changes = modal.read(cx).uncommitted_changes(cx);
        if !changes.is_empty() {
            self.apply_settings(changes, |_, _, _, _| {}, window, cx);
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
            SettingsEvent::Change(change) => self.change_setting(change, window, cx),
            SettingsEvent::EditTheme => self.edit_theme_from_settings(window, cx),
            SettingsEvent::EditPersona(id) => self.edit_persona_from_settings(id, window, cx),
            SettingsEvent::EditPreset(kind) => self.edit_default_preset_of(kind, window, cx),
            SettingsEvent::TestConnection => {
                self.commit_typed_inputs(Self::probe_connection, window, cx);
            }
            SettingsEvent::ForgetDismissedTemplates => self.forget_dismissed_templates(cx),
            SettingsEvent::ChangePasskey => self.open_passkey_dialog(window, cx),
            SettingsEvent::ForgetThisDevice => self.forget_this_device(window, cx),
            SettingsEvent::RequireOsSignIn(gate) => self.require_os_sign_in(gate, cx),
            SettingsEvent::InstallPolkitAction => self.install_polkit_action(cx),
            SettingsEvent::BackUpNow => {
                self.commit_typed_inputs(|view, _, cx| view.back_up_now(cx), window, cx);
            }
            SettingsEvent::Verify(scope) => self.verify_backups(scope, window, cx),
            SettingsEvent::RebuildIndex => self.rebuild_index(window, cx),
            SettingsEvent::ReplaceDatabase => self.choose_replacement_database(window, cx),
            SettingsEvent::ExportDatabase => self.choose_database_export(window, cx),
            SettingsEvent::Restore(point) => self.ask_to_restore(point, window, cx),
            SettingsEvent::CheckWithPasskey(point_id) => {
                self.ask_to_check_chain(point_id, window, cx);
            }
        }
    }

    /// Saves what the open Settings' inputs hold, for a button that acts on the saved settings:
    /// a press on a button does not move the focus, so the input being typed in has not
    /// committed its text by being left. Runs `then` once everything is written, along with every
    /// change asked for before. When one is not saved, `then` does not run, and Settings' header
    /// says so: the row with the reason may be in another section.
    fn commit_typed_inputs(
        &mut self,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changes = match self.settings_modal() {
            Some(modal) => modal.read(cx).uncommitted_changes(cx),
            None => Vec::new(),
        };
        if changes.is_empty() {
            self.after_writes(then, cx);
            return;
        }
        self.apply_settings(
            changes,
            |view, written, window, cx| match written {
                Ok(()) => then(view, window, cx),
                Err(error) => {
                    let message = format!("Not started: {error:#}");
                    view.show_settings_error(message, cx);
                }
            },
            window,
            cx,
        );
    }

    /// Probes the backend with the saved settings on the tokio runtime and shows the report in
    /// Settings.
    fn probe_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.settings_modal().cloned() else {
            return;
        };
        let Some(client) = self.client(cx).cloned() else {
            return;
        };
        modal.update(cx, |modal, cx| modal.begin_connection_test(cx));
        let url = client.shown_models_url();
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
