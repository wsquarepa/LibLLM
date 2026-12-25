use std::path::PathBuf;
use std::sync::Arc;

use adamantine_app::data_dir::{DEV_CHANNEL, DataDirState};
use adamantine_app::probes::{self, ConnectionProblem, ConnectionReport};
use adamantine_app::settings::{self, SettingChange, SettingsWriteError};
use adamantine_config::ConfigError;
use adamantine_core::config::{Config, ThemeChoice, WindowConfig};
use adamantine_core::text::error_chain;
use adamantine_protocol::client::ApiClient;
use adamantine_storage::db::Database;
use anyhow::anyhow;
use gpui::{App, AppContext as _, Context, Entity, Window};

use super::modals::{Modal, Newcomer};
use super::work::{DATABASE_CLOSED, EveryTime, Read};
use super::{AppView, Screen, feedback};
use crate::chat_view::ChatView;
use crate::library::cards::CardSource;
use crate::library::editing::{Arrival, Leave};
use crate::settings_modal::{
    About, Row, Section, SettingsEvent, SettingsModal, also_unsaved, blocking_text, left_unsaved,
    unsaved_report,
};
use crate::{theme, tokio_bridge};

const SETTING_NOT_SAVED: &str = "Setting not saved";
const SETTINGS_NOT_READ: &str = "Could not read the settings";
const NOT_STARTED: &str = "Not started";

/// What the toast of [`feedback::settings_failed`] is about, which says when it is out of date.
/// Opening Settings withdraws it in any case.
pub(super) enum SettingsFailure {
    /// The settings called this were not saved. It goes once each of them is.
    Unsaved(Vec<&'static str>),
    /// `config.toml` could not be read. It goes once the file is read.
    Unreadable,
    /// Something else that Settings asked for, which only Settings can ask for again.
    Action,
}

/// Takes from `config` how the composer sends, whether files can be attached, how wide the
/// messages are and whether reasoning starts expanded. The next prompt is shaped by the file as
/// each turn reads it.
pub(super) fn show_chat_settings(chat: &mut ChatView, config: &Config, cx: &mut Context<ChatView>) {
    chat.set_send_with_enter(config.composer.send_with_enter, cx);
    chat.set_chat_width(config.appearance.chat_width, cx);
    chat.set_show_thinking(config.messages.show_thinking, cx);
    chat.set_files_settings(config.files.clone(), cx);
}

/// What a write of settings hands back: its outcome and the file that resulted.
type WrittenSettings = (Result<(), SettingsWriteError>, Config);

/// The settings `changes` are of, by name.
fn names(changes: &[SettingChange]) -> Vec<&'static str> {
    changes.iter().map(SettingChange::field).collect()
}

impl AppView {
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
            Some(fallback) => {
                self.raise_theme_toast(
                    feedback::theme_fallback(fallback, cx.weak_entity()),
                    window,
                    cx,
                );
            }
            None => feedback::Toast::withdraw(feedback::THEME_FALLBACK, window, cx),
        }
        self.theme_fallback = fallback;
        if self.reportable_invalid_theme_count() == 0 {
            feedback::Toast::withdraw(feedback::THEMES_NOT_LOADED, window, cx);
        }
    }

    /// Shows `toast` once the main screen is up: its button opens the Library, which the screens
    /// before that cannot. [`Self::raise_theme_toasts`] makes up for what those held back.
    pub(super) fn raise_theme_toast(
        &self,
        toast: feedback::Toast,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.screen, Screen::Main) {
            toast.show(window, cx);
        }
    }

    /// The toasts about the themes as the main screen appears: how many files could not be
    /// loaded, if any, and the fallback, if the window shows one.
    pub(super) fn raise_theme_toasts(&self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let count = self.reportable_invalid_theme_count();
        if count > 0 {
            self.raise_theme_toast(feedback::themes_not_loaded(count, view.clone()), window, cx);
        }
        if let Some(fallback) = &self.theme_fallback {
            self.raise_theme_toast(feedback::theme_fallback(fallback, view), window, cx);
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
                self.settings_load_error = None;
                self.settings_saved(&[], window, cx);
                let previous = self
                    .settings
                    .update(cx, |settings, cx| settings.adopt(file, cx));
                self.show_changed_settings(&previous, window, cx);
            }
            Err(error) => {
                let message = error_chain(&error);
                tracing::error!(error = %message, "app_view.settings_load");
                if self.probed_connection.is_none() {
                    self.settings_load_error = Some(message);
                    self.connect_chat(cx);
                } else {
                    let failure = SettingsFailure::Unreadable;
                    self.show_settings_error(failure, SETTINGS_NOT_READ, message, window, cx);
                }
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
            if let Some(library) = self.library().cloned() {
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

    /// Says `message` in the open Settings, or once Settings is closed in the toast about
    /// `failure`, under `title`.
    pub(super) fn show_settings_error(
        &mut self,
        failure: SettingsFailure,
        title: &'static str,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.settings_modal() {
            Some(modal) => modal.update(cx, |modal, cx| modal.fail(message, cx)),
            None => self.raise_settings_failure(failure, title, message, window, cx),
        }
    }

    fn raise_settings_failure(
        &mut self,
        failure: SettingsFailure,
        title: &'static str,
        report: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_failure = Some(failure);
        feedback::settings_failed(title, report).show(window, cx);
    }

    /// Withdraws the toast about a settings failure if that is over, now that `config.toml` was
    /// read and holds the settings called `saved`.
    fn settings_saved(
        &mut self,
        saved: &[&'static str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_over = match &mut self.settings_failure {
            Some(SettingsFailure::Unsaved(names)) => {
                names.retain(|name| !saved.contains(name));
                names.is_empty()
            }
            Some(SettingsFailure::Unreadable) => true,
            Some(SettingsFailure::Action) | None => false,
        };
        if is_over {
            self.withdraw_settings_failure(window, cx);
        }
    }

    fn withdraw_settings_failure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_failure = None;
        feedback::Toast::withdraw(feedback::SETTINGS_FAILED, window, cx);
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
        let asked = names(&changes);
        let Some(write) = self.settings_write(changes.clone(), cx) else {
            let error = anyhow!(DATABASE_CLOSED);
            let report = unsaved_report(&asked, &error);
            let failure = SettingsFailure::Unsaved(asked);
            self.show_settings_error(failure, SETTING_NOT_SAVED, report, window, cx);
            then(self, Err(error), window, cx);
            return;
        };
        let (previous, refusals) = self
            .settings
            .update(cx, |settings, cx| settings.ask(changes.clone(), cx));
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| modal.settings_asked(&asked, &refusals, cx));
        }
        self.write_files(
            EveryTime,
            write,
            move |view, written, window, cx| {
                let written = view.settings_written(&changes, written, window, cx);
                then(view, written, window, cx);
            },
            cx,
        );
        self.show_changed_settings(&previous, window, cx);
    }

    /// The write of `changes` in order, or `None` unless the directory is open.
    fn settings_write(
        &self,
        changes: Vec<SettingChange>,
        cx: &App,
    ) -> Option<impl FnOnce() -> Result<WrittenSettings, ConfigError> + Send + use<>> {
        let settings = self.settings.read(cx);
        let file = settings.file()?;
        let environment = settings.environment().clone();
        Some(move || {
            let outcome = settings::write_settings(file.path(), &environment, &changes);
            Ok((outcome, adamantine_config::load_at(file.path())?))
        })
    }

    /// Takes up what the write of `changes` left: its outcome and the file, or why that cannot be
    /// read.
    fn settings_written(
        &mut self,
        changes: &[SettingChange],
        written: anyhow::Result<WrittenSettings>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let (outcome, file) = match written {
            Ok((outcome, file)) => {
                self.settings_load_error = None;
                (outcome.map_err(Into::into), Some(file))
            }
            Err(error) => (Err(error), None),
        };
        let is_read = file.is_some();
        let previous = self
            .settings
            .update(cx, |settings, cx| settings.written(file, cx));
        let unsaved = |name: &str| matches!(&outcome, Err(error) if left_unsaved(name, error));
        self.settings_answered(changes, unsaved, cx);
        let asked = names(changes);
        let (left, saved): (Vec<_>, Vec<_>) = asked.iter().copied().partition(|name| unsaved(name));
        if is_read {
            self.settings_saved(&saved, window, cx);
        }
        if let Some(modal) = self.settings_modal() {
            modal.update(cx, |modal, cx| {
                modal.settings_written(&asked, &outcome, cx);
            });
        }
        self.show_changed_settings(&previous, window, cx);
        if let Err(error) = &outcome {
            tracing::warn!(error = %error_chain(error.as_ref()), "app_view.settings_write");
            if self.settings_modal().is_none() {
                let report = unsaved_report(&asked, error);
                let failure = SettingsFailure::Unsaved(left);
                self.raise_settings_failure(failure, SETTING_NOT_SAVED, report, window, cx);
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
                    Err(error) => {
                        let message = error_chain(error.as_ref());
                        let failure = SettingsFailure::Unreadable;
                        view.show_settings_error(failure, SETTINGS_NOT_READ, message, window, cx);
                    }
                },
                cx,
            );
            return;
        }
        if self.asks_before(Leave::OpenSettings(section), window, cx) {
            return;
        }
        let Some(returns_focus) = self.make_way(Newcomer::Settings, window, cx) else {
            return;
        };
        let about = About {
            version: self.update_check.version.clone(),
            channel: match self.update_check.channel.as_str() {
                DEV_CHANNEL => "None (local build)",
                channel => channel,
            }
            .to_owned(),
        };
        let settings = self.settings.clone();
        let directory = match self.keys() {
            Some(_) => DataDirState::Encrypted,
            None => DataDirState::Plaintext,
        };
        let operations = self.data_operations.clone();
        let modal =
            cx.new(|cx| SettingsModal::new(about, settings, directory, operations, window, cx));
        let events = cx.subscribe_in(
            &modal,
            window,
            |app, _, event: &SettingsEvent, window, cx| {
                app.settings_event(event.clone(), window, cx);
            },
        );
        let shown = Modal::Settings(modal.clone());
        self.open_modal(shown, &returns_focus, events, window, cx);
        self.withdraw_settings_failure(window, cx);
        window.focus(&modal.read(cx).search_focus(cx), cx);
        modal.update(cx, |modal, cx| modal.select_section(section, window, cx));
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

    fn settings_event(
        &mut self,
        event: SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SettingsEvent::Change(change) => self.change_setting(change, window, cx),
            SettingsEvent::EditTheme => self.edit_theme_from_settings(window, cx),
            SettingsEvent::EditPersona(id) => {
                let arrival = Arrival::Settings(Section::General);
                self.open_card(CardSource::Stored(id.into()), arrival, cx);
            }
            SettingsEvent::EditPreset(kind) => self.edit_default_preset_of(kind, window, cx),
            SettingsEvent::TestConnection => {
                self.commit_typed_inputs(Row::TestConnection, Self::probe_connection, window, cx);
            }
            SettingsEvent::ForgetDismissedTemplates => self.forget_dismissed_templates(cx),
            SettingsEvent::ChangePasskey => self.open_passkey_dialog(window, cx),
            SettingsEvent::ForgetThisDevice => self.forget_this_device(window, cx),
            SettingsEvent::RequireOsSignIn(gate) => self.require_os_sign_in(gate, cx),
            SettingsEvent::InstallPolkitAction => self.install_polkit_action(cx),
            SettingsEvent::BackUpNow => {
                let back_up = |view: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                    view.back_up_now(cx);
                };
                self.commit_typed_inputs(Row::BackUpNow, back_up, window, cx);
            }
            SettingsEvent::Verify(scope) => self.verify_backups(scope, window, cx),
            SettingsEvent::RebuildIndex => self.rebuild_index(window, cx),
            SettingsEvent::ReplaceDatabase => self.choose_replacement_database(window, cx),
            SettingsEvent::ExportDatabase => self.choose_database_export(window, cx),
            SettingsEvent::Restore { point, taken } => {
                self.ask_to_restore(point, &taken, window, cx);
            }
            SettingsEvent::CheckWithPasskey(point_id) => {
                self.ask_to_check_chain(point_id, window, cx);
            }
        }
    }

    /// Saves the text typed into the fields of `modal` that no write under way holds, before the
    /// modal goes.
    pub(super) fn save_typed_settings(
        &mut self,
        modal: &Entity<SettingsModal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changes = modal.read(cx).changes_to_ask_for(cx);
        if !changes.is_empty() {
            self.apply_settings(changes, |_, _, _, _| {}, window, cx);
        }
    }

    /// [`Self::save_typed_settings`] for an app that quits, which shows nothing any more.
    pub(super) fn write_typed_settings(&mut self, cx: &mut Context<Self>) {
        let changes = match self.settings_modal() {
            Some(modal) => modal.read(cx).uncommitted_changes(cx),
            None => return,
        };
        if !changes.is_empty()
            && let Some(write) = self.settings_write(changes, cx)
        {
            self.write_files(EveryTime, write, |_, _, _, _| {}, cx);
        }
    }

    /// Saves what the open Settings' inputs hold, for a button that acts on the saved settings:
    /// a press on a button does not move the focus, so the input being typed in has not
    /// committed its text by being left. Runs `then` once everything is written, along with every
    /// change asked for before. When the file cannot be written, or a setting that the action of
    /// `row` reads is refused, `then` does not run, and `row` says why: the field with the
    /// reason may be in another section. A closed Settings leaves it to a toast, which takes the
    /// place of the one about the write and so names what else was not saved.
    fn commit_typed_inputs(
        &mut self,
        row: Row,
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
        let asked = names(&changes);
        self.apply_settings(
            changes,
            move |view, written, window, cx| {
                let blocked = written
                    .err()
                    .and_then(|error| Some((blocking_text(&error, row)?, error)));
                let Some((reason, error)) = blocked else {
                    return then(view, window, cx);
                };
                match view.settings_modal() {
                    Some(modal) => {
                        let message = format!("{NOT_STARTED}: {reason}");
                        modal.update(cx, |modal, cx| modal.refuse_action(row, message, cx));
                    }
                    None => {
                        let mut report = format!("{}: {reason}", row.title());
                        if let Some(others) = also_unsaved(&asked, &error, row) {
                            report.push_str(&format!("\n\nNot saved: {others}"));
                        }
                        let left = asked.into_iter().filter(|name| left_unsaved(name, &error));
                        let failure = SettingsFailure::Unsaved(left.collect());
                        view.raise_settings_failure(failure, NOT_STARTED, report, window, cx);
                    }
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
        let tested = modal.update(cx, |modal, cx| modal.begin_connection_test(cx));
        let url = client.shown_models_url();
        let work = tokio_bridge::spawn(cx, async move { probes::test_connection(&client).await });
        cx.spawn_in(window, async move |_, cx| {
            let report = work.await.unwrap_or_else(|error| ConnectionReport::Failed {
                problem: ConnectionProblem::Other(error.to_string()),
                url,
                reason: error_chain(&error),
            });
            modal.update(cx, |modal, cx| {
                modal.finish_connection_test(&tested, report, cx);
            });
        })
        .detach();
    }
}
