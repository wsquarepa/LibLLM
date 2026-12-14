//! The way into the Library's instruct, context and reasoning preset editors from Settings ›
//! Generation.

use adamantine_core::preset::PresetKind;
use adamantine_core::text::error_chain;
use gpui::{Context, Window};

use super::library::{LibraryStart, PRESET_EDITOR};
use super::{AppView, feedback};
use crate::library::Arrival;
use crate::settings_modal::Section;

const PRESETS_UNREAD: &str = "The presets are still being read. Try again in a moment.";

impl AppView {
    /// Opens the editor of the preset of `kind` Settings uses, in place of Settings, which
    /// finishing the editor opens again.
    pub(super) fn edit_default_preset_of(
        &mut self,
        kind: PresetKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat_library = match &self.session.library {
            Some(Ok(chat_library)) => chat_library,
            Some(Err(error)) => {
                feedback::failure(PRESET_EDITOR.not_opened, error_chain(&**error), window, cx);
                return;
            }
            None => {
                feedback::failure(PRESET_EDITOR.not_opened, PRESETS_UNREAD, window, cx);
                return;
            }
        };
        let start = LibraryStart::GlobalPreset {
            kind,
            id: chat_library.presets.chosen_id(kind, self.saved(cx)),
            arrival: Arrival::Settings(Section::Generation),
        };
        self.open_library_editing(start, window, cx);
    }
}
