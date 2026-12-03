use adamantine_app::characters;
use adamantine_app::probes::{self, ConnectionReport};
use adamantine_app::settings::{self, SettingChange};
use adamantine_app::theme_store::Mode;
use adamantine_core::config::{Config, ThemeMode};
use adamantine_core::persona::PersonaId;
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use gpui::{AppContext as _, Context, Entity, Window, prelude::*};
use gpui_component::{ActiveTheme as _, WindowExt as _};

use super::library::{CardStart, LibraryStart};
use super::passkey_change::NOT_ENCRYPTED_NOTE;
use super::worker::{read_database, run_blocking};
use super::{AppView, Screen, feedback};
use crate::dialog_controls::modal_frame;
use crate::library::{Arrival, Leave};
use crate::settings_modal::{
    About, DIALOG_WIDTH, Section, SettingsEvent, SettingsModal, ThemeSlot,
};
use crate::{theme, tokio_bridge};

/// What came of a write of settings changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsWrite {
    Saved,
    /// A change was refused; the ones before it were written.
    Refused,
}

/// Where the focus goes when Settings closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReturnFocus {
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

    /// Switches the theme mode and saves the choice.
    pub fn set_theme_mode(&mut self, mode: ThemeMode, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.set_theme_mode(mode);
        self.save_settings(cx);
        self.apply_theme(window, cx);
    }

    /// Names `name` as the theme shown in `mode`, saves it and shows it if `mode` applies.
    fn set_theme(&mut self, mode: Mode, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.set_theme(mode, name);
        self.save_settings(cx);
        self.apply_theme(window, cx);
    }

    /// The operating system's light/dark preference changed. Only `System` mode follows it.
    pub(super) fn system_appearance_changed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.theme_mode() == ThemeMode::System {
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
        let fallback = theme::apply(self.settings.appearance(), &self.themes, window, cx);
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
                self.probe_new_connection(effective.connection(), client, window, cx);
                self.effective = Some(effective);
                let previous_match = self.saved_config.server_template_match;
                let instruct_changed = self.saved_config.instruct_preset != file.instruct_preset;
                self.adopt_chat_settings(file, cx);
                if previous_match != self.saved_config.server_template_match {
                    self.template_match_mode_changed(previous_match, window, cx);
                } else if instruct_changed {
                    self.instruct_default_changed(window, cx);
                }
                self.connect_chat(cx);
                self.publish_settings(window, cx);
            }
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "app_view.settings_load");
                if self.client.is_none() {
                    self.chat
                        .update(cx, |chat, cx| chat.disconnect(error_chain(&error), cx));
                }
                self.show_settings_error(error_chain(&error), cx);
            }
        }
    }

    /// Keeps `file` for Settings, and takes from it how the composer sends, whether files can be
    /// attached, whether reasoning starts expanded, and the reasoning preset that, with the
    /// stored regex rules, decides how messages are shown. The next prompt is shaped by the file
    /// as each turn reads it.
    fn adopt_chat_settings(&mut self, file: Config, cx: &mut Context<Self>) {
        let send_with_enter = file.composer.send_with_enter;
        let show_thinking = file.messages.show_thinking;
        let files = file.files.clone();
        self.chat.update(cx, |chat, cx| {
            chat.set_send_with_enter(send_with_enter, cx);
            chat.set_show_thinking(show_thinking, cx);
            chat.set_files_settings(files, cx);
        });
        let display_changed = self.saved_config.reasoning_preset != file.reasoning_preset;
        self.saved_config = file;
        if display_changed {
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
        let config = &self.saved_config;
        modal.update(cx, |modal, cx| {
            modal.show(effective, mode, config, window, cx)
        });
        self.publish_theme_slots(&modal, window, cx);
        self.publish_presets(&modal, window, cx);
        self.publish_security(cx);
    }

    /// Offers the valid themes of each mode in the Appearance selects of `modal`, showing the
    /// configured ones.
    pub(super) fn publish_theme_slots(
        &self,
        modal: &Entity<SettingsModal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let themes = [Mode::Light, Mode::Dark].map(|mode| ThemeSlot {
            mode,
            names: self.themes.names(mode, cx),
            configured: self.settings.theme(mode).to_owned(),
        });
        modal.update(cx, |modal, cx| {
            for slot in themes {
                modal.show_themes(slot, window, cx);
            }
        });
    }

    /// Reads the stored personas off the foreground and offers them in the default persona
    /// select of `modal`.
    fn publish_personas(
        &self,
        modal: &Entity<SettingsModal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            return;
        };
        let reading = read_database(cx, location, |db| {
            characters::list_personas(db).map(|personas| {
                personas
                    .into_iter()
                    .map(|persona| (persona.id, persona.name))
                    .collect()
            })
        });
        let modal = modal.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let listed = reading.await;
            modal
                .update_in(cx, |modal, window, cx| match listed {
                    Ok(personas) => modal.show_personas(personas, window, cx),
                    Err(error) => {
                        tracing::error!(error = %error_chain(error.as_ref()), "app_view.settings_personas");
                        modal.fail(format!("The personas cannot be listed: {error:#}"), cx);
                    }
                })
                .ok();
        })
        .detach();
    }

    /// Opens the editor of the default persona `id` in place of Settings, which finishing the
    /// editor opens again.
    fn edit_persona_from_settings(
        &mut self,
        id: PersonaId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_settings(window, cx);
        let start = LibraryStart::Card(
            CardStart::EditPersona(id),
            Arrival::Settings(Section::General),
        );
        self.open_library_editing(start, window, cx);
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
            Ok(library) => modal.show_presets(&library.presets, &self.saved_config, window, cx),
            Err(error) => {
                tracing::error!(error = %error_chain(&**error), "app_view.settings_presets");
                modal.fail(error_chain(&**error), cx);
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

    pub(super) fn show_settings_error(&mut self, message: String, cx: &mut Context<Self>) {
        match &self.settings_modal {
            Some(modal) => modal.update(cx, |modal, cx| modal.fail(message, cx)),
            None => self
                .sidebar
                .update(cx, |sidebar, cx| sidebar.fail(message, cx)),
        }
    }

    /// Whether a write of `config.toml` is under way.
    #[doc(hidden)]
    pub fn config_writes_busy(&self) -> bool {
        self.config_writes > 0
    }

    /// Saves the window and appearance edits not written yet off the foreground. A failure is
    /// logged, not raised: losing a window position must not take the app down. The edits stay
    /// pending, so the next save retries them.
    pub(super) fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Some(save) = self.settings.pending_save() else {
            return;
        };
        self.config_writes += 1;
        let saving = run_blocking(cx, move || save.run());
        cx.spawn(async move |this, cx| {
            let saved = saving.await;
            this.update(cx, |view, _| {
                view.config_writes -= 1;
                if let Err(error) = saved {
                    tracing::error!(error = %error_chain(error.as_ref()), "settings.save");
                }
                view.report_writes_settled();
            })
            .ok();
        })
        .detach();
    }

    /// Saves the window and appearance edits not written yet on this thread, for a quit, which
    /// can end the process before a worker's save lands. A failure is logged, as in
    /// [`Self::save_settings`].
    pub(super) fn save_settings_now(&mut self) {
        if let Some(save) = self.settings.pending_save()
            && let Err(error) = save.run()
        {
            tracing::error!(error = %error_chain(&error), "settings.save");
        }
    }

    /// Runs `then` once every settings change asked for so far is written and taken up, at once
    /// when none is under way, for work that reads `config.toml` and must see what the user
    /// just chose.
    pub(super) fn after_settings_writes(
        &mut self,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.setting_writes == 0 {
            then(self, window, cx);
            return;
        }
        let previous = self.settings_writing.take();
        self.settings_writing = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            this.update_in(cx, then).ok();
        }));
    }

    /// Writes `changes` in order off the foreground, once every change asked for before them is
    /// written and taken up, stopping at the first one refused. Then takes up the settings that
    /// result, shows a refusal in Settings, and hands `then` what came of it.
    pub(super) fn apply_settings(
        &mut self,
        changes: Vec<SettingChange>,
        then: impl FnOnce(&mut Self, SettingsWrite, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.settings_writing.take();
        let config_path = adamantine_config::config_path();
        let environment = self.process.environment.clone();
        let flags = self.flags.clone();
        self.config_writes += 1;
        self.setting_writes += 1;
        self.settings_writing = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let writing = this.update(cx, |_, cx| {
                run_blocking(cx, move || {
                    changes.iter().try_for_each(|change| {
                        settings::write_settings(
                            &config_path,
                            &environment,
                            &flags,
                            std::slice::from_ref(change),
                        )
                    })
                })
            });
            let Ok(writing) = writing else {
                return;
            };
            let outcome = writing.await;
            this.update_in(cx, |view, window, cx| {
                view.config_writes -= 1;
                view.setting_writes -= 1;
                let written = view.take_up_settings_write(outcome, window, cx);
                then(view, written, window, cx);
                view.report_writes_settled();
            })
            .ok();
        }));
    }

    /// Takes up the settings a write of changes left in `config.toml`, showing a refusal in
    /// Settings with the saved choices back in its selects.
    fn take_up_settings_write(
        &mut self,
        outcome: anyhow::Result<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SettingsWrite {
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.clear_error(cx));
        }
        self.refresh_effective_settings(window, cx);
        let Err(error) = outcome else {
            return SettingsWrite::Saved;
        };
        tracing::warn!(error = %error_chain(error.as_ref()), "app_view.settings_write");
        if let Some(modal) = &self.settings_modal {
            modal.update(cx, |modal, cx| modal.show_saved_choices(window, cx));
        }
        self.show_settings_error(format!("{error:#}"), cx);
        SettingsWrite::Refused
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
                library.request_leave(Leave::OpenSettings(section, return_focus), window, cx);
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
            let changing = content.clone();
            let closed = this.clone();
            modal_frame(dialog, DIALOG_WIDTH, content.clone())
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
        self.settings_modal = Some(modal.clone());
        self.publish_settings(window, cx);
        self.publish_personas(&modal, window, cx);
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
        if self.settings_modal.is_some() {
            self.settings_closed(window, cx);
            window.close_dialog(cx);
        }
    }

    /// Closing the dialog must not lose what was typed into a field and not yet committed.
    fn settings_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.settings_modal.take() else {
            return;
        };
        self._settings_subscription = None;
        self.forget_passkey_form();
        for change in modal.read(cx).uncommitted_changes(cx) {
            self.apply_settings(vec![change], |_, _, _, _| {}, window, cx);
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
                self.apply_settings(vec![change], |_, _, _, _| {}, window, cx);
            }
            SettingsEvent::ThemeMode(mode) => {
                self.set_theme_mode(mode, window, cx);
                self.publish_settings(window, cx);
            }
            SettingsEvent::Theme { mode, name } => {
                self.set_theme(mode, name, window, cx);
                self.publish_settings(window, cx);
            }
            SettingsEvent::EditTheme(mode) => self.edit_theme_from_settings(mode, window, cx),
            SettingsEvent::EditPersona(id) => self.edit_persona_from_settings(id, window, cx),
            SettingsEvent::EditPreset(kind) => self.edit_default_preset_of(kind, window, cx),
            SettingsEvent::TestConnection => self.test_connection(window, cx),
            SettingsEvent::ForgetDismissedTemplates => {
                self.forget_dismissed_templates(window, cx);
            }
            SettingsEvent::ChangePasskey => self.open_passkey_dialog(window, cx),
            SettingsEvent::ForgetThisDevice => self.forget_this_device(window, cx),
            SettingsEvent::RequireOsSignIn(gate) => self.require_os_sign_in(gate, cx),
            SettingsEvent::InstallPolkitAction => self.install_polkit_action(cx),
            SettingsEvent::BackUpNow => {
                self.commit_typed_inputs(
                    |view, window, cx| view.back_up_now(window, cx),
                    window,
                    cx,
                );
            }
            SettingsEvent::Verify(scope) => self.verify_backups(scope, window, cx),
            SettingsEvent::RebuildIndex => self.rebuild_index(window, cx),
            SettingsEvent::ReplaceDatabase => self.choose_replacement_database(window, cx),
            SettingsEvent::Restore(point) => self.open_restore_dialog(point, window, cx),
            SettingsEvent::CheckWithPasskey(point_id) => {
                self.open_chain_passkey_dialog(point_id, window, cx);
            }
        }
    }

    /// Saves what the open Settings' inputs hold, for a button that acts on the saved settings:
    /// a press on a button does not move the focus, so the input being typed in has not
    /// committed its text by being left. Runs `then` once everything is written, along with every
    /// change asked for before; a refusal is shown in Settings, and `then` does not run.
    fn commit_typed_inputs(
        &mut self,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changes = match &self.settings_modal {
            Some(modal) => modal.read(cx).uncommitted_changes(cx),
            None => Vec::new(),
        };
        if changes.is_empty() {
            self.after_settings_writes(then, window, cx);
            return;
        }
        self.apply_settings(
            changes,
            |view, written, window, cx| {
                if written == SettingsWrite::Saved {
                    then(view, window, cx);
                }
            },
            window,
            cx,
        );
    }

    /// Saves what the inputs hold, probes the backend with the saved settings on the tokio
    /// runtime and shows the report in Settings. An input that cannot be saved is reported
    /// instead, and nothing is probed.
    fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_typed_inputs(Self::probe_connection, window, cx);
    }

    fn probe_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.settings_modal.clone() else {
            return;
        };
        let Some(client) = self.client.clone() else {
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
