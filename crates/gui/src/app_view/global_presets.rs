//! The way into the Library's instruct, context and reasoning preset editors from Settings ›
//! Generation.

use adamantine_core::preset::PresetKind;
use adamantine_core::text::error_chain;
use gpui::{Context, Window};
use uuid::Uuid;

use super::library::PRESET_EDITOR;
use super::{AppView, feedback};
use crate::library::{Arrival, with_preset_kind};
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
        let chosen = chat_library.presets.chosen_id(kind, self.saved(cx));
        self.edit_global_preset(kind, chosen, Arrival::Settings(Section::Generation), cx);
    }

    /// Opens the Library at the editor of the instruct, context or reasoning preset `id`.
    pub(super) fn edit_global_preset(
        &mut self,
        kind: PresetKind,
        id: Uuid,
        arrival: Arrival,
        cx: &mut Context<Self>,
    ) {
        self.open_library_editor(
            &PRESET_EDITOR,
            move |library, window, cx| {
                with_preset_kind!(kind, T => {
                    library.edit_global_from_outside::<T>(id, arrival, window, cx)
                })
            },
            cx,
        );
    }
}
