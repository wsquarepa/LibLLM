//! The way into the Library's instruct, context and reasoning preset editors from Settings ›
//! Generation.

use adamantine_core::preset::PresetKind;
use adamantine_core::text::error_chain;
use gpui::{App, Context, Window};

use super::library::LibraryStart;
use super::{AppView, feedback};
use crate::library::{Arrival, EditorRefused};
use crate::settings_modal::Section;

const EDITOR_NOT_OPENED: &str = "Could not open the preset editor";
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
                feedback::failure(EDITOR_NOT_OPENED, error_chain(&**error), window, cx);
                return;
            }
            None => {
                feedback::failure(EDITOR_NOT_OPENED, PRESETS_UNREAD, window, cx);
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

/// Says why an editor asked for from outside the Library did not open.
pub(super) fn editor_refused(refused: EditorRefused, window: &mut Window, cx: &mut App) {
    match refused {
        EditorRefused::Busy => feedback::failure(
            EDITOR_NOT_OPENED,
            "The Library has an editor or an import open.",
            window,
            cx,
        ),
        EditorRefused::NotListed | EditorRefused::NotStored => feedback::failure(
            "The preset cannot be edited",
            "It is locked, or was deleted before its editor could open.",
            window,
            cx,
        ),
    }
}
