//! The work behind the World books chip: what it offers the open session, attaching and
//! detaching a book, and the Library editor that Edit and "+ New World book…" open.

use adamantine_app::worldbooks;
use adamantine_core::text::error_chain;
use gpui::{Context, Window};
use uuid::Uuid;

use super::library::LibraryStart;
use super::sessions::SessionWrite;
use super::work::Read;
use super::{AppView, feedback};
use crate::library::{Arrival, WorldBookDraft};

impl AppView {
    /// Gives the World books chip the stored books and what the open session attaches, read off
    /// the foreground. A reading that a later one overtakes is dropped. Until the reading for
    /// another session lands, the chip shows it is loading.
    pub(super) fn publish_world_book_chip(&mut self, cx: &mut Context<Self>) {
        if self.session.open.is_none() {
            return;
        }
        let Some(session) = self.open_session_id().map(str::to_owned) else {
            return;
        };
        if self.world_book_chip_session.as_ref() != Some(&session) {
            self.world_book_chip_session = Some(session.clone());
            self.composer_chips(cx)
                .update(cx, |chips, cx| chips.forget_world_books(cx));
        }
        let config_path = self.config_path(cx);
        self.read(
            Read::WorldBookChip,
            move |db| worldbooks::for_session(db, &config_path, &session),
            |view, listed, _, cx| {
                let listed = listed.map_err(|error| {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.list_chip_world_books");
                    error.context("The World books cannot be listed")
                });
                view.composer_chips(cx)
                    .update(cx, |chips, cx| chips.show_world_books(listed, cx));
            },
            cx,
        );
    }

    /// Attaches the book to the session, or detaches it, off the foreground, which the next
    /// request reads.
    pub(super) fn set_session_world_book(
        &mut self,
        session_id: &str,
        book: Uuid,
        attached: bool,
        cx: &mut Context<Self>,
    ) {
        let session_id = session_id.to_owned();
        self.write_sessions(
            "set_world_book",
            SessionWrite::AttachWorldBook {
                session: session_id.clone(),
                book,
                attached,
            },
            move |db| worldbooks::set_attached(db, &session_id, book, attached),
            |view, (), _, cx| view.publish_world_book_chip(cx),
            |view, message, _, cx| view.report_chip_failure(message, cx),
            cx,
        );
    }

    /// Opens the Library at the editor of the stored book, at the entry in position `entry` of
    /// its list when given, which Save and Cancel leave for the chat.
    pub(super) fn edit_world_book_from_chip(
        &mut self,
        book: Uuid,
        entry: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.library().cloned() {
            Some(library) => {
                self.edit_world_book(&library, book, entry, Arrival::Outside, cx);
            }
            None => {
                let start = LibraryStart::WorldBook { id: book, entry };
                self.open_library_editing(start, window, cx);
            }
        }
    }

    /// Opens the Library at the editor of a new book, which saving also attaches to the open
    /// session.
    pub(super) fn new_world_book_from_chip(
        &mut self,
        session_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let names: Vec<String> = self
            .composer_chips(cx)
            .read(cx)
            .world_books()
            .unwrap_or_default()
            .iter()
            .map(|book| book.name.clone())
            .collect();
        let Some(library) = self.library_for_chip(window, cx) else {
            return;
        };
        let draft = WorldBookDraft::blank(names.iter().map(String::as_str));
        let opened = library.update(cx, |library, cx| {
            library.open_world_book_editor(draft, Arrival::Outside, None, window, cx)
        });
        if opened {
            self.world_book_for_chat = library
                .read(cx)
                .editor_id()
                .map(|editor| (editor, session_id.to_owned()));
        }
    }

    /// The open Library, opened first when it is closed.
    fn library_for_chip(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Entity<crate::library::Library>> {
        if self.library().is_none() {
            self.open_library(window, cx);
        }
        self.library().cloned()
    }

    /// Tells the user that a book was stored but not attached to the chat it was made from.
    pub(super) fn report_unattached_world_book(
        error: &adamantine_storage::DbError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        tracing::warn!(error = %error_chain(error), "app_view.world_book_attach");
        feedback::failure(
            "The World book was saved but not attached to this chat",
            format!("{error:#}"),
            window,
            cx,
        );
    }
}
