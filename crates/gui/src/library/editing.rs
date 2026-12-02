//! The editor that opens in place inside the Library, and every way of leaving it. A draft that
//! changed is only left through the unsaved-changes guard.

use adamantine_core::text::error_chain;
use gpui::{
    App, AppContext as _, Context, Entity, Role, SharedString, Subscription, Window, div,
    prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, h_flex};
use uuid::Uuid;

use super::sampling_editor::{EditorEvent, PresetDraft, SamplingEditor};
use super::{Kind, Library, LibraryEvent, PresetRequest, SaveDraft};
use crate::app_view::{CloseTarget, ReturnFocus};
use crate::confirm::{self, UnsavedChoice};
use crate::keyboard::LIBRARY_EDITOR_CONTEXT;
use crate::settings_modal::Section;

pub const EDITOR_BACK_SELECTOR: &str = "library-editor-back";
pub const BREADCRUMB_SELECTOR: &str = "library-breadcrumb";

/// Where the user is going when they leave an editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leave {
    ToList,
    CloseLibrary,
    CloseWindow(CloseTarget),
    /// Settings, which replaces every other dialog, handing the focus back as its caller asked.
    OpenSettings(Section, ReturnFocus),
    /// The Import view, for files dropped on the Library or a finished commit's result.
    Import,
}

/// Where the user reached an editor or the Import view from, which decides where finishing it
/// leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    /// From the Library's list, which finishing returns to.
    FromList,
    /// From outside the Library, which finishing closes.
    FromOutside,
}

impl Arrival {
    /// Where Save, Cancel, Escape or Back lead.
    pub(super) fn finished(self) -> Leave {
        match self {
            Self::FromList => Leave::ToList,
            Self::FromOutside => Leave::CloseLibrary,
        }
    }
}

/// What an editor asked for from outside the Library starts on.
pub(crate) enum EditorStart {
    Stored(Uuid),
    /// A draft that only a save stores.
    Unsaved(PresetDraft),
}

pub(super) struct OpenEditor {
    pub(super) form: Entity<SamplingEditor>,
    arrival: Arrival,
    /// Where to go once the save in progress succeeds.
    after_save: Option<Leave>,
    /// Whether the unsaved-changes guard is open.
    asking: bool,
    _subscription: Subscription,
}

impl OpenEditor {
    /// Where Save, Cancel and Escape lead.
    fn finished(&self) -> Leave {
        self.arrival.finished()
    }
}

impl Library {
    /// The sampling preset editor, while it is open.
    pub fn sampling_editor(&self) -> Option<&Entity<SamplingEditor>> {
        self.editor.as_ref().map(|editor| &editor.form)
    }

    /// The open editor's place in the Library, as its breadcrumb reads.
    pub fn breadcrumb(&self, cx: &App) -> Option<String> {
        let editor = self.editor.as_ref()?;
        Some(format!(
            "Library / {} / {}",
            Kind::SamplingPreset.label(),
            editor.form.read(cx).title()
        ))
    }

    pub(super) fn new_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_editor(PresetDraft::default(), Arrival::FromList, window, cx);
    }

    pub(super) fn edit_preset(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(preset) = self.presets.rows.get(id).cloned() {
            self.open_editor(preset.into(), Arrival::FromList, window, cx);
        }
    }

    /// Shows the Sampling presets and opens an editor on `start`, for a user who asked for it
    /// from outside the Library. A preset that is not stored leaves the list showing.
    pub(crate) fn edit_preset_from_outside(
        &mut self,
        start: EditorStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_kind(Kind::SamplingPreset, window, cx);
        let draft = match start {
            EditorStart::Stored(id) => {
                let Some(preset) = self.presets.rows.get(id).cloned() else {
                    return;
                };
                self.select_preset(id, cx);
                preset.into()
            }
            EditorStart::Unsaved(draft) => draft,
        };
        self.open_editor(draft, Arrival::FromOutside, window, cx);
    }

    fn open_editor(
        &mut self,
        draft: PresetDraft,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_some() {
            return;
        }
        self.presets.settle(cx);
        let form = cx.new(|cx| SamplingEditor::new(draft, window, cx));
        let subscription = cx.subscribe_in(
            &form,
            window,
            |library, _, event: &EditorEvent, window, cx| {
                let Some(finished) = library.editor.as_ref().map(OpenEditor::finished) else {
                    return;
                };
                match event {
                    EditorEvent::Save => library.save_draft(finished, cx),
                    EditorEvent::Cancel => library.request_leave(finished, window, cx),
                }
            },
        );
        window.focus(&form.read(cx).name_focus(cx), cx);
        self.editor = Some(OpenEditor {
            form,
            arrival,
            after_save: None,
            asking: false,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(crate) fn has_unsaved_draft(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.form.read(cx).is_dirty(cx))
    }

    /// Answers the dialog's own dismissal: whether the Library may close now. With an editor
    /// open it may not, and Escape leaves the editor instead.
    pub(crate) fn dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.editor.as_ref().map(OpenEditor::finished) {
            Some(finished) => {
                self.request_leave(finished, window, cx);
                false
            }
            None => self.dismiss_import(window, cx),
        }
    }

    /// Leaves the editor for `leave`, asking first if the draft changed.
    pub(crate) fn request_leave(
        &mut self,
        leave: Leave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dirty = self.has_unsaved_draft(cx);
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.asking {
            return;
        }
        if !dirty {
            self.leave(leave, window, cx);
            return;
        }
        editor.asking = true;
        let name = editor.form.read(cx).title().to_owned();
        let library = cx.weak_entity();
        confirm::unsaved_changes(&name, window, cx, move |choice, window, cx| {
            library
                .update(cx, |library, cx| {
                    library.answered(choice, leave, window, cx)
                })
                .ok();
        });
    }

    fn answered(
        &mut self,
        choice: UnsavedChoice,
        leave: Leave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.editor.as_mut() {
            editor.asking = false;
        }
        match choice {
            UnsavedChoice::Save => self.save_draft(leave, cx),
            UnsavedChoice::Discard => self.leave(leave, window, cx),
            UnsavedChoice::Cancel => self.forget_held_import(),
        }
    }

    /// Asks for the draft to be stored, and goes to `then` once it is. A draft that cannot be
    /// saved stays open and says why, and the import it held back is dropped, as Cancel drops
    /// it.
    fn save_draft(&mut self, then: Leave, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        match editor.form.read(cx).draft(cx) {
            Ok(draft) => {
                editor.after_save = Some(then);
                cx.emit(LibraryEvent::SamplingPreset(PresetRequest::Save(draft)));
            }
            Err(error) => {
                let message = error_chain(&error);
                editor.form.update(cx, |form, cx| form.fail(message, cx));
                self.forget_held_import();
            }
        }
    }

    /// Records that the draft was stored under `id`, and leaves for where the save was headed.
    pub(crate) fn preset_saved(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(then) = self
            .editor
            .as_mut()
            .and_then(|editor| editor.after_save.take())
        else {
            return;
        };
        self.select_preset(id, cx);
        self.leave(then, window, cx);
    }

    pub(crate) fn preset_save_failed(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.after_save = None;
            editor.form.update(cx, |form, cx| form.fail(message, cx));
        }
        self.forget_held_import();
    }

    /// Drops the editor and its draft.
    fn leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        self.editor = None;
        match leave {
            Leave::ToList => {
                self.detail_view = false;
                window.focus(&self.presets.rows.focus, cx);
            }
            Leave::CloseLibrary => cx.emit(LibraryEvent::Close),
            Leave::CloseWindow(target) => {
                window.focus(&self.presets.rows.focus, cx);
                cx.emit(LibraryEvent::CloseWindow(target));
            }
            Leave::OpenSettings(section, return_focus) => {
                window.focus(&self.presets.rows.focus, cx);
                cx.emit(LibraryEvent::OpenSettings(section, return_focus));
            }
            Leave::Import => self.import_held(window, cx),
        }
        cx.notify();
    }

    /// The editor with its header, which takes the whole of the modal.
    pub(super) fn editor_view(
        &self,
        editor: &OpenEditor,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let breadcrumb: SharedString = self.breadcrumb(cx).unwrap_or_default().into();
        let header = h_flex()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| EDITOR_BACK_SELECTOR.to_owned())
                    .child(
                        Button::new(EDITOR_BACK_SELECTOR)
                            .small()
                            .ghost()
                            .icon(IconName::ArrowLeft)
                            .label("Back")
                            .on_click(cx.listener(|library, _, window, cx| {
                                library.request_leave(Leave::ToList, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("library-breadcrumb")
                    .debug_selector(|| BREADCRUMB_SELECTOR.to_owned())
                    .role(Role::Label)
                    .aria_label(breadcrumb.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(breadcrumb),
            )
            .child(self.close_button(cx.theme().foreground, cx));
        gpui_component::v_flex()
            .key_context(LIBRARY_EDITOR_CONTEXT)
            .on_action(cx.listener(|library, _: &SaveDraft, _, cx| {
                if let Some(finished) = library.editor.as_ref().map(OpenEditor::finished) {
                    library.save_draft(finished, cx);
                }
            }))
            .size_full()
            .gap(super::GAP)
            .child(header)
            .child(div().flex_1().min_h_0().child(editor.form.clone()))
    }
}
