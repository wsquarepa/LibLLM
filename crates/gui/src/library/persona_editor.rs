//! The persona editor's form: a Picture, a Name and a Description, and the draft they spell. The
//! description is both the persona's About in the detail panel and the text the model reads. A
//! picture chosen here is part of the draft, which only a save stores.

use std::sync::Arc;

use adamantine_core::persona::{PersonaFile, PersonaId};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Image,
    SharedString, Subscription, Window, prelude::*,
};
use gpui_component::input::{Escape, InputEvent, InputState};
use gpui_component::v_flex;

use super::draft_identity::{
    DraftErrors, DraftPicture, IdentitySelectors, StartingPicture, identity_header,
};
use super::editing::{EditorEvent, FooterSelectors, FormState, editor_error, editor_footer};
use crate::long_text::{ExpandLongText, LongTextEvent, LongTextField, LongTextSelectors};

pub const PERSONA_EDITOR_SELECTOR: &str = "persona-editor";
pub const PERSONA_EDITOR_NAME_SELECTOR: &str = "persona-editor-name";
pub const PERSONA_EDITOR_NAME_ERROR_SELECTOR: &str = "persona-editor-name-error";
/// The editor's Change picture…, which changes the draft's picture.
pub const PERSONA_EDITOR_PICTURE_SELECTOR: &str = "persona-editor-picture";
pub const PERSONA_EDITOR_PICTURE_ERROR_SELECTOR: &str = "persona-editor-picture-error";
pub const PERSONA_EDITOR_DESCRIPTION_SELECTOR: &str = "persona-editor-description";
pub const PERSONA_EDITOR_ERROR_SELECTOR: &str = "persona-editor-error";
pub const PERSONA_EDITOR_CANCEL_SELECTOR: &str = "persona-editor-cancel";
pub const PERSONA_EDITOR_SAVE_SELECTOR: &str = "persona-editor-save";

const DESCRIPTION_EXPAND_SELECTOR: &str = "persona-editor-description-expand";
const FOOTER_SELECTORS: FooterSelectors = FooterSelectors {
    cancel: PERSONA_EDITOR_CANCEL_SELECTOR,
    save: PERSONA_EDITOR_SAVE_SELECTOR,
};
const DESCRIPTION_SELECTORS: LongTextSelectors = LongTextSelectors::new(
    PERSONA_EDITOR_DESCRIPTION_SELECTOR,
    DESCRIPTION_EXPAND_SELECTOR,
);
const IDENTITY_SELECTORS: IdentitySelectors = IdentitySelectors {
    picture: PERSONA_EDITOR_PICTURE_SELECTOR,
    name: PERSONA_EDITOR_NAME_SELECTOR,
    name_error: PERSONA_EDITOR_NAME_ERROR_SELECTOR,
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

/// What a save stores: the persona, and a picture chosen in the editor as PNG bytes, which
/// replaces the stored one. Without one the stored picture stays. `id` is the stored persona to
/// overwrite, or `None` to store a new one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PersonaSave {
    pub(crate) id: Option<PersonaId>,
    pub(crate) persona: PersonaFile,
    pub(crate) picture_png: Option<Vec<u8>>,
}

pub struct PersonaEditor {
    id: Option<PersonaId>,
    /// The persona as it started, which the form is compared with to tell whether it changed.
    original: PersonaFile,
    picture: DraftPicture,
    name: Entity<InputState>,
    description: Entity<LongTextField>,
    errors: DraftErrors,
    _subscriptions: Vec<Subscription>,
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
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Persona name"));
        name.update(cx, |name, cx| {
            name.set_value(persona.name.clone(), window, cx)
        });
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
        let subscriptions = vec![
            cx.subscribe(&name, |editor: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    editor.clear_errors(cx);
                }
            }),
            cx.subscribe(
                &description,
                |editor, _, event: &LongTextEvent, cx| match event {
                    LongTextEvent::Changed => editor.clear_errors(cx),
                    LongTextEvent::Resized => cx.notify(),
                    LongTextEvent::Blurred => {}
                },
            ),
        ];
        Self {
            id,
            original: persona,
            picture: DraftPicture::new(picture),
            name,
            description,
            errors: DraftErrors::default(),
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }

    /// The name the draft started with, or that it is a new persona when it started unnamed. The
    /// breadcrumb and the unsaved-changes guard use it.
    pub(super) fn title(&self) -> &str {
        if self.original.name.is_empty() {
            NEW_PERSONA_TITLE
        } else {
            &self.original.name
        }
    }

    /// The text the Name field holds.
    pub fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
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

    /// Why the last save refused the name.
    pub fn name_error(&self) -> Option<&str> {
        self.errors.name().map(SharedString::as_ref)
    }

    /// Why the last save was refused, unless it was the name.
    pub fn error(&self) -> Option<&str> {
        self.errors.form().map(SharedString::as_ref)
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.name(cx) != self.original.name
            || self.description(cx) != self.original.persona
            || self.picture.is_changed()
    }

    /// What the form spells.
    pub(super) fn draft(&self, cx: &App) -> PersonaSave {
        PersonaSave {
            id: self.id.clone(),
            persona: PersonaFile {
                name: self.name(cx),
                persona: self.description(cx),
            },
            picture_png: self.picture.png_to_store(),
        }
    }

    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.errors.fail(message);
        cx.notify();
    }

    /// Shows at the Name field why the name was refused, with the focus there to change it.
    pub(super) fn fail_name(
        &mut self,
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.collapse(window, cx);
        self.errors.fail_name(message);
        self.name.update(cx, |name, cx| name.focus(window, cx));
        cx.notify();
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

    fn clear_errors(&mut self, cx: &mut Context<Self>) {
        if self.errors.clear() {
            cx.notify();
        }
    }

    /// Leaves the expanded Description for the form. Returns whether it was expanded.
    pub(super) fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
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
                    &self.name,
                    &self.picture,
                    &self.errors,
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
            .when(expanded, |editor| {
                editor.capture_action(cx.listener(|editor, _: &Escape, window, cx| {
                    editor.collapse(window, cx);
                    cx.stop_propagation();
                }))
            })
            // The field toggles itself while it has the focus; anywhere else in the editor the
            // shortcut only collapses it.
            .on_action(cx.listener(|editor, _: &ExpandLongText, window, cx| {
                if !editor.collapse(window, cx) {
                    cx.propagate();
                }
            }))
            .child(body)
            .children(editor_error(
                PERSONA_EDITOR_ERROR_SELECTOR,
                self.errors.form().cloned(),
                cx,
            ))
            .child(editor_footer(
                FOOTER_SELECTORS,
                None,
                FormState::Editing,
                cx,
            ))
    }
}
