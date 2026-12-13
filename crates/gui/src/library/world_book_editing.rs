//! Opening the World book editor, and what its Save leads to.

use gpui::{AppContext as _, Context, Window};
use uuid::Uuid;

use super::editing::{EditorForm, EditorId};
use super::world_book_draft::WorldBookDraft;
use super::world_book_editor::WorldBookEditor;
use super::{Arrival, Kind, Library, LibraryEvent, WorldBookRequest};

impl Library {
    /// Asks for the stored book `id` to be read and opened in the editor.
    pub(super) fn edit_world_book(&mut self, id: Uuid, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::WorldBook(WorldBookRequest::Edit(id)));
    }

    /// Opens an editor on an unsaved empty book, which only a save stores.
    pub(super) fn new_world_book(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = WorldBookDraft::blank(
            self.world_books
                .rows
                .all()
                .iter()
                .map(|book| book.name.as_str()),
        );
        self.open_world_book_editor(draft, Arrival::List, None, window, cx);
    }

    /// Shows the World books and opens the editor on `draft` with the entry at `entry` selected,
    /// or the first. Finishing leads where `arrival` says: back to the list, or out of the
    /// Library. Returns whether the editor opened, which it does not while another is open.
    pub(crate) fn open_world_book_editor(
        &mut self,
        draft: WorldBookDraft,
        arrival: Arrival,
        entry: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.holds_editor_or_import() {
            return false;
        }
        self.switch_kind(Kind::WorldBook, window, cx);
        self.world_books.settle(cx);
        let form = cx.new(|cx| WorldBookEditor::new(draft, entry, window, cx));
        let subscription = self.subscribe_to_form(&form, window, cx);
        self.open_editor(
            EditorForm::WorldBook(form),
            arrival,
            None,
            subscription,
            window,
            cx,
        );
        true
    }

    /// Records that the draft was stored under `id`, and leaves for where the save was headed.
    pub(crate) fn world_book_saved(
        &mut self,
        editor: EditorId,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(then) = self.finish_save(editor) else {
            return;
        };
        self.select_world_book(id, cx);
        self.leave(then, window, cx);
    }

    /// Keeps the editor open and says at its Name field why the name was refused, or at the foot
    /// of an editor that is not a World book's.
    pub(crate) fn world_book_name_refused(
        &mut self,
        editor: EditorId,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refuse_save(
            editor,
            message,
            |form, message, window, cx| match form {
                EditorForm::WorldBook(form) => {
                    form.update(cx, |form, cx| form.fail_name(message, window, cx));
                }
                other => other.fail(message, cx),
            },
            window,
            cx,
        );
    }
}
