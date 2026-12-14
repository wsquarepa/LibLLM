//! Opening the World book editor.

use gpui::{Context, Window};
use uuid::Uuid;

use super::world_book_draft::WorldBookDraft;
use super::world_book_editor::WorldBookEditor;
use super::{Arrival, Library, LibraryEvent};

impl Library {
    /// Asks for the stored book `id` to be read and opened in the editor.
    pub(super) fn edit_world_book(&mut self, id: Uuid, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::EditWorldBook(id));
    }

    /// Opens an editor on an unsaved empty book, which only a save stores. Finishing it leads
    /// where `arrival` says. Returns whether it opened: see [`Self::open_editor`].
    pub(crate) fn new_world_book(
        &mut self,
        arrival: Arrival,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let draft = WorldBookDraft::blank(
            self.world_books
                .rows
                .all()
                .iter()
                .map(|book| book.name.as_str()),
        );
        self.open_world_book_editor(draft, arrival, None, window, cx)
    }

    /// Shows the World books and opens the editor on `draft` with the entry at `entry` selected,
    /// or the first. Finishing leads where `arrival` says: back to the list, or out of the
    /// Library. Returns whether it opened: see [`Self::open_editor`].
    pub(crate) fn open_world_book_editor(
        &mut self,
        draft: WorldBookDraft,
        arrival: Arrival,
        entry: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_editor(arrival, window, cx, |window, cx| {
            WorldBookEditor::new(draft, entry, window, cx)
        })
    }
}
