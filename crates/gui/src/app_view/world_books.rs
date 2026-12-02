//! The database and configuration work behind the Library's World books.

use std::path::Path;

use adamantine_app::worldbooks::{self, WorldBookError, WorldBookSummary};
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use gpui::{Context, Entity, Window};
use uuid::Uuid;

use super::worker::{read_database, run_blocking};
use super::{AppView, feedback};
use crate::confirm::{self, Reported};
use crate::library::{Library, WorldBookRequest};

const DATABASE_CLOSED: &str = "The data directory is not open.";
const WORLD_BOOK_WORK_BUSY: &str =
    "Another change to the world books is under way. Try again once it ends.";

/// A change to the World books, or a question about one, with what it was asked for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum WorldBookWork {
    Rename { id: Uuid, name: String },
    Duplicate(Uuid),
    SetGlobal { id: Uuid, global: bool },
    AskDelete(Uuid),
    Delete(Uuid),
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
        "Delete the world book \"{}\"?{reach} This cannot be undone.",
        book.name
    )
}

impl AppView {
    /// Runs `work`, which `asked` names, off the foreground on a connection of its own with the
    /// path of `config.toml`, then gives `done` what came of it. A request equal to the one
    /// running is dropped, since the running one answers it. Any other request made meanwhile
    /// gets [`WORLD_BOOK_WORK_BUSY`] at once.
    fn request_world_book_work<T: Send + 'static>(
        &mut self,
        asked: WorldBookWork,
        work: impl FnOnce(&mut Database, &Path) -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = &self.world_book_work {
            if *running != asked {
                done(
                    self,
                    Err(anyhow::Error::msg(WORLD_BOOK_WORK_BUSY)),
                    window,
                    cx,
                );
            }
            return;
        }
        let Some((path, key)) = self.database_location() else {
            done(self, Err(anyhow::Error::msg(DATABASE_CLOSED)), window, cx);
            return;
        };
        // Resolved here, because a test process pins the data directory per thread.
        let config_path = adamantine_config::config_path();
        self.world_book_work = Some(asked);
        let working = run_blocking(cx, move || -> anyhow::Result<T> {
            let mut db = Database::open_current(&path, key.as_ref())?;
            work(&mut db, &config_path)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = working.await;
            this.update_in(cx, |view, window, cx| {
                view.world_book_work = None;
                done(view, outcome, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Lists the stored World books in the Library, read off the foreground.
    pub(super) fn show_library_world_books(
        &mut self,
        library: &Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            library.update(cx, |library, cx| {
                library.show_world_books(Err(anyhow::Error::msg(DATABASE_CLOSED)), cx);
            });
            return;
        };
        let config_path = adamantine_config::config_path();
        let reading = read_database(cx, location, move |db| list_books(db, &config_path));
        let library = library.downgrade();
        self.library_world_books_reading = Some(cx.spawn_in(window, async move |this, cx| {
            let listed = reading.await;
            this.update(cx, |view, cx| {
                library
                    .update(cx, |library, cx| library.show_world_books(listed, cx))
                    .ok();
                view.library_world_books_reading = None;
            })
            .ok();
        }));
    }

    /// Whether the World books are still being read or changed.
    #[doc(hidden)]
    pub fn world_books_busy(&self) -> bool {
        self.world_book_work.is_some() || self.library_world_books_reading.is_some()
    }

    /// Shows the World books as a change left them in the Library.
    fn world_books_changed(&mut self, listed: Listed, cx: &mut Context<Self>) {
        // A reading still under way may predate the change.
        self.library_world_books_reading = None;
        if let Some(library) = &self.library {
            library.update(cx, |library, cx| {
                library.show_world_books(listed.map_err(Into::into), cx);
            });
        }
    }

    pub(super) fn library_world_book_request(
        &mut self,
        library: &Entity<Library>,
        request: &WorldBookRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            WorldBookRequest::Rename { id, name } => {
                self.rename_world_book(library, *id, name.clone(), window, cx);
            }
            WorldBookRequest::Duplicate(id) => self.duplicate_world_book(library, *id, window, cx),
            WorldBookRequest::SetGlobal { id, global } => {
                self.set_world_book_global(library, *id, *global, window, cx);
            }
            WorldBookRequest::Delete(id) => self.confirm_world_book_deletion(*id, window, cx),
        }
    }

    fn rename_world_book(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.request_world_book_work(
            WorldBookWork::Rename {
                id,
                name: name.clone(),
            },
            move |db, config_path| {
                worldbooks::rename(db, id, &name)?;
                Ok(list_books(db, config_path))
            },
            move |view, renamed, window, cx| match renamed {
                Ok(listed) => {
                    view.world_books_changed(listed, cx);
                    library.update(cx, |library, cx| {
                        library.finish_world_book_rename(window, cx);
                        library.select_world_book(id, cx);
                    });
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_rename");
                    library.update(cx, |library, cx| {
                        library.fail_world_book_rename(format!("{error:#}"), cx);
                    });
                }
            },
            window,
            cx,
        );
    }

    fn duplicate_world_book(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.request_world_book_work(
            WorldBookWork::Duplicate(id),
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
                        "Could not duplicate the world book",
                        format!("{error:#}"),
                        window,
                        cx,
                    );
                }
            },
            window,
            cx,
        );
    }

    /// Attaches the book to every chat, or stops, through `config.toml`; the next turn of every
    /// chat reads it. A failure is shown at the switch.
    fn set_world_book_global(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        global: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.request_world_book_work(
            WorldBookWork::SetGlobal { id, global },
            move |db, config_path| {
                worldbooks::set_global(db, config_path, id, global)?;
                Ok(list_books(db, config_path))
            },
            move |view, set, _, cx| match set {
                Ok(listed) => view.world_books_changed(listed, cx),
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_set_global");
                    library.update(cx, |library, cx| {
                        library.fail_world_book_switch(id, format!("{error:#}"), cx);
                    });
                }
            },
            window,
            cx,
        );
    }

    /// Asks before deleting, naming the chats the book is attached to.
    fn confirm_world_book_deletion(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_world_book_work(
            WorldBookWork::AskDelete(id),
            move |db, config_path| {
                Ok(deletion_consequence(&worldbooks::summary(
                    db,
                    config_path,
                    id,
                )?))
            },
            move |_, asked, window, cx| match asked {
                Ok(consequence) => {
                    let this = cx.weak_entity();
                    confirm::destructive_reported(
                        "Delete world book",
                        consequence,
                        "Delete world book",
                        window,
                        cx,
                        move |reported, window, cx| {
                            this.update(cx, |view, cx| {
                                view.delete_world_book(id, reported, window, cx);
                            })
                            .ok();
                        },
                    );
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_delete");
                    feedback::failure(
                        "Could not delete the world book",
                        format!("{error:#}"),
                        window,
                        cx,
                    );
                }
            },
            window,
            cx,
        );
    }

    /// Deletes the book everywhere and answers the confirmation: it closes, or says in place
    /// why the book or its global attachment could not be removed.
    fn delete_world_book(
        &mut self,
        id: Uuid,
        reported: Reported,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_world_book_work(
            WorldBookWork::Delete(id),
            move |db, config_path| {
                let deleted = worldbooks::delete(db, config_path, id);
                Ok((deleted, list_books(db, config_path)))
            },
            move |view, outcome, window, cx| {
                let failure = match outcome {
                    Ok((deleted, listed)) => {
                        view.world_books_changed(listed, cx);
                        deleted.err().map(anyhow::Error::new)
                    }
                    Err(error) => Some(error),
                };
                match failure {
                    None => {
                        tracing::info!(worldbook = %id, "app_view.world_book_delete");
                        reported.finish(window, cx);
                    }
                    Some(error) => {
                        tracing::warn!(error = %error_chain(error.as_ref()), "app_view.world_book_delete");
                        reported.fail(format!("{error:#}"), window, cx);
                    }
                }
            },
            window,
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
            "Delete the world book \"Lore\"? This cannot be undone."
        );
        assert_eq!(
            says(1, false),
            "Delete the world book \"Lore\"? Attached to 1 chat; it is removed from it. \
             This cannot be undone."
        );
        assert_eq!(
            says(0, true),
            "Delete the world book \"Lore\"? Attached to every chat; it is removed from them. \
             This cannot be undone."
        );
        assert_eq!(
            says(3, true),
            "Delete the world book \"Lore\"? Attached to 3 chats and to every chat; it is \
             removed from them. This cannot be undone."
        );
    }
}
