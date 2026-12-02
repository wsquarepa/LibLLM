//! Database work behind the System prompts Library view.

use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{Context, Entity, Window};
use uuid::Uuid;

use super::worker::{read_database, run_blocking};
use super::{AppView, feedback};
use crate::library::{
    Library, PromptEntry, SystemPromptEditorStart, SystemPromptRequest, SystemPromptSaved,
};

fn list(db: &Database) -> Result<Vec<PromptEntry>, DbError> {
    db.list_system_prompts()?
        .into_iter()
        .map(|prompt| {
            let usage = db.count_sessions_with_system_prompt(prompt.id)?;
            Ok(PromptEntry { prompt, usage })
        })
        .collect()
}

impl AppView {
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
        let listing = read_database(cx, location, list);
        let library = library.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let listed = listing.await;
            if let Err(error) = &listed {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.system_prompt_list");
            }
            cx.update(|window, cx| {
                library.update(cx, |library, cx| {
                    let failed = listed.is_err();
                    library.show_system_prompts(listed, None, cx);
                    if let Some((start, on_saved)) = start {
                        let opened = !failed && library.edit_system_prompt_from_outside(start, on_saved, window, cx);
                        if !opened {
                            feedback::failure(
                                "Could not open the system prompt editor",
                                "The requested system prompts could not be loaded.",
                                window,
                                cx,
                            );
                        }
                    }
                }).ok();
            }).ok();
        }).detach();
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
                        library.draft_save_failed(message.to_owned(), cx)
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
                    db.update_system_prompt(id, &name, &content)?;
                    Some(id)
                }
                SystemPromptRequest::Save {
                    id: None,
                    name,
                    content,
                } => {
                    let id = Uuid::new_v4();
                    db.insert_system_prompt(id, &name, &content)?;
                    Some(id)
                }
                SystemPromptRequest::Delete(id) => {
                    db.delete_system_prompt(id)?;
                    None
                }
            };
            Ok::<_, DbError>((saved, list(&db).map_err(anyhow::Error::from)))
        });
        let library = library.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let result = writing.await;
            cx.update(|window, cx| match result {
                Ok((saved, entries)) => {
                    if let Err(error) = &entries {
                        tracing::error!(error = %error_chain(error.as_ref()), "app_view.system_prompt_list");
                    }
                    library.update(cx, |library, cx| {
                        library.show_system_prompts(entries, saved, cx);
                        if let Some(id) = saved {
                            library.system_prompt_saved(id, window, cx);
                        } else {
                            library.system_prompt_delete_finished(cx);
                        }
                    }).ok();
                }
                Err(error) if saving => {
                    library.update(cx, |library, cx| library.draft_save_failed(error_chain(error.as_ref()), cx)).ok();
                }
                Err(error) => {
                    library.update(cx, Library::system_prompt_delete_finished).ok();
                    feedback::failure("Could not delete the system prompt", error_chain(error.as_ref()), window, cx);
                }
            }).ok();
        }).detach();
    }
}
