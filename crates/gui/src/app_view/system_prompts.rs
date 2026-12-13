//! Database work behind the System prompts Library view.

use adamantine_app::system_prompts::PromptEntry;
use adamantine_app::{session_prompt, system_prompts};
use adamantine_core::author_note::AuthorNote;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{App, Context, Entity, Window};
use uuid::Uuid;

use super::sessions::SessionWrite;
use super::work::{Read, run_blocking};
use super::worker::read_database;
use super::{AppView, feedback};
use crate::library::{
    EditorRefused, Library, SystemPromptEditorStart, SystemPromptRequest, SystemPromptSaved,
};

impl AppView {
    /// Gives the Prompt chip the stored prompts and the open session's link, read off the
    /// foreground. A reading that a later one overtakes is dropped. Until the reading for another
    /// session lands, the chip shows it is loading.
    pub(super) fn publish_prompt_chip(&mut self, cx: &mut Context<Self>) {
        if self.session.open.is_none() {
            return;
        }
        let Some(session) = self.open_session_id().map(str::to_owned) else {
            self.prompt_chip_session = None;
            self.work.forget_read(&Read::PromptChip);
            self.composer_chips(cx)
                .update(cx, |chips, cx| chips.forget_prompt(cx));
            return;
        };
        if self.prompt_chip_session.as_deref() != Some(session.as_str()) {
            self.prompt_chip_session = Some(session.clone());
            self.composer_chips(cx)
                .update(cx, |chips, cx| chips.forget_prompt(cx));
        }
        let read_session = session.clone();
        self.read(
            Read::PromptChip,
            move |db| session_prompt::choices_for_session(db, &read_session),
            move |view, listed, _, cx| {
                let listed = listed.map_err(|error| {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.read_prompt_chip");
                    error.context("The system prompts cannot be listed")
                });
                view.composer_chips(cx)
                    .update(cx, |chips, cx| chips.show_prompt(session, listed, cx));
            },
            cx,
        );
    }

    /// Links the session to the prompt off the foreground, which the next request resolves.
    pub(super) fn set_session_system_prompt(
        &mut self,
        session_id: &str,
        prompt_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let session_id = session_id.to_owned();
        self.write_sessions(
            "set_system_prompt",
            SessionWrite::SetSystemPrompt {
                session: session_id.clone(),
                prompt: prompt_id,
            },
            move |db| session_prompt::set_for_session(db, &session_id, prompt_id),
            |view, (), _, cx| view.refresh_open_session(cx),
            |view, message, _, cx| view.report_chip_failure(message, cx),
            cx,
        );
    }

    /// Stores the author's note of the session `session_id` off the foreground, then shows the
    /// chip what is stored. A note that cannot be stored is reported on the chips, and a menu
    /// still editing it hands it over again on its next blur or close.
    pub(super) fn set_session_author_note(
        &mut self,
        session_id: String,
        note: AuthorNote,
        cx: &mut Context<Self>,
    ) {
        let unstored = (session_id.clone(), note.clone());
        self.write_sessions(
            "set_author_note",
            SessionWrite::SetAuthorNote {
                session: session_id.clone(),
                note: note.clone(),
            },
            move |db| session_prompt::set_note_for_session(db, &session_id, &note),
            |view, (), _, cx| view.publish_prompt_chip(cx),
            move |view, message, _, cx| {
                let (session_id, note) = unstored;
                view.composer_chips(cx)
                    .update(cx, |chips, _| chips.note_not_stored(&session_id, &note));
                view.report_chip_failure(format!("The author's note was not saved: {message}"), cx);
            },
            cx,
        );
    }

    /// Opens the Library at a system prompt editor for the session `session_id`. A new prompt
    /// the editor saves, from New or Duplicate, becomes the session's, and the chip shows what
    /// was saved either way.
    pub(super) fn edit_session_prompt(
        &mut self,
        session_id: &str,
        start: SystemPromptEditorStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = !matches!(start, SystemPromptEditorStart::Stored(_));
        let this = cx.weak_entity();
        let session_id = session_id.to_owned();
        self.open_system_prompt_editor(
            start,
            Box::new(move |prompt, _, cx| {
                this.update(cx, |view, cx| {
                    if link {
                        view.set_session_system_prompt(&session_id, prompt, cx);
                    } else {
                        view.publish_prompt_chip(cx);
                    }
                })
                .ok();
            }),
            window,
            cx,
        );
    }

    pub(super) fn show_library_system_prompts(
        &self,
        library: &Entity<Library>,
        start: Option<(SystemPromptEditorStart, SystemPromptSaved)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            return;
        };
        let listing = read_database(cx, location, system_prompts::list);
        let waited = start.is_some();
        let library = library.clone();
        cx.spawn_in(window, async move |this, cx| {
            let listed = listing.await;
            this.update_in(cx, |view, window, cx| {
                library.update(cx, |library, cx| {
                    show_listed(library, listed, start, window, cx)
                });
                if waited {
                    view.reveal_library(&library, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn library_system_prompt_request(
        &self,
        library: &Entity<Library>,
        request: SystemPromptRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, key)) = self.database_location() else {
            let message = "The data directory is no longer open.";
            match request {
                SystemPromptRequest::Save { .. } => {
                    library.update(cx, |library, cx| {
                        library.draft_save_failed(message.to_owned(), window, cx)
                    });
                }
                SystemPromptRequest::Delete(_) => {
                    library.update(cx, Library::system_prompt_delete_finished);
                    feedback::failure("Could not delete the system prompt", message, window, cx);
                }
            }
            return;
        };
        let saving = matches!(request, SystemPromptRequest::Save { .. });
        let writing = run_blocking(cx, move || {
            let db = Database::open(&path, key.as_ref())?;
            let saved = match request {
                SystemPromptRequest::Save {
                    id: Some(id),
                    name,
                    content,
                } => {
                    system_prompts::save(&db, id, &name, &content)?;
                    Some(id)
                }
                SystemPromptRequest::Save {
                    id: None,
                    name,
                    content,
                } => Some(system_prompts::create(&db, &name, &content)?),
                SystemPromptRequest::Delete(id) => {
                    system_prompts::delete(&db, id)?;
                    None
                }
            };
            Ok::<_, DbError>((
                saved,
                system_prompts::list(&db).map_err(anyhow::Error::from),
            ))
        });
        let library = library.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let written = writing.await;
            cx.update(|window, cx| {
                library
                    .update(cx, |library, cx| {
                        show_written(library, written, saving, window, cx);
                    })
                    .ok();
            })
            .ok();
        })
        .detach();
    }
}

/// The prompts listed and the prompt a save stored, `None` after a delete.
type Written = anyhow::Result<(Option<Uuid>, anyhow::Result<Vec<PromptEntry>>)>;

fn log_unlisted(listed: &anyhow::Result<Vec<PromptEntry>>) {
    if let Err(error) = listed {
        tracing::error!(error = %error_chain(error.as_ref()), "app_view.system_prompt_list");
    }
}

/// Shows `listed` in the Library and opens the editor `start` asks for, or says why it could not.
fn show_listed(
    library: &mut Library,
    listed: anyhow::Result<Vec<PromptEntry>>,
    start: Option<(SystemPromptEditorStart, SystemPromptSaved)>,
    window: &mut Window,
    cx: &mut Context<Library>,
) {
    log_unlisted(&listed);
    let failed = listed.is_err();
    library.show_system_prompts(listed, None, cx);
    let Some((start, on_saved)) = start else {
        return;
    };
    if failed {
        feedback::failure(
            "Could not open the system prompt editor",
            "The system prompts could not be listed.",
            window,
            cx,
        );
    } else if let Err(refused) =
        library.edit_system_prompt_from_outside(start, on_saved, window, cx)
    {
        prompt_editor_refused(refused, window, cx);
    }
}

/// Says why a system prompt editor asked for from outside the Library did not open.
pub(super) fn prompt_editor_refused(refused: EditorRefused, window: &mut Window, cx: &mut App) {
    match refused {
        EditorRefused::Busy => feedback::failure(
            "Could not open the system prompt editor",
            "The Library has an editor or an import open.",
            window,
            cx,
        ),
        EditorRefused::NotStored => feedback::failure(
            "The system prompt no longer exists",
            "It was deleted before its editor could open.",
            window,
            cx,
        ),
    }
}

/// Shows the Library what a save or a delete left stored, or why it failed.
fn show_written(
    library: &mut Library,
    written: Written,
    saving: bool,
    window: &mut Window,
    cx: &mut Context<Library>,
) {
    match written {
        Ok((saved, entries)) => {
            log_unlisted(&entries);
            library.show_system_prompts(entries, saved, cx);
            match saved {
                Some(id) => library.system_prompt_saved(id, window, cx),
                None => library.system_prompt_delete_finished(cx),
            }
        }
        Err(error) if saving => {
            library.draft_save_failed(error_chain(error.as_ref()), window, cx);
        }
        Err(error) => {
            library.system_prompt_delete_finished(cx);
            let report = error_chain(error.as_ref());
            feedback::failure("Could not delete the system prompt", report, window, cx);
        }
    }
}
