//! The persona editor's form: a Picture, a Name and a Description, and the draft they spell. The
//! description is both the persona's About in the detail panel and the text the model reads. A
//! picture chosen here is part of the draft, which only a save stores.

use std::sync::Arc;

use adamantine_core::persona::{PersonaFile, PersonaId};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Image,
    ImageFormat, Pixels, SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::character_editor::alert;
use super::detail::marked;
use super::editing::{EditorEvent, FooterSelectors, FormState, editor_error, editor_footer};
use crate::dialog_controls::labelled_button;
use crate::long_text::{ExpandLongText, LongTextEvent, LongTextField, LongTextSelectors};
use crate::portrait::{MonogramText, rounded_portrait};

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
const DESCRIPTION_SELECTORS: LongTextSelectors = LongTextSelectors {
    field: PERSONA_EDITOR_DESCRIPTION_SELECTOR,
    expand: DESCRIPTION_EXPAND_SELECTOR,
};
const PICTURE_WIDTH: Pixels = px(80.);
const NEW_PERSONA_TITLE: &str = "New persona";

/// What the editor opens on: a persona and the picture shown for it. `id` is the stored persona
/// it edits, or `None` for a new one that only a save stores, with its `picture`.
pub(crate) struct PersonaDraft {
    pub(crate) id: Option<PersonaId>,
    pub(crate) persona: PersonaFile,
    pub(crate) picture: Option<Arc<Image>>,
}

/// What a save stores: the persona, and a picture chosen in the editor as PNG bytes, which
/// replaces the stored one. Without one the stored picture stays. `id` is the stored persona to
/// overwrite, or `None` to store a new one.
#[derive(Clone, Debug)]
pub(crate) struct PersonaSave {
    pub(crate) id: Option<PersonaId>,
    pub(crate) persona: PersonaFile,
    pub(crate) picture_png: Option<Vec<u8>>,
}

pub struct PersonaEditor {
    id: Option<PersonaId>,
    /// The persona as it started, which the form is compared with to tell whether it changed.
    original: PersonaFile,
    stored_picture: Option<Arc<Image>>,
    /// The picture chosen in the editor, which a save stores.
    chosen_picture: Option<Arc<Image>>,
    /// Whether a picture is being chosen, which the file dialog and its conversion take.
    choosing_picture: bool,
    picture_error: Option<SharedString>,
    name: Entity<InputState>,
    description: Entity<LongTextField>,
    /// Why the last save was refused, shown at the foot, unless it was the name.
    error: Option<SharedString>,
    /// Why the last save refused the name, shown at the Name field.
    name_error: Option<SharedString>,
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
            stored_picture: picture,
            chosen_picture: None,
            choosing_picture: false,
            picture_error: None,
            name,
            description,
            error: None,
            name_error: None,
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
        self.chosen_picture
            .as_ref()
            .or(self.stored_picture.as_ref())
    }

    /// Why the last picture chosen in the editor could not be used.
    pub fn picture_error(&self) -> Option<&str> {
        self.picture_error.as_deref()
    }

    /// Why the last save refused the name.
    pub fn name_error(&self) -> Option<&str> {
        self.name_error.as_deref()
    }

    /// Why the last save was refused, unless it was the name.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        self.name(cx) != self.original.name
            || self.description(cx) != self.original.persona
            || self.chosen_picture.is_some()
    }

    /// What the form spells.
    pub(super) fn draft(&self, cx: &App) -> PersonaSave {
        // A new persona has no stored picture to keep, so the one it started with is stored.
        let started_with = self
            .id
            .is_none()
            .then_some(self.stored_picture.as_ref())
            .flatten();
        PersonaSave {
            id: self.id.clone(),
            persona: PersonaFile {
                name: self.name(cx),
                persona: self.description(cx),
            },
            picture_png: self
                .chosen_picture
                .as_ref()
                .or(started_with)
                .map(|picture| picture.bytes.clone()),
        }
    }

    pub(super) fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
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
        self.name_error = Some(message.into());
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
        self.choosing_picture = false;
        match chosen {
            Ok(Some(png)) => {
                self.chosen_picture = Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)));
            }
            Ok(None) => {}
            Err(message) => self.picture_error = Some(message.into()),
        }
        cx.notify();
    }

    fn choose_picture(&mut self, cx: &mut Context<Self>) {
        self.choosing_picture = true;
        self.picture_error = None;
        cx.emit(EditorEvent::ChoosePicture);
        cx.notify();
    }

    fn clear_errors(&mut self, cx: &mut Context<Self>) {
        let cleared = self.error.take().is_some() | self.name_error.take().is_some();
        if cleared {
            cx.notify();
        }
    }

    /// Leaves the expanded Description for the form. Returns whether it was expanded.
    pub(super) fn collapse(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.description
            .update(cx, |field, cx| field.collapse(window, cx))
    }

    fn identity(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let picture = rounded_portrait(
            &self.original.name,
            self.picture().cloned(),
            PICTURE_WIDTH,
            cx.theme().radius,
            MonogramText::scaled(PICTURE_WIDTH),
        );
        let change_picture = marked(
            PERSONA_EDITOR_PICTURE_SELECTOR,
            labelled_button(
                PERSONA_EDITOR_PICTURE_SELECTOR,
                Some(IconName::Image),
                "Change picture\u{2026}",
                None,
            )
            .disabled(self.choosing_picture)
            .on_click(cx.listener(|editor, _, _, cx| editor.choose_picture(cx))),
        );
        let name = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_sm().child("Name"))
            .child(marked(
                PERSONA_EDITOR_NAME_SELECTOR,
                Input::new(&self.name).aria_label("Name"),
            ))
            .children(self.name_error.clone().map(|error| {
                alert(PERSONA_EDITOR_NAME_ERROR_SELECTOR, error, cx).into_any_element()
            }));
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_4()
                    .items_start()
                    .child(
                        v_flex()
                            .gap_2()
                            .items_start()
                            .child(picture)
                            .child(change_picture),
                    )
                    .child(name),
            )
            .children(self.picture_error.clone().map(|error| {
                alert(PERSONA_EDITOR_PICTURE_ERROR_SELECTOR, error, cx).into_any_element()
            }))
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
                .child(self.identity(cx))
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
                self.error.clone(),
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
