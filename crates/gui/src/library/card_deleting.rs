//! Deleting a character or persona from its details, its card's menu or Delete on the grid. The
//! owner asks the user and deletes it; the Library then lists what the deletion left.

use adamantine_app::characters::LibraryEntries;
use gpui::Context;
use gpui_component::menu::PopupMenuItem;

use super::{Library, LibraryEvent};
use crate::portrait::PortraitId;

impl Library {
    /// Asks for the character or persona `card` to be deleted once the user confirms it. Does
    /// nothing while an editor or the Import view is open.
    pub(super) fn delete_card(&mut self, card: PortraitId, cx: &mut Context<Self>) {
        if !self.holds_editor_or_import() {
            self.close_card_menu(cx);
            cx.emit(LibraryEvent::DeleteCard(card));
        }
    }

    /// Asks for the card at the cursor to be deleted, as Delete on the grid does.
    pub(super) fn delete_card_at_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = self.selected_portrait().cloned() {
            self.delete_card(card, cx);
        }
    }

    /// The card menu's row that asks for `card` to be deleted.
    pub(super) fn delete_menu_item(&self, card: PortraitId, cx: &Context<Self>) -> PopupMenuItem {
        let library = cx.weak_entity();
        PopupMenuItem::new("Delete").on_click(move |_, _, cx| {
            library
                .update(cx, |library, cx| library.delete_card(card.clone(), cx))
                .ok();
        })
    }

    /// Lists `entries`, which a deletion left, and closes a card menu still open for the card
    /// that is gone.
    pub(crate) fn card_deleted(
        &mut self,
        entries: anyhow::Result<LibraryEntries>,
        cx: &mut Context<Self>,
    ) {
        self.close_card_menu(cx);
        self.load(entries, cx);
    }
}
