//! The database and configuration work behind the Library's World books.

use std::path::Path;

use adamantine_app::worldbooks::{self, WorldBookError, WorldBookSummary};
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Window};
use uuid::Uuid;

use super::export::report_export_failure;
use super::work::{Exported, Read};
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{Arrival, EditorId, Library, WorldBookDraft, WorldBookRequest};

const WORLD_BOOK_EXPORT_FAILED: &str = "Could not export the World book";

/// Whether a save failed on the book's name, which the editor shows at its Name field.
fn refuses_the_name(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<DbError>(),
        Some(DbError::NameInUse { .. } | DbError::BlankName { .. })
    )
}

/// The stored World books, or why they could not be listed.
type Listed = Result<Vec<WorldBookSummary>, WorldBookError>;

fn list_books(db: &Database, config_path: &Path) -> Listed {
    worldbooks::list(db, config_path).inspect_err(|error| {
        tracing::error!(error = %error_chain(error), "app_view.list_world_books");
    })
}

/// What a delete confirmation says: the book, and the chats it is attached to, which lose it.
fn deletion_consequence(book: &WorldBookSummary) -> String {
    let chats = match book.chats {
        1 => "1 chat".to_owned(),
        count => format!("{count} chats"),
    };
    let reach = match (book.chats, book.global) {
        (0, false) => String::new(),
        (0, true) => " Attached to every chat; it is removed from them.".to_owned(),
        (1, false) => " Attached to 1 chat; it is removed from it.".to_owned(),
        (_, false) => format!(" Attached to {chats}; it is removed from them."),
        (_, true) => format!(" Attached to {chats} and to every chat; it is removed from them."),
    };
    format!(
        "Delete the World book \"{}\"?{reach} This cannot be undone.",
        book.name
    )
}

impl AppView {
    /// [`AppView::write`] for the World books, with the path of `config.toml` resolved here,
    /// because a test process pins the data directory per thread.
    fn write_world_books<T: Send + 'static>(
        &mut self,
        asked: WorldBookRequest,
        write: impl FnOnce(&mut Database, &Path) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let config_path = self.config_path(cx);
        self.write(asked, move |db| write(db, &config_path), done, cx);
    }

    /// Lists the stored World books in the Library, read off the foreground.
    pub(super) fn show_library_world_books(
        &mut self,
        library: &Entity<Library>,
        cx: &mut Context<Self>,
    ) {
        let config_path = self.config_path(cx);
        let library = library.downgrade();
        self.read(
            Read::LibraryWorldBooks,
            move |db| list_books(db, &config_path),
            move |_, listed, _, cx| {
                library
                    .update(cx, |library, cx| library.show_world_books(listed, cx))
                    .ok();
            },
            cx,
        );
    }

    /// Shows the World books as a change left them in the Library.
    fn world_books_changed(&mut self, listed: Listed, cx: &mut Context<Self>) {
        // A reading still under way may predate the change.
        self.work.forget_read(&Read::LibraryWorldBooks);
        if let Some(library) = &self.library {
            library.update(cx, |library, cx| {
                library.show_world_books(listed.map_err(Into::into), cx);
            });
        }
        self.publish_world_book_chip(cx);
    }

    pub(super) fn library_world_book_request(
        &mut self,
        library: &Entity<Library>,
        request: &WorldBookRequest,
        cx: &mut Context<Self>,
    ) {
        match request {
            WorldBookRequest::Edit(id) => {
                self.edit_world_book(library, *id, None, Arrival::List, cx);
            }
            WorldBookRequest::Save(editor, draft) => {
                self.save_world_book(library, *editor, draft, cx);
            }
            WorldBookRequest::Rename { id, name } => {
                self.rename_world_book(library, *id, name.clone(), cx);
            }
            WorldBookRequest::Duplicate(id) => self.duplicate_world_book(library, *id, cx),
            WorldBookRequest::Export(id) => self.export_world_book(*id, cx),
            WorldBookRequest::SetGlobal { id, global } => {
                self.set_world_book_global(library, *id, *global, cx);
            }
            WorldBookRequest::Delete(id) => self.confirm_world_book_deletion(*id, cx),
        }
    }

    fn rename_world_book(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let typed = name.clone();
        self.write_world_books(
            WorldBookRequest::Rename {
                id,
                name: name.clone(),
            },
            move |db, config_path| {
                db.rename_worldbook(id, &name)?;
                Ok(list_books(db, config_path))
            },
            move |view, renamed, window, cx| match renamed {
                Ok(listed) => {
                    view.world_books_changed(listed, cx);
                    library.update(cx, |library, cx| {
                        library.world_book_renamed(id, &typed, window, cx);
                    });
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_rename");
                    library.update(cx, |library, cx| {
                        library.fail_world_book_rename(id, &typed, format!("{error:#}"), window, cx);
                    });
                }
            },
            cx,
        );
    }

    /// Reads the book and opens the editor on it at the entry in position `entry` of its list
    /// (its first when that is past its end, or not given), leaving for where `arrival` says.
    pub(super) fn edit_world_book(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        entry: Option<usize>,
        arrival: Arrival,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.read(
            Read::NextWorldBook,
            move |db| db.get_worldbook(id),
            move |view, loaded, window, cx| match loaded {
                Ok(book) => {
                    library.update(cx, |library, cx| {
                        let draft = WorldBookDraft::stored(id, book);
                        library.open_world_book_editor(draft, arrival, entry, window, cx);
                    });
                    view.reveal_library(&library, window, cx);
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_edit");
                    feedback::failure(
                        "Could not open the World book",
                        format!("{error:#}"),
                        window,
                        cx,
                    );
                    view.abandon_hidden_library(&library);
                }
            },
            cx,
        );
    }

    /// Reads the book, asks where to save it with the platform's dialog, writes its normalized
    /// JSON there and toasts the path. A cancelled dialog does nothing.
    fn export_world_book(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.read(
            Read::Export(Exported::WorldBook(id)),
            move |db| worldbooks::export(db, id),
            move |view, exported, window, cx| match exported {
                Ok(export) => view.save_export(export, WORLD_BOOK_EXPORT_FAILED, None, window, cx),
                Err(error) => report_export_failure(WORLD_BOOK_EXPORT_FAILED, &error, window, cx),
            },
            cx,
        );
    }

    /// Stores the draft, in place when it is a stored book. A refused name is shown in the
    /// editor, which stays open.
    fn save_world_book(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        draft: &WorldBookDraft,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let stored = draft.clone();
        // Only a book the chip's "+ New World book…" started is attached to a chat.
        let attach_to = self
            .world_book_for_chat
            .clone()
            .filter(|_| draft.id.is_none());
        let attach_asked = attach_to.is_some();
        self.write_world_books(
            WorldBookRequest::Save(editor, draft.clone()),
            move |db, config_path| {
                let id = worldbooks::save(db, stored.id, &stored.book())?;
                let attached = attach_to
                    .map(|session| worldbooks::set_attached(db, &session, id, true))
                    .transpose();
                Ok((id, list_books(db, config_path), attached))
            },
            move |view, saved, window, cx| match saved {
                Ok((id, listed, attached)) => {
                    if attach_asked && library.read(cx).holds_editor(editor) {
                        view.world_book_for_chat = None;
                    }
                    if let Err(error) = &attached {
                        Self::report_unattached_world_book(error, window, cx);
                    }
                    view.world_books_changed(listed, cx);
                    library.update(cx, |library, cx| {
                        library.world_book_saved(editor, id, window, cx);
                    });
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_save");
                    let message = format!("{error:#}");
                    library.update(cx, |library, cx| {
                        if refuses_the_name(&error) {
                            library.world_book_name_refused(editor, message, window, cx);
                        } else {
                            library.draft_save_failed(editor, message, window, cx);
                        }
                    });
                }
            },
            cx,
        );
    }

    fn duplicate_world_book(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.write_world_books(
            WorldBookRequest::Duplicate(id),
            move |db, config_path| {
                let copy = worldbooks::duplicate(db, id)?;
                Ok((copy, list_books(db, config_path)))
            },
            move |view, duplicated, window, cx| match duplicated {
                Ok((copy, listed)) => {
                    view.world_books_changed(listed, cx);
                    library.update(cx, |library, cx| library.select_world_book(copy, cx));
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_duplicate");
                    feedback::failure(
                        "Could not duplicate the World book",
                        format!("{error:#}"),
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
    }

    /// Attaches the book to every chat, or stops, through `config.toml`; the next turn of every
    /// chat reads it. A failure is shown at the switch, or in a toast once the book is off the
    /// screen.
    fn set_world_book_global(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        global: bool,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.write_world_books(
            WorldBookRequest::SetGlobal { id, global },
            move |db, config_path| {
                worldbooks::set_global(db, config_path, id, global)?;
                let settings = adamantine_config::load_at(config_path);
                Ok((settings, list_books(db, config_path)))
            },
            move |view, set, window, cx| match set {
                Ok((settings, listed)) => {
                    view.settings_read(settings, window, cx);
                    view.world_books_changed(listed, cx);
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_set_global");
                    let reason = format!("{error:#}");
                    let noted = view.shows_library(&library)
                        && library.update(cx, |library, cx| {
                            library.note_world_book_switch(id, reason.clone(), cx)
                        });
                    if !noted {
                        let title = if global {
                            "Could not attach the World book to every chat"
                        } else {
                            "Could not detach the World book from every chat"
                        };
                        feedback::failure(title, reason, window, cx);
                    }
                }
            },
            cx,
        );
    }

    /// Asks before deleting, naming the chats the book is attached to.
    fn confirm_world_book_deletion(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let config_path = self.config_path(cx);
        self.read(
            Read::NextWorldBook,
            move |db| {
                worldbooks::summary(db, &config_path, id).map(|book| deletion_consequence(&book))
            },
            move |_, asked, window, cx| match asked {
                Ok(consequence) => {
                    let this = cx.weak_entity();
                    confirm::destructive_reported(
                        "Delete World book",
                        consequence,
                        "Delete World book",
                        window,
                        cx,
                        move |reported, _, cx| {
                            this.update(cx, |view, cx| view.delete_world_book(id, reported, cx))
                                .ok();
                        },
                    );
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_delete");
                    feedback::failure(
                        "Could not delete the World book",
                        format!("{error:#}"),
                        window,
                        cx,
                    );
                }
            },
            cx,
        );
    }

    /// Deletes the book everywhere and answers the confirmation: it closes, or says in place
    /// why the book or its global attachment could not be removed.
    fn delete_world_book(&mut self, id: Uuid, reported: Reported, cx: &mut Context<Self>) {
        self.write_world_books(
            WorldBookRequest::Delete(id),
            move |db, config_path| {
                let deleted = worldbooks::delete(db, config_path, id)
                    .map(|()| adamantine_config::load_at(config_path));
                Ok((deleted, list_books(db, config_path)))
            },
            move |view, outcome, window, cx| {
                let failure = match outcome {
                    Ok((deleted, listed)) => {
                        view.world_books_changed(listed, cx);
                        match deleted {
                            Ok(settings) => {
                                view.settings_read(settings, window, cx);
                                None
                            }
                            Err(error) => Some(anyhow::Error::new(error)),
                        }
                    }
                    Err(error) => Some(error),
                };
                match failure {
                    None => {
                        tracing::info!(%id, "app_view.world_book_delete");
                        reported.finish(window, cx);
                    }
                    Some(error) => {
                        tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_delete");
                        reported.fail(format!("{error:#}"), window, cx);
                    }
                }
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(chats: usize, global: bool) -> WorldBookSummary {
        WorldBookSummary {
            id: Uuid::nil(),
            name: "Lore".to_owned(),
            entries: 1,
            enabled: 1,
            chats,
            global,
        }
    }

    #[test]
    fn a_delete_confirmation_names_the_chats_the_book_leaves() {
        let says = |chats, global| deletion_consequence(&book(chats, global));

        assert_eq!(
            says(0, false),
            "Delete the World book \"Lore\"? This cannot be undone."
        );
        assert_eq!(
            says(1, false),
            "Delete the World book \"Lore\"? Attached to 1 chat; it is removed from it. \
             This cannot be undone."
        );
        assert_eq!(
            says(0, true),
            "Delete the World book \"Lore\"? Attached to every chat; it is removed from them. \
             This cannot be undone."
        );
        assert_eq!(
            says(3, true),
            "Delete the World book \"Lore\"? Attached to 3 chats and to every chat; it is \
             removed from them. This cannot be undone."
        );
    }
}
