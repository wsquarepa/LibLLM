//! The instruct, context and reasoning presets of the open database, and how messages are
//! shown with them.

use std::sync::Arc;

use adamantine_app::display::DisplaySettings;
use adamantine_app::presets::PresetLibrary;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::Context;

use super::AppView;

/// The preset library, or why it could not be read. It is read once, as the database opens, so
/// the foreground never queries it. That holds while nothing can edit these presets as the app
/// runs: the app has no editor for them, and the writer lock keeps `admc` from writing. An editor
/// for them has to read the library again off the foreground after each change. The error is
/// shared, as the chat, the sidebar and Settings each show it.
pub(super) type StoredLibrary = Result<Arc<PresetLibrary>, Arc<DbError>>;

pub(super) fn read_library(db: &Database) -> StoredLibrary {
    PresetLibrary::load(db).map(Arc::new).map_err(Arc::new)
}

impl AppView {
    /// Rebuilds how the chat shows messages, with the reasoning preset of the open database.
    pub(super) fn load_display(&mut self, cx: &mut Context<Self>) {
        let Some(library) = self.session.presets.clone() else {
            return;
        };
        match library {
            Ok(presets) => {
                for choice in presets.unresolved_choices(&self.saved_config) {
                    tracing::warn!(
                        setting = choice.setting,
                        value = %choice.value,
                        used = %choice.used,
                        "app_view.preset_choice_unresolved"
                    );
                }
                self.display = Arc::new(DisplaySettings::from_config(&self.saved_config, &presets));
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
