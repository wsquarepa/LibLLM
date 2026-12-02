//! The editor that opens in place inside the Library, and every way of leaving it. A draft that
//! changed is only left through the unsaved-changes guard.

use adamantine_core::text::error_chain;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Role, SharedString, Subscription, Window,
    div, prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, h_flex};
use uuid::Uuid;

use super::sampling_editor::{EditorEvent, PresetDraft, SamplingEditor};
use super::system_prompt_editor::{SystemPromptEditor, SystemPromptEditorStart, SystemPromptSaved};
use super::{Kind, Library, LibraryEvent, PresetRequest, SaveDraft, SystemPromptRequest};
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

enum Form {
    Sampling(Entity<SamplingEditor>),
    SystemPrompt(Entity<SystemPromptEditor>),
}

impl Form {
    fn kind(&self) -> Kind {
        match self {
            Self::Sampling(_) => Kind::SamplingPreset,
            Self::SystemPrompt(_) => Kind::SystemPrompt,
        }
    }

    fn title(&self, cx: &App) -> String {
        match self {
            Self::Sampling(form) => form.read(cx).title().to_owned(),
            Self::SystemPrompt(form) => form.read(cx).title().to_owned(),
        }
    }

    fn is_dirty(&self, cx: &App) -> bool {
        match self {
            Self::Sampling(form) => form.read(cx).is_dirty(cx),
            Self::SystemPrompt(form) => form.read(cx).is_dirty(cx),
        }
    }

    fn element(&self) -> AnyElement {
        match self {
            Self::Sampling(form) => form.clone().into_any_element(),
            Self::SystemPrompt(form) => form.clone().into_any_element(),
        }
    }

    fn fail(&self, message: String, cx: &mut App) {
        match self {
            Self::Sampling(form) => form.update(cx, |form, cx| form.fail(message, cx)),
            Self::SystemPrompt(form) => form.update(cx, |form, cx| form.fail(message, cx)),
        }
    }
}

pub(super) struct OpenEditor {
    form: Form,
    on_prompt_saved: Option<SystemPromptSaved>,
    arrival: Arrival,
    /// Where to go once the save in progress succeeds.
    after_save: Option<Leave>,
    /// Whether the unsaved-changes guard is open.
    asking: bool,
    _subscription: Subscription,
}

impl OpenEditor {
    fn saving_prompt(&self) -> bool {
        self.after_save.is_some() && matches!(self.form, Form::SystemPrompt(_))
    }

    /// Where Save, Cancel and Escape lead.
    fn finished(&self) -> Leave {
        self.arrival.finished()
    }
}

impl Library {
    /// The sampling preset editor, while it is open.
    pub fn sampling_editor(&self) -> Option<&Entity<SamplingEditor>> {
        match &self.editor.as_ref()?.form {
            Form::Sampling(form) => Some(form),
            Form::SystemPrompt(_) => None,
        }
    }

    /// The open editor's place in the Library, as its breadcrumb reads.
    pub fn breadcrumb(&self, cx: &App) -> Option<String> {
        let editor = self.editor.as_ref()?;
        Some(format!(
            "Library / {} / {}",
            editor.form.kind().label(),
            editor.form.title(cx)
        ))
    }

    pub(super) fn new_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_editor(PresetDraft::default(), Arrival::FromList, window, cx);
    }

    pub(super) fn edit_preset(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(preset) = self.presets.get(id).cloned() {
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
                let Some(preset) = self.presets.get(id).cloned() else {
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
        let subscription = cx.subscribe_in(&form, window, Self::editor_event);
        window.focus(&form.read(cx).name_focus(cx), cx);
        self.editor = Some(OpenEditor {
            form: Form::Sampling(form),
            on_prompt_saved: None,
            arrival,
            after_save: None,
            asking: false,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(crate) fn edit_system_prompt_from_outside(
        &mut self,
        start: SystemPromptEditorStart,
        on_saved: SystemPromptSaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.editor.is_some() || self.import.is_some() {
            return false;
        }
        self.switch_kind(Kind::SystemPrompt, window, cx);
        self.open_system_prompt_draft(start, Arrival::FromOutside, Some(on_saved), window, cx)
    }

    pub(super) fn open_system_prompt_draft(
        &mut self,
        start: SystemPromptEditorStart,
        arrival: Arrival,
        on_prompt_saved: Option<SystemPromptSaved>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.editor.is_some() || self.system_prompts.deleting {
            return false;
        }
        let Some((draft, builtin, usage)) = self.system_prompts.editor_draft(start) else {
            return false;
        };
        self.system_prompts
            .row_menu
            .update(cx, |menu, cx| menu.close(cx));
        let form = cx.new(|cx| SystemPromptEditor::new(draft, builtin, usage, window, cx));
        let subscription = cx.subscribe_in(&form, window, Self::editor_event);
        window.focus(&form.read(cx).initial_focus(cx), cx);
        self.editor = Some(OpenEditor {
            form: Form::SystemPrompt(form),
            on_prompt_saved,
            arrival,
            after_save: None,
            asking: false,
            _subscription: subscription,
        });
        cx.notify();
        true
    }

    fn editor_event<T>(
        &mut self,
        _: &Entity<T>,
        event: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(finished) = self.editor.as_ref().map(OpenEditor::finished) else {
            return;
        };
        match event {
            EditorEvent::Save => self.save_draft(finished, cx),
            EditorEvent::Cancel => self.request_leave(finished, window, cx),
        }
    }

    pub(crate) fn has_unsaved_draft(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.form.is_dirty(cx))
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
        if editor.asking || editor.saving_prompt() {
            return;
        }
        if !dirty {
            self.leave(leave, window, cx);
            return;
        }
        editor.asking = true;
        let name = editor.form.title(cx);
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
        if editor.saving_prompt() {
            return;
        }
        let request = match &editor.form {
            Form::Sampling(form) => match form.read(cx).draft(cx) {
                Ok(draft) => LibraryEvent::SamplingPreset(PresetRequest::Save(draft)),
                Err(error) => {
                    editor.form.fail(error_chain(&error), cx);
                    self.forget_held_import();
                    return;
                }
            },
            Form::SystemPrompt(form) => {
                let draft = form.read(cx).draft(cx);
                if draft.name.trim().is_empty() {
                    editor.form.fail(
                        adamantine_storage::error::DbError::BlankSystemPromptName.to_string(),
                        cx,
                    );
                    self.forget_held_import();
                    return;
                }
                form.update(cx, |form, cx| form.start_saving(cx));
                LibraryEvent::SystemPrompt(SystemPromptRequest::Save {
                    id: draft.id,
                    name: draft.name,
                    content: draft.content,
                })
            }
        };
        editor.after_save = Some(then);
        cx.emit(request);
    }

    pub(crate) fn system_prompt_saved(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_mut().filter(|editor| editor.saving_prompt()) else {
            return;
        };
        if let Some(then) = editor.after_save.take() {
            let callback = editor.on_prompt_saved.take();
            self.leave(then, window, cx);
            if let Some(callback) = callback {
                window.defer(cx, move |window, cx| callback(id, window, cx));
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

    pub(crate) fn draft_save_failed(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.after_save = None;
            editor.form.fail(message, cx);
        }
        self.forget_held_import();
    }

    /// Drops the editor and its draft.
    fn leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        self.editor = None;
        match leave {
            Leave::ToList => {
                self.detail_view = false;
                window.focus(self.items_focus(), cx);
            }
            Leave::CloseLibrary => cx.emit(LibraryEvent::Close),
            Leave::CloseWindow(target) => {
                window.focus(self.items_focus(), cx);
                cx.emit(LibraryEvent::CloseWindow(target));
            }
            Leave::OpenSettings(section, return_focus) => {
                window.focus(self.items_focus(), cx);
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
                                if let Some(finished) =
                                    library.editor.as_ref().map(OpenEditor::finished)
                                {
                                    let leave = if library.kind == Kind::SystemPrompt {
                                        finished
                                    } else {
                                        Leave::ToList
                                    };
                                    library.request_leave(leave, window, cx);
                                }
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
            .child(div().flex_1().min_h_0().child(editor.form.element()))
    }
}
