//! The editor that opens in place inside the Library, and every way of leaving it. A draft that
//! changed is only left through the unsaved-changes guard.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, Role, SharedString, Subscription, Window, div,
    prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, h_flex};
use uuid::Uuid;

use super::editor::{DraftHead, EditorEvent, EditorForm, EditorId, LibraryEditor, Refusal};
use super::global_preset_list::{GlobalDraft, LibraryPreset};
use super::regex_editor::{RegexDraft, RegexEditor};
use super::row_list::{Row, RowList};
use super::sampling_editor::{PresetDraft, SamplingEditor};
use super::system_prompt_editor::{SystemPromptEditor, SystemPromptEditorStart};
use super::{Kind, Library, LibraryEvent, SaveDraft, ThemeDraftRequest};
use crate::app_view::{AppView, feedback};
use crate::confirm::{self, UnsavedChoice};
use crate::keyboard::LIBRARY_EDITOR_CONTEXT;
use crate::long_text::ExpandLongText;
use crate::settings_modal::Section;

pub const EDITOR_BACK_SELECTOR: &str = "library-editor-back";
pub const BREADCRUMB_SELECTOR: &str = "library-breadcrumb";

/// The title of the toast about a draft that was not stored after its editor is gone, which it only
/// is when the Library was closed under a running save: every way out of an editor waits for one.
pub(crate) const DRAFT_NOT_SAVED: &str = "Could not save the draft";

/// Opens an editor with `open`, which fills it from the rows, once they show every change asked
/// for before: a draft of a row that a change under way replaces would put the old one back.
pub(super) fn open_once_stored(
    cx: &mut Context<Library>,
    open: impl Fn(&mut Library, &mut Window, &mut Context<Library>) + 'static,
) {
    cx.emit(LibraryEvent::OnceStored(Rc::new(open)));
}

/// Where the user is going when they leave an editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leave {
    ToList,
    CloseLibrary,
    CloseWindow,
    /// Settings, which replaces every other dialog.
    OpenSettings(Section),
    /// The Import view, for files dropped on the Library or a finished commit's result.
    Import,
}

/// Where the user reached an editor or the Import view from, which decides where finishing it
/// leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrival {
    /// From the Library's list, which finishing returns to.
    List,
    /// From outside the Library, which finishing closes.
    Outside,
    /// From this section of Settings, which finishing opens again.
    Settings(Section),
}

impl Arrival {
    /// Where Save, Cancel and Escape lead; Back always leads to the list.
    pub(super) fn finished(self) -> Leave {
        match self {
            Self::List => Leave::ToList,
            Self::Outside => Leave::CloseLibrary,
            Self::Settings(section) => Leave::OpenSettings(section),
        }
    }
}

/// Tells whoever opened an editor from outside the Library the UUID its draft is stored under,
/// each time it is stored.
pub type OnSaved = Rc<dyn Fn(&mut AppView, Uuid, &mut Window, &mut Context<AppView>)>;

/// What an editor asked for from outside the Library starts on.
pub(crate) enum EditorStart {
    Stored(Uuid),
    /// A draft that only a save stores.
    Unsaved(PresetDraft),
}

/// Why an editor asked for from outside the Library did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditorRefused {
    /// The Library holds an editor or an import that the request must not replace.
    Busy,
    /// The list the object is in could not be read.
    NotListed,
    /// The preset is one that cannot be changed.
    Locked,
    /// The object the request names is no longer stored.
    NotStored,
}

/// What an open editor waits for.
enum Progress {
    /// Nothing: the user works on the draft.
    Editing,
    /// The unsaved-changes guard, which asks what to do with the changed draft.
    Asking,
    /// The answer to a save, until which the editor stays open. The form goes on taking input:
    /// what it holds beyond what was sent is an unsaved change once the save ends.
    Saving {
        /// Where to go once the draft is stored.
        then: Leave,
        /// The last way out asked for meanwhile, taken in place of `then`, and through the
        /// unsaved-changes guard when the form still holds something to lose.
        leaving: Option<Leave>,
    },
}

pub(super) struct OpenEditor {
    form: Box<dyn EditorForm>,
    arrival: Arrival,
    on_saved: Option<OnSaved>,
    progress: Progress,
    _subscription: Subscription,
}

/// The row of the stored object `id`, which an editor asked for from outside the Library opens on.
fn stored_row<T: Row>(rows: &RowList<T>, id: Uuid) -> Result<&T, EditorRefused> {
    if rows.count().is_none() {
        return Err(EditorRefused::NotListed);
    }
    rows.get(id).ok_or(EditorRefused::NotStored)
}

impl OpenEditor {
    pub(super) fn saving(&self) -> bool {
        matches!(self.progress, Progress::Saving { .. })
    }

    /// Where Save, Cancel and Escape lead.
    fn finished(&self) -> Leave {
        self.arrival.finished()
    }
}

impl Library {
    /// The form of the open editor, while it is an `E`.
    pub fn editor<E: 'static>(&self) -> Option<Entity<E>> {
        self.editor.as_ref()?.form.view().downcast().ok()
    }

    /// The title, name and refusal of the open editor's draft.
    pub fn draft_head<'a>(&self, cx: &'a App) -> Option<&'a DraftHead> {
        Some(self.editor.as_ref()?.form.head(cx))
    }

    /// The open editor's place in the Library, as its breadcrumb reads.
    pub fn breadcrumb(&self, cx: &App) -> Option<String> {
        let editor = self.editor.as_ref()?;
        Some(format!(
            "Library / {} / {}",
            editor.form.kind().label(),
            editor.form.head(cx).title()
        ))
    }

    /// Runs `open`, which a row asked for with [`LibraryEvent::OnceStored`]. An editor or import
    /// opened meanwhile stays as it is.
    pub(crate) fn open_stored(
        &mut self,
        open: &dyn Fn(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.holds_editor_or_import() {
            open(self, window, cx);
        }
    }

    pub(super) fn new_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_preset_draft(PresetDraft::default(), Arrival::List, window, cx);
    }

    pub(super) fn edit_preset(&mut self, id: Uuid, _: &mut Window, cx: &mut Context<Self>) {
        open_once_stored(cx, move |library, window, cx| {
            if let Some(preset) = library.presets.rows.get(id).cloned() {
                library.open_preset_draft(preset.into(), Arrival::List, window, cx);
            }
        });
    }

    pub(super) fn new_global_preset<T: LibraryPreset>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = GlobalDraft {
            id: None,
            preset: T::default(),
        };
        self.open_global_draft(draft, Arrival::List, window, cx);
    }

    pub(super) fn edit_global_preset<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        open_once_stored(cx, move |library, window, cx| {
            if let Some(entry) = T::shelf(library).rows.get(id).filter(|entry| !entry.locked) {
                let draft = GlobalDraft {
                    id: Some(id),
                    preset: entry.preset.clone(),
                };
                library.open_global_draft(draft, Arrival::List, window, cx);
            }
        });
    }

    /// Shows the presets of kind `T` and opens the editor on the stored preset `id`, for a user
    /// who asked for it from outside the Library, where finishing it leads back through
    /// `arrival`. An editor or import the Library already holds stays as it is, and a preset that
    /// is not stored or is locked leaves the list showing.
    pub(crate) fn edit_global_from_outside<T: LibraryPreset>(
        &mut self,
        id: Uuid,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        if self.holds_editor_or_import() {
            return Err(EditorRefused::Busy);
        }
        self.switch_kind(T::LIBRARY_KIND, window, cx);
        let entry = stored_row(&T::shelf(self).rows, id)?;
        if entry.locked {
            return Err(EditorRefused::Locked);
        }
        let draft = GlobalDraft {
            id: Some(id),
            preset: entry.preset.clone(),
        };
        self.select_global_preset::<T>(id, cx);
        self.open_global_draft(draft, arrival, window, cx);
        Ok(())
    }

    fn open_global_draft<T: LibraryPreset>(
        &mut self,
        draft: GlobalDraft<T>,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_editor(arrival, window, cx, |window, cx| {
            T::editor(draft, window, cx)
        });
    }

    pub(super) fn new_regex_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_regex_draft(RegexDraft::default(), window, cx);
    }

    pub(super) fn edit_regex_rule(&mut self, id: Uuid, _: &mut Window, cx: &mut Context<Self>) {
        open_once_stored(cx, move |library, window, cx| {
            if let Some(stored) = library.regex.stored(id) {
                library.open_regex_draft(stored.into(), window, cx);
            }
        });
    }

    /// Shows the Sampling presets and opens an editor on `start`, for a user who asked for it
    /// from outside the Library. A preset that is not stored leaves the list showing, and an
    /// editor or import the Library already holds stays as it is.
    pub(crate) fn edit_preset_from_outside(
        &mut self,
        start: EditorStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        if self.holds_editor_or_import() {
            return Err(EditorRefused::Busy);
        }
        self.switch_kind(Kind::SamplingPreset, window, cx);
        let draft = match start {
            EditorStart::Stored(id) => {
                let preset = stored_row(&self.presets.rows, id)?.clone();
                self.select_preset(id, cx);
                preset.into()
            }
            EditorStart::Unsaved(draft) => draft,
        };
        self.open_preset_draft(draft, Arrival::Outside, window, cx);
        Ok(())
    }

    fn open_preset_draft(
        &mut self,
        draft: PresetDraft,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_editor(arrival, window, cx, |window, cx| {
            SamplingEditor::new(draft, window, cx)
        });
    }

    fn open_regex_draft(&mut self, draft: RegexDraft, window: &mut Window, cx: &mut Context<Self>) {
        self.open_editor(Arrival::List, window, cx, |window, cx| {
            RegexEditor::new(draft, window, cx)
        });
    }

    pub(crate) fn edit_system_prompt_from_outside(
        &mut self,
        start: SystemPromptEditorStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        if self.holds_editor_or_import() {
            return Err(EditorRefused::Busy);
        }
        self.switch_kind(Kind::SystemPrompt, window, cx);
        self.open_system_prompt_draft(start, Arrival::Outside, window, cx)
    }

    pub(super) fn open_system_prompt_draft(
        &mut self,
        start: SystemPromptEditorStart,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), EditorRefused> {
        if self.holds_editor_or_import() {
            return Err(EditorRefused::Busy);
        }
        if self.system_prompts.rows.count().is_none()
            && !matches!(start, SystemPromptEditorStart::New)
        {
            return Err(EditorRefused::NotListed);
        }
        let draft = self
            .system_prompts
            .editor_draft(start)
            .ok_or(EditorRefused::NotStored)?;
        self.open_editor(arrival, window, cx, |window, cx| {
            SystemPromptEditor::new(draft, window, cx)
        });
        Ok(())
    }

    /// Opens the editor that `build` makes, in the section of its kind, with the focus in it.
    /// Finishing it leads where `arrival` says. Returns whether it opened: an editor or import
    /// the Library already holds stays as it is.
    pub(super) fn open_editor<E: LibraryEditor>(
        &mut self,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
        build: impl FnOnce(&mut Window, &mut Context<E>) -> E,
    ) -> bool {
        if self.holds_editor_or_import() {
            return false;
        }
        self.switch_kind(E::KIND, window, cx);
        self.settle_lists(cx);
        let form = cx.new(|cx| build(window, cx));
        let subscription = cx.subscribe_in(&form, window, Self::editor_asked);
        window.focus(&form.read(cx).initial_focus(cx), cx);
        form.update(cx, |form, cx| form.opened(cx));
        self.editor = Some(OpenEditor {
            form: Box::new(form),
            arrival,
            on_saved: None,
            progress: Progress::Editing,
            _subscription: subscription,
        });
        cx.notify();
        true
    }

    /// Carries out what the open editor's form asks for, as Save or Cancel.
    fn editor_asked<E: LibraryEditor>(
        &mut self,
        form: &Entity<E>,
        event: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(finished) = self.editor.as_ref().map(OpenEditor::finished) else {
            return;
        };
        match event {
            EditorEvent::Save => self.save_draft(finished, window, cx),
            EditorEvent::Cancel => self.request_leave(finished, window, cx),
            EditorEvent::Preview(theme) => cx.emit(LibraryEvent::ThemeDraft(
                ThemeDraftRequest::Preview(theme.clone()),
            )),
            EditorEvent::Reload => self.reload_theme_draft(window, cx),
            EditorEvent::ChoosePicture => {
                cx.emit(LibraryEvent::ChooseDraftPicture(form.entity_id()));
            }
            EditorEvent::TurnPrompt(wanted) => {
                cx.emit(LibraryEvent::TurnPromptPreview(wanted.clone()));
            }
        }
    }

    /// Makes the editor just opened tell `on_saved` what it stores.
    pub(crate) fn tell_when_saved(&mut self, on_saved: Option<OnSaved>) {
        if let Some(editor) = &mut self.editor {
            editor.on_saved = on_saved;
        }
    }

    /// What `editor` tells that it was stored, while it is open.
    pub(crate) fn on_saved(&self, editor: EditorId) -> Option<OnSaved> {
        let open = self.editor.as_ref()?;
        open.on_saved.clone().filter(|_| open.form.id() == editor)
    }

    /// Whether an editor or the Import view is open, which a request from outside the Library to
    /// show another list or editor must not replace.
    pub(crate) fn holds_editor_or_import(&self) -> bool {
        self.editor.is_some() || self.import.is_some()
    }

    /// Whether leaving the open editor now would lose its draft, or the answer to its save.
    pub(crate) fn has_unsaved_draft(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.saving() || editor.form.is_dirty(cx))
    }

    /// Answers the dialog's own dismissal: whether the Library may close now. With an editor
    /// open it may not, and Escape leaves the editor instead.
    pub(crate) fn dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &self.editor else {
            return self.dismiss_import(window, cx);
        };
        let finished = editor.finished();
        if !editor.form.collapse(window, cx) {
            self.request_leave(finished, window, cx);
        }
        false
    }

    /// Whether the window closes once the save that runs has ended, unless that leaves something
    /// to save.
    pub(crate) fn saves_to_close_window(&self) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            matches!(
                editor.progress,
                Progress::Saving { then, leaving }
                    if leaving.unwrap_or(then) == Leave::CloseWindow
            )
        })
    }

    /// Leaves the editor for `leave`, asking first if the draft changed. While a save runs, it
    /// is left once that ends.
    pub(crate) fn request_leave(
        &mut self,
        leave: Leave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        match &mut editor.progress {
            Progress::Editing => {}
            Progress::Asking => return,
            Progress::Saving { leaving, .. } => {
                *leaving = Some(leave);
                return;
            }
        }
        if !editor.form.is_dirty(cx) {
            self.leave(leave, window, cx);
            return;
        }
        let name = editor.form.head(cx).title().to_owned();
        let library = cx.weak_entity();
        editor.progress = Progress::Asking;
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
            editor.progress = Progress::Editing;
        }
        match choice {
            UnsavedChoice::Save => self.save_draft(leave, window, cx),
            UnsavedChoice::Discard => self.leave(leave, window, cx),
            UnsavedChoice::Cancel => self.forget_held_import(),
        }
    }

    /// Asks for the draft to be stored, and goes to `then` once it is. A draft that cannot be
    /// saved stays open and says why, and the import it held back is dropped, as Cancel drops
    /// it.
    fn save_draft(&mut self, then: Leave, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if !matches!(editor.progress, Progress::Editing) {
            return;
        }
        match editor.form.save(window, cx) {
            Ok(request) => {
                editor.progress = Progress::Saving {
                    then,
                    leaving: None,
                };
                cx.emit(request);
            }
            Err(refusal) => {
                editor.form.refuse(refusal, window, cx);
                self.forget_held_import();
            }
        }
    }

    /// Records that the draft of `editor` was stored as `stored`, and leaves it for where the save
    /// was headed or the way out asked for while it ran, with the cursor on what `select` selects.
    /// A form that holds more than was sent, or still waits for a picture, stays open on the stored
    /// object, with the rest as an unsaved change. Once that editor is gone it changes nothing.
    pub(crate) fn saved<E: LibraryEditor>(
        &mut self,
        editor: EditorId,
        stored: E::Stored,
        select: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((form, (then, leaving))) = self.editor::<E>().zip(self.end_save(editor)) else {
            return;
        };
        form.update(cx, |form, cx| {
            form.continue_on(stored);
            cx.notify();
        });
        if form.read(cx).is_dirty(cx) {
            let finished = self.editor.as_ref().map(OpenEditor::finished);
            let left_by_saving = Some(then).filter(|then| Some(*then) != finished);
            self.keep_editing(leaving.or(left_by_saving), window, cx);
        } else {
            select(self, window, cx);
            self.leave(leaving.unwrap_or(then), window, cx);
        }
    }

    /// Says inside `editor` why its draft was not stored, and keeps it open without the import the
    /// save held back. Once that editor is gone, a toast says why.
    pub(crate) fn refused(
        &mut self,
        editor: EditorId,
        refusal: Refusal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, leaving)) = self.end_save(editor) else {
            feedback::failure(DRAFT_NOT_SAVED, refusal.into_reason(), window, cx);
            return;
        };
        if let Some(open) = &self.editor {
            open.form.refuse(refusal, window, cx);
        }
        self.keep_editing(leaving, window, cx);
    }

    /// Goes on with the open editor after a save that left something to save. The way out
    /// `leaving` asked for while the save ran is asked for again.
    fn keep_editing(
        &mut self,
        leaving: Option<Leave>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_editor_its_file(cx);
        if leaving != Some(Leave::Import) {
            self.forget_held_import();
        }
        if let Some(leave) = leaving {
            self.request_leave(leave, window, cx);
        }
    }

    /// Ends the save of `editor`, which can then be left or saved again. Returns where the save was
    /// headed and the way out asked for while it ran, or `None` once that editor is gone.
    fn end_save(&mut self, editor: EditorId) -> Option<(Leave, Option<Leave>)> {
        let open = self
            .editor
            .as_mut()
            .filter(|open| open.form.id() == editor)?;
        match std::mem::replace(&mut open.progress, Progress::Editing) {
            Progress::Saving { then, leaving, .. } => Some((then, leaving)),
            Progress::Editing | Progress::Asking => None,
        }
    }

    /// Drops the open editor and its draft without leaving it, for a form opened again in its
    /// place, and returns where the editor was reached from. One that waits for the answer to a
    /// save stays.
    pub(super) fn drop_editor_to_reopen(&mut self) -> Option<Arrival> {
        self.editor
            .take_if(|editor| !editor.saving())
            .map(|editor| editor.arrival)
    }

    /// The open editor, if there is one.
    pub(crate) fn editor_id(&self) -> Option<EditorId> {
        self.editor.as_ref().map(|open| open.form.id())
    }

    /// Whether `editor` is still open.
    pub(crate) fn holds_editor(&self, editor: EditorId) -> bool {
        self.editor_id() == Some(editor)
    }

    /// Lets go of the open editor and of the row being renamed as the Library closes. An editor is
    /// only open then when the Library was closed without leaving it, and the answer to a save it
    /// was still waiting for is said in a toast and not where nobody sees it.
    pub(crate) fn put_away(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.settle_lists(cx);
    }

    /// Drops the editor and its draft. Leaving the theme editor ends its preview.
    pub(super) fn leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .editor
            .take()
            .is_some_and(|editor| editor.form.kind() == Kind::Theme)
        {
            cx.emit(LibraryEvent::ThemeDraft(ThemeDraftRequest::EndPreview));
        }
        match leave {
            Leave::ToList => {
                self.detail_view = false;
                window.focus(self.items_focus(), cx);
            }
            Leave::CloseLibrary => cx.emit(LibraryEvent::Close),
            Leave::CloseWindow => {
                window.focus(self.items_focus(), cx);
                cx.emit(LibraryEvent::CloseWindow);
            }
            Leave::OpenSettings(section) => {
                window.focus(self.items_focus(), cx);
                cx.emit(LibraryEvent::OpenSettings(section));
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
            .on_action(cx.listener(|library, _: &SaveDraft, window, cx| {
                if let Some(finished) = library.editor.as_ref().map(OpenEditor::finished) {
                    library.save_draft(finished, window, cx);
                }
            }))
            // The field toggles itself while it has the focus; anywhere else in the editor the
            // shortcut only collapses it.
            .on_action(cx.listener(|library, _: &ExpandLongText, window, cx| {
                let collapsed = library
                    .editor
                    .as_ref()
                    .is_some_and(|open| open.form.collapse(window, cx));
                if !collapsed {
                    cx.propagate();
                }
            }))
            .size_full()
            .gap(super::GAP)
            .child(header)
            .child(div().flex_1().min_h_0().child(editor.form.view()))
    }
}
