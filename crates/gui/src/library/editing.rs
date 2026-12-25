//! The editor that opens in place inside the Library, and every way of leaving it. A draft that
//! changed is only left through the unsaved-changes guard.

use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Div, Entity, Subscription, Window, prelude::*};
use gpui_component::dialog::DialogId;
use uuid::Uuid;

use super::editor::{DraftHead, EditorEvent, EditorForm, EditorId, LibraryEditor, Refusal};
use super::sampling_editor::PresetDraft;
use super::{Kind, Library, LibraryEvent, SaveDraft, ThemeDraftRequest};
use crate::app_view::{AppView, feedback};
use crate::confirm::{self, UnsavedChoice};
use crate::dialog_controls::{TRAIL_SEPARATOR, back_button, room};
use crate::keyboard::LIBRARY_EDITOR_CONTEXT;
use crate::long_text::ExpandLongText;
use crate::open_dialogs::{close_dialog, is_open};
use crate::settings_modal::Section;

pub const EDITOR_BACK_SELECTOR: &str = "library-editor-back";
pub const BREADCRUMB_SELECTOR: &str = "library-breadcrumb";

/// The title of the toast about a draft that was not stored after its editor is gone, which goes
/// under a running save only with the Library.
pub(crate) const DRAFT_NOT_SAVED: &str = "Could not save the draft";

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
    /// The preset is a locked one, which cannot be changed.
    Locked,
    /// The object the request names is no longer stored.
    NotStored,
}

/// A save of the open editor's draft, until whose answer the editor stays open. The form goes on
/// taking input: what it holds beyond what was sent is an unsaved change once the save ends.
struct Saving {
    sent: LibraryEvent,
    /// Where to go once the draft is stored.
    then: Leave,
    /// The last way out asked for meanwhile, taken in place of `then`.
    leaving: Option<WayOut>,
}

/// A way out of the editor asked for while a save runs, taken once that ends.
#[derive(Clone, Copy)]
struct WayOut {
    to: Leave,
    rest: Rest,
}

/// What becomes on the way out of what the form holds beyond what the save was sent.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rest {
    /// The unsaved-changes guard asks about it.
    AskAbout,
    /// It is saved in turn, as the user answered the guard already.
    Save,
    /// It goes with the editor, as the user answered the guard already. That answer was not about
    /// what the save was sent, so if the save is refused the guard asks again about the whole draft.
    Discard,
}

impl WayOut {
    /// The way to `to` that asks about the rest first.
    fn asking(to: Leave) -> Self {
        Self {
            to,
            rest: Rest::AskAbout,
        }
    }
}

pub(super) struct OpenEditor {
    form: Box<dyn EditorForm>,
    arrival: Arrival,
    on_saved: Option<OnSaved>,
    saving: Option<Saving>,
    /// The last unsaved-changes guard that asked about the draft, which [`is_open`] says is up, and
    /// where it leads.
    guard: Option<(DialogId, Leave)>,
    _subscription: Subscription,
}

impl OpenEditor {
    pub(super) fn saving(&self) -> bool {
        self.saving.is_some()
    }

    fn is_guarded(&self, window: &Window, cx: &mut App) -> bool {
        self.guard
            .is_some_and(|(guard, _)| is_open(guard, window, cx))
    }

    /// Takes the unsaved-changes guard away unanswered and returns where it leads, if it is open.
    fn withdraw_guard(&mut self, window: &mut Window, cx: &mut App) -> Option<Leave> {
        let (guard, leave) = self
            .guard
            .take_if(|(guard, _)| is_open(*guard, window, cx))?;
        close_dialog(guard, window, cx);
        Some(leave)
    }

    /// Where Save, Cancel and Escape lead.
    fn finished(&self) -> Leave {
        self.arrival.finished()
    }
}

/// What the open editor's breadcrumb reads before the draft's name.
fn editor_leading(editor: &OpenEditor) -> [&'static str; 2] {
    ["Library", editor.form.kind().label()]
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
        let [library, kind] = editor_leading(editor);
        let title = editor.form.head(cx).title();
        Some([library, kind, title].join(TRAIL_SEPARATOR))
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
        self.settle_list(cx);
        let form = cx.new(|cx| build(window, cx));
        let subscription = cx.subscribe_in(&form, window, Self::editor_asked);
        window.focus(&form.read(cx).initial_focus(cx), cx);
        form.update(cx, |form, cx| form.opened(cx));
        self.editor = Some(OpenEditor {
            form: Box::new(form),
            arrival,
            on_saved: None,
            saving: None,
            guard: None,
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
        self.editor
            .as_ref()
            .and_then(|editor| editor.saving.as_ref())
            .is_some_and(|saving| {
                saving.leaving.map_or(saving.then, |way| way.to) == Leave::CloseWindow
            })
    }

    /// Keeps the window open after the save that runs, which then leads where Save leads. If the
    /// window was to close, returns what was to become of the rest, which
    /// [`Self::close_window_after_save`] takes back.
    pub(crate) fn stay_open_after_save(&mut self) -> Option<Rest> {
        if !self.saves_to_close_window() {
            return None;
        }
        let editor = self.editor.as_mut()?;
        let finished = editor.finished();
        let saving = editor.saving.as_mut()?;
        if saving.then == Leave::CloseWindow {
            saving.then = finished;
        }
        let leaving = saving.leaving.take();
        Some(leaving.map_or(Rest::AskAbout, |way| way.rest))
    }

    /// Has the window close once the save that runs, if one still does, has ended, with the `rest`
    /// treated as the user answered before.
    pub(crate) fn close_window_after_save(&mut self, rest: Rest) {
        if let Some(saving) = self.editor.as_mut().and_then(|open| open.saving.as_mut()) {
            saving.leaving = Some(WayOut {
                to: Leave::CloseWindow,
                rest,
            });
        }
    }

    /// Whether the unsaved-changes guard now asks about what the form holds beyond what the save
    /// that runs was sent, which closing the window at once would lose. The window then stays open
    /// after that save, unless the guard is answered with a way out. A rest the user discarded is
    /// not asked about again, so that a save that never ends does not hold the app open.
    pub(crate) fn asks_about_rest(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &self.editor else {
            return false;
        };
        let Some(saving) = &editor.saving else {
            return false;
        };
        if saving.leaving.is_some_and(|way| way.rest == Rest::Discard) {
            return false;
        }
        let holds_more = editor.form.waits_for_picture(cx)
            || !editor
                .form
                .request(cx)
                .is_ok_and(|request| request.stores_same_draft(&saving.sent));
        if holds_more {
            self.stay_open_after_save();
            self.ask_to_leave(Leave::CloseWindow, window, cx);
        }
        holds_more
    }

    /// Leaves the editor for `leave`, asking first if the draft changed. While a save runs, it
    /// is left once that ends. Does nothing while the unsaved-changes guard is open.
    pub(crate) fn request_leave(
        &mut self,
        leave: Leave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.is_guarded(window, cx) {
            return;
        }
        if let Some(saving) = &mut editor.saving {
            saving.leaving = Some(WayOut::asking(leave));
        } else if editor.form.is_dirty(cx) {
            self.ask_to_leave(leave, window, cx);
        } else {
            self.leave(leave, window, cx);
        }
    }

    /// Opens the unsaved-changes guard on the way to `leave`.
    fn ask_to_leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        let library = cx.weak_entity();
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let name = editor.form.head(cx).title().to_owned();
        let guard = confirm::unsaved_changes(&name, window, cx, move |choice, window, cx| {
            library
                .update(cx, |library, cx| {
                    library.answered(choice, leave, window, cx)
                })
                .ok();
        });
        editor.guard = Some((guard, leave));
    }

    fn answered(
        &mut self,
        choice: UnsavedChoice,
        leave: Leave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saving = self.editor.as_mut().and_then(|open| open.saving.as_mut());
        match (choice, saving) {
            (UnsavedChoice::Save, Some(saving)) => {
                saving.leaving = Some(WayOut {
                    to: leave,
                    rest: Rest::Save,
                });
            }
            (UnsavedChoice::Discard, Some(saving)) => {
                saving.leaving = Some(WayOut {
                    to: leave,
                    rest: Rest::Discard,
                });
            }
            (UnsavedChoice::Save, None) => self.save_draft(leave, window, cx),
            (UnsavedChoice::Discard, None) => self.leave(leave, window, cx),
            (UnsavedChoice::Cancel, _) => self.forget_held_import(),
        }
    }

    /// Asks for the draft to be stored, and goes to `then` once it is. A draft that cannot be
    /// saved stays open and says why, and the import it held back is dropped, as Cancel drops
    /// it.
    fn save_draft(&mut self, then: Leave, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.saving() || editor.is_guarded(window, cx) {
            return;
        }
        match editor.form.save(window, cx) {
            Ok(request) => {
                editor.saving = Some(Saving {
                    sent: request.clone(),
                    then,
                    leaving: None,
                });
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
    /// object, with the rest as an unsaved change, unless the user discarded that. Once that editor
    /// is gone it changes nothing.
    pub(crate) fn saved<E: LibraryEditor>(
        &mut self,
        editor: EditorId,
        stored: E::Stored,
        select: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((form, saving)) = self.editor::<E>().zip(self.end_save(editor)) else {
            return;
        };
        let Saving { then, leaving, .. } = saving;
        form.update(cx, |form, cx| {
            form.continue_on(stored);
            cx.notify();
        });
        let guarded = self
            .editor
            .as_ref()
            .is_some_and(|open| open.is_guarded(window, cx));
        let discards_rest = leaving.is_some_and(|way| way.rest == Rest::Discard);
        if !discards_rest && (guarded || form.read(cx).is_dirty(cx)) {
            let finished = self.editor.as_ref().map(OpenEditor::finished);
            let left_by_saving = Some(then).filter(|then| Some(*then) != finished);
            let leaving = leaving.or(left_by_saving.map(WayOut::asking));
            self.keep_editing(leaving, window, cx);
        } else {
            select(self, window, cx);
            self.leave(leaving.map_or(then, |way| way.to), window, cx);
        }
    }

    /// Says inside `editor` why its draft was not stored, and keeps it open without the import the
    /// save held back. A guard that asks about the rest alone asks again, now about the whole draft.
    /// Once that editor is gone, a toast says why.
    pub(crate) fn refused(
        &mut self,
        editor: EditorId,
        refusal: Refusal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saving) = self.end_save(editor) else {
            feedback::failure(DRAFT_NOT_SAVED, refusal.into_reason(), window, cx);
            return;
        };
        let mut asked = None;
        if let Some(open) = &mut self.editor {
            asked = open.withdraw_guard(window, cx).map(WayOut::asking);
            open.form.refuse(refusal, window, cx);
        }
        self.keep_editing(asked.or(saving.leaving), window, cx);
    }

    /// Goes on with the open editor after a save that left something to save. The way out
    /// `leaving` asked for while the save ran is asked for again, or taken by saving the rest.
    fn keep_editing(
        &mut self,
        leaving: Option<WayOut>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_editor_its_file(cx);
        if leaving.is_none_or(|way| way.to != Leave::Import) {
            self.forget_held_import();
        }
        let Some(WayOut { to, rest }) = leaving else {
            return;
        };
        match rest {
            Rest::AskAbout | Rest::Discard => self.request_leave(to, window, cx),
            Rest::Save => self.save_draft(to, window, cx),
        }
    }

    /// Ends the save of `editor`, which can then be left or saved again. `None` once that editor is
    /// gone.
    fn end_save(&mut self, editor: EditorId) -> Option<Saving> {
        self.editor
            .as_mut()
            .filter(|open| open.form.id() == editor)?
            .saving
            .take()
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
        self.settle_list(cx);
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

    /// The breadcrumb and, when Cancel goes elsewhere, the way to the list.
    pub(super) fn editor_header(&self, editor: &OpenEditor, cx: &Context<Self>) -> Div {
        let back = (editor.arrival != Arrival::List).then(|| {
            back_button(EDITOR_BACK_SELECTOR).on_click(cx.listener(|library, _, window, cx| {
                library.request_leave(Leave::ToList, window, cx);
            }))
        });
        let name = editor.form.head(cx).title().to_owned().into();
        self.breadcrumb_header(back, &editor_leading(editor), name, cx)
    }

    pub(super) fn editor_body(&self, editor: &OpenEditor, cx: &Context<Self>) -> Div {
        room()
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
            .child(editor.form.view())
    }
}
