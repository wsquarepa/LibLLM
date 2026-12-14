//! The instruct, context and reasoning presets and the regex rules of the open database, and how
//! messages are shown with them.

use std::sync::Arc;

use adamantine_app::display::DisplaySettings;
use adamantine_app::presets::PresetLibrary;
use adamantine_app::regex_rules;
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{Context, Window};

use super::AppView;

/// What turns and the chat's display are built from that the database holds.
pub(super) struct ChatLibrary {
    pub(super) presets: Arc<PresetLibrary>,
    /// The regex rules in their order.
    pub(super) regex_rules: Vec<RegexRule>,
}

/// The chat library, or why it could not be read. It is read as the database opens, so the
/// foreground never queries it, and the writer lock keeps `admc` from changing it as the app
/// runs. Each change the Library stores to the regex rules reads them again off the foreground
/// and hands them to [`AppView::use_regex_rules`], and each change it stores to the instruct,
/// context and reasoning presets, and each import, hands them to [`AppView::use_presets`]. The
/// error is shared, as the chat, the sidebar and Settings each show it.
pub(super) type StoredLibrary = Result<Arc<ChatLibrary>, Arc<DbError>>;

pub(super) fn read_library(db: &Database) -> StoredLibrary {
    let read = || {
        Ok(ChatLibrary {
            presets: Arc::new(PresetLibrary::load(db)?),
            regex_rules: regex_rules::rules(db)?,
        })
    };
    read().map(Arc::new).map_err(Arc::new)
}

impl AppView {
    /// Shows the chat's messages with `regex_rules`, which a change in the Library stored, by
    /// reading the open session again through them. A library that could not be read stays as it
    /// is, still saying why.
    pub(super) fn use_regex_rules(&mut self, regex_rules: Vec<RegexRule>, cx: &mut Context<Self>) {
        let Some(Ok(library)) = &self.session.library else {
            return;
        };
        let library = ChatLibrary {
            presets: library.presets.clone(),
            regex_rules,
        };
        self.session.library = Some(Ok(Arc::new(library)));
        self.load_display(cx);
        self.refresh_open_session(cx);
    }

    /// Builds turns, Settings and how messages are shown from `presets`, which a change in the
    /// Library or an import stored. A library that could not be read stays as it is, still saying
    /// why.
    pub(super) fn use_presets(
        &mut self,
        presets: Arc<PresetLibrary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Ok(library)) = &self.session.library else {
            return;
        };
        let library = ChatLibrary {
            presets,
            regex_rules: library.regex_rules.clone(),
        };
        self.session.library = Some(Ok(Arc::new(library)));
        self.load_display(cx);
        if let Some(modal) = self.settings_modal().cloned() {
            self.publish_presets(&modal, window, cx);
        }
        self.connect_chat(cx);
        self.refresh_open_session(cx);
    }

    /// Rebuilds how the chat shows messages, with the reasoning preset and the regex rules of the
    /// open database.
    pub(super) fn load_display(&mut self, cx: &mut Context<Self>) {
        let Some(library) = self.session.library.clone() else {
            return;
        };
        match library {
            Ok(library) => {
                for choice in library.presets.unresolved_choices(self.saved(cx)) {
                    tracing::warn!(
                        setting = choice.setting,
                        value = %choice.value,
                        used = %choice.used,
                        "app_view.preset_choice_unresolved"
                    );
                }
                self.display = Arc::new(DisplaySettings::from_config(
                    self.saved(cx),
                    &library.presets,
                    &library.regex_rules,
                ));
                let display = self.display.clone();
                self.chat
                    .update(cx, |chat, cx| chat.set_display(display, cx));
            }
            Err(error) => {
                tracing::error!(error = %error_chain(&*error), "app_view.display_presets");
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.fail(error_chain(&*error), cx));
            }
        }
    }
}
