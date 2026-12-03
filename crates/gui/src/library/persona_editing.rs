//! Opening the persona editor, on a stored persona from the details, the card's menu or F2, from
//! outside the Library, or on a new or duplicated one that only a save stores, and what its Save
//! leads to.

use adamantine_app::characters::LibraryEntries;
use adamantine_core::persona::{PersonaFile, PersonaId};
use gpui::{AppContext as _, Context, Window};

use super::draft_identity::shown_picture;
use super::editing::EditorForm;
use super::persona_editor::{PersonaDraft, PersonaEditor};
use super::{Arrival, Kind, Library, LibraryEvent, PersonaRequest};
use crate::portrait::PortraitId;

impl Library {
    /// Asks for the stored persona `id` to be read and opened in the editor.
    pub(super) fn edit_persona(&mut self, id: PersonaId, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            cx.emit(LibraryEvent::Persona(PersonaRequest::Edit(id)));
        }
    }

    /// Opens the editor on an empty new persona, which nothing stores until it is saved.
    pub(super) fn new_persona(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_new_persona(Arrival::FromList, window, cx);
    }

    /// Opens the editor on an empty new persona, which nothing stores until it is saved.
    /// Finishing leads where `arrival` says. Does nothing while another editor or an import is
    /// open.
    pub(crate) fn open_new_persona(
        &mut self,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blank = PersonaDraft {
            id: None,
            persona: PersonaFile {
                name: String::new(),
                persona: String::new(),
            },
            picture: None,
        };
        self.open_persona_draft(blank, arrival, window, cx);
    }

    /// Asks for a copy of the stored persona `id` to be read and opened in the editor.
    pub(super) fn duplicate_persona(&mut self, id: PersonaId, cx: &mut Context<Self>) {
        if !self.holds_editor_or_import() {
            cx.emit(LibraryEvent::Persona(PersonaRequest::Duplicate(id)));
        }
    }

    /// Opens the editor on the stored persona `id`, which reads as `persona` with the PNG
    /// `picture_png`, with the Name field ready. Finishing leads where `arrival` says: back to
    /// the list, or out of the Library. Does nothing while another editor or an import is open.
    pub(crate) fn open_persona_editor(
        &mut self,
        id: PersonaId,
        persona: PersonaFile,
        picture_png: Option<Vec<u8>>,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = PersonaDraft {
            id: Some(id),
            persona,
            picture: picture_png.map(shown_picture),
        };
        self.open_persona_draft(draft, arrival, window, cx);
    }

    /// Opens the editor on a copy `persona` of a persona, with its PNG `picture_png`, which
    /// nothing stores until it is saved. Does nothing while another editor or an import is open.
    pub(crate) fn open_persona_duplicate(
        &mut self,
        persona: PersonaFile,
        picture_png: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = PersonaDraft {
            id: None,
            persona,
            picture: picture_png.map(shown_picture),
        };
        self.open_persona_draft(draft, Arrival::FromList, window, cx);
    }

    fn open_persona_draft(
        &mut self,
        draft: PersonaDraft,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.holds_editor_or_import() {
            return;
        }
        self.switch_kind(Kind::Persona, window, cx);
        self.close_card_menu(cx);
        let form = cx.new(|cx| PersonaEditor::new(draft, window, cx));
        let subscription = self.subscribe_to_form(&form, window, cx);
        self.open_editor(
            EditorForm::Persona(form),
            arrival,
            None,
            subscription,
            window,
            cx,
        );
    }

    /// Records that the draft was stored as the persona `id`, leaves for where the save was
    /// headed, and lists `entries` as the save left them with the cursor on the persona.
    pub(crate) fn persona_saved(
        &mut self,
        id: PersonaId,
        entries: LibraryEntries,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(then) = self.finish_save() else {
            return;
        };
        self.leave(then, window, cx);
        self.load(Ok(entries), cx);
        self.select_card(&PortraitId::Persona(id), cx);
    }

    /// Keeps the editor open and says at its Name field why the name was refused, or at the foot
    /// of an editor that is not a persona's.
    pub(crate) fn persona_name_refused(
        &mut self,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refuse_save(
            |form, window, cx| match form {
                EditorForm::Persona(form) => {
                    form.update(cx, |form, cx| form.fail_name(message, window, cx));
                }
                other => other.fail(message, cx),
            },
            window,
            cx,
        );
    }
}
