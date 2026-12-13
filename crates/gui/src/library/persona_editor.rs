//! The persona editor's form: a Picture, a Name and a Description, and the draft they spell. The
//! description is both the persona's About in the detail panel and the text the model reads. A
//! picture chosen here is part of the draft, which only a save stores.

use std::sync::Arc;

use adamantine_core::persona::{PersonaFile, PersonaId};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Image, SharedString, Subscription, Window,
    prelude::*,
};
use gpui_component::v_flex;

use super::draft_identity::{
    DraftPicture, IdentitySelectors, RoleSave, StartingPicture, identity_header,
};
use super::editor::{DraftHead, EditorEvent, EditorId, LibraryEditor, Refusal, editor_footer};
use super::{Kind, LibraryEvent, PersonaRequest};
use crate::long_text::{LongTextEvent, LongTextField, LongTextSelectors};

pub const PERSONA_EDITOR_SELECTOR: &str = "persona-editor";
/// The editor's Change picture…, which changes the draft's picture.
pub const PERSONA_EDITOR_PICTURE_SELECTOR: &str = "persona-editor-picture";
pub const PERSONA_EDITOR_PICTURE_ERROR_SELECTOR: &str = "persona-editor-picture-error";
pub const PERSONA_EDITOR_DESCRIPTION_SELECTOR: &str = "persona-editor-description";

const DESCRIPTION_EXPAND_SELECTOR: &str = "persona-editor-description-expand";
const DESCRIPTION_SELECTORS: LongTextSelectors = LongTextSelectors::new(
    PERSONA_EDITOR_DESCRIPTION_SELECTOR,
    DESCRIPTION_EXPAND_SELECTOR,
);
const IDENTITY_SELECTORS: IdentitySelectors = IdentitySelectors {
    picture: PERSONA_EDITOR_PICTURE_SELECTOR,
    picture_error: PERSONA_EDITOR_PICTURE_ERROR_SELECTOR,
};
const NEW_PERSONA_TITLE: &str = "New persona";

/// What the editor opens on: a persona and the picture shown for it. `id` is the stored persona
/// it edits, or `None` for a new one that only a save stores, with its `picture`.
pub(crate) struct PersonaDraft {
    pub(crate) id: Option<PersonaId>,
    pub(crate) persona: PersonaFile,
    pub(crate) picture: Option<StartingPicture>,
}

pub(crate) type PersonaSave = RoleSave<PersonaId>;

pub struct PersonaEditor {
    id: Option<PersonaId>,
    /// The persona as it started or was last stored, which the form is compared with to tell
    /// whether it changed.
    original: PersonaFile,
    picture: DraftPicture,
    head: DraftHead,
    description: Entity<LongTextField>,
    _description_events: Subscription,
}

impl EventEmitter<EditorEvent> for PersonaEditor {}

impl PersonaEditor {
    /// A form that starts as `draft` and is unchanged until the user changes it.
    pub(super) fn new(draft: PersonaDraft, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let PersonaDraft {
            id,
            persona,
            picture,
        } = draft;
        let head = DraftHead::new(&persona.name, NEW_PERSONA_TITLE, "Persona name", window, cx);
        let description = cx.new(|cx| {
            LongTextField::new(
                &persona.persona,
                "Description",
                DESCRIPTION_SELECTORS,
                None,
                window,
                cx,
            )
        });
        let description_events =
            cx.subscribe(
                &description,
                |editor: &mut Self, _, event, cx| match event {
                    LongTextEvent::Changed => {
                        editor.head.clear();
                        cx.notify();
                    }
                    LongTextEvent::Resized => cx.notify(),
                    LongTextEvent::Blurred => {}
                },
            );
        Self {
            id,
            original: persona,
            picture: DraftPicture::new(picture),
            head,
            description,
            _description_events: description_events,
        }
    }

    /// The text the Description field holds.
    pub fn description(&self, cx: &App) -> String {
        self.description.read(cx).value(cx)
    }

    /// The live token count under the Description field.
    pub fn token_line(&self, cx: &App) -> String {
        self.description.read(cx).token_line(cx)
    }

    /// Whether the Description field fills the editor.
    pub fn description_expanded(&self, cx: &App) -> bool {
        self.description.read(cx).is_expanded()
    }

    /// The picture the draft shows: the one chosen in the editor, else the stored one.
    pub fn picture(&self) -> Option<&Arc<Image>> {
        self.picture.shown()
    }

    /// Why the last picture chosen in the editor could not be used.
    pub fn picture_error(&self) -> Option<&str> {
        self.picture.error().map(SharedString::as_ref)
    }

    /// What the form spells.
    fn draft(&self, cx: &App) -> PersonaSave {
        PersonaSave {
            id: self.id.clone(),
            document: PersonaFile {
                name: self.head.name(cx),
                persona: self.description(cx),
            },
            picture_png: self.picture.png_to_store(),
        }
    }

    /// Shows the picture chosen for the draft: `Ok(None)` when the user chose no file, or why
    /// the file could not be used.
    pub(super) fn picture_chosen(
        &mut self,
        chosen: Result<Option<Vec<u8>>, String>,
        cx: &mut Context<Self>,
    ) {
        self.picture.chosen(chosen);
        cx.notify();
    }

    fn choose_picture(&mut self, cx: &mut Context<Self>) {
        self.picture.start_choosing();
        cx.emit(EditorEvent::ChoosePicture);
        cx.notify();
    }
}

impl LibraryEditor for PersonaEditor {
    const KIND: Kind = Kind::Persona;

    type Stored = PersonaSave;

    fn head(&self) -> &DraftHead {
        &self.head
    }

    fn head_mut(&mut self) -> &mut DraftHead {
        &mut self.head
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.head.name(cx) != self.original.name
            || self.description(cx) != self.original.persona
            || self.picture.is_changed()
    }

    fn save(
        &mut self,
        editor: EditorId,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<LibraryEvent, Refusal> {
        let request = PersonaRequest::Save(editor, Box::new(self.draft(cx)));
        Ok(LibraryEvent::Persona(request))
    }

    fn continue_on(&mut self, stored: PersonaSave) {
        self.head.stored_as(&stored.document.name);
        self.id = stored.id;
        self.original = stored.document;
        self.picture.continue_on(stored.picture_png);
    }

    fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.description
            .update(cx, |field, cx| field.collapse(window, cx))
    }
}

impl Render for PersonaEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.description_expanded(cx);
        let body = if expanded {
            v_flex()
                .flex_1()
                .min_h_0()
                .child(self.description.clone())
                .into_any_element()
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .overflow_y_hidden()
                .gap_3()
                .child(identity_header(
                    &self.original.name,
                    &self.head,
                    &self.picture,
                    IDENTITY_SELECTORS,
                    Self::choose_picture,
                    cx,
                ))
                .child(self.description.clone())
                .into_any_element()
        };
        v_flex()
            .debug_selector(|| PERSONA_EDITOR_SELECTOR.to_owned())
            .size_full()
            .gap_3()
            .child(body)
            .children(self.head.error_line(cx))
            .child(editor_footer(None, cx))
    }
}
