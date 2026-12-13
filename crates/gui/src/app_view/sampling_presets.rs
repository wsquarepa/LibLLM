//! The database work behind the Sampling preset chip and the Library's sampling presets.

use adamantine_app::sampling_presets;
use adamantine_core::sampling::SamplingPreset;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{Context, Entity, Window};
use uuid::Uuid;

use super::library::refusal;
use super::sessions::SessionWrite;
use super::work::Read;
use super::{AppView, feedback};
use crate::composer_chips::SamplingChoices;
use crate::confirm;
use crate::library::{EditorId, EditorStart, Library, PresetDraft, PresetRequest, SamplingEditor};

/// What a delete confirmation says: the preset, and what happens to the sessions that use it.
fn deletion_consequence(name: &str, sessions: usize) -> String {
    let moved = match sessions {
        0 => String::new(),
        1 => " Used by 1 session; it moves to Default.".to_owned(),
        count => format!(" Used by {count} sessions; they move to Default."),
    };
    format!("Delete the sampling preset \"{name}\"?{moved} This cannot be undone.")
}

/// The stored presets, or why they could not be listed.
type Listed = Result<Vec<SamplingPreset>, DbError>;

fn list_presets(db: &Database) -> Listed {
    db.list_sampling_presets().inspect_err(|error| {
        tracing::error!(error = %error_chain(error), "app_view.list_sampling_presets");
    })
}

/// What the chip offers: every preset, and the one `session_id` is linked to.
fn read_choices(db: &Database, session_id: Option<&str>) -> Result<SamplingChoices, DbError> {
    let presets = db.list_sampling_presets()?;
    let active = session_id
        .map(|id| db.session_sampling_preset(id))
        .transpose()?
        .map(|preset| preset.id);
    Ok(SamplingChoices { presets, active })
}

impl AppView {
    /// Gives the Sampling preset chip the stored presets and the open session's link, read off
    /// the foreground. A reading that a later one overtakes is dropped. Until the reading for
    /// another session lands, the chip shows no preset as that session's.
    pub(super) fn publish_sampling_chip(&mut self, cx: &mut Context<Self>) {
        if self.session.open.is_none() {
            return;
        }
        let session = self.open_session_id().map(str::to_owned);
        if self.sampling_chip_session != session {
            self.sampling_chip_session = session.clone();
            self.composer_chips(cx)
                .update(cx, |chips, cx| chips.forget_active_sampling(cx));
        }
        self.read(
            Read::SamplingChip,
            move |db| read_choices(db, session.as_deref()),
            |view, listed, _, cx| {
                let listed = listed.map_err(|error| {
                    tracing::error!(error = %error_chain(error.as_ref()), "app_view.list_sampling_presets");
                    error.context("The sampling presets cannot be listed")
                });
                view.composer_chips(cx)
                    .update(cx, |chips, cx| chips.show_sampling(listed, cx));
            },
            cx,
        );
    }

    /// Links the session to the preset off the foreground, which the next request resolves.
    pub(super) fn set_session_sampling(
        &mut self,
        session_id: &str,
        preset_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let session_id = session_id.to_owned();
        self.write_sessions(
            "set_sampling_preset",
            SessionWrite::SetSamplingPreset {
                session: session_id.clone(),
                preset: preset_id,
            },
            move |db| db.set_session_sampling_preset(&session_id, preset_id),
            |view, (), _, cx| view.refresh_open_session(cx),
            |view, message, _, cx| view.report_chip_failure(message, cx),
            cx,
        );
    }

    /// Lists the stored presets in the Library, read off the foreground, then opens the editor
    /// on `edit`, which may name one of them.
    pub(super) fn show_library_presets(
        &mut self,
        library: &Entity<Library>,
        edit: Option<EditorStart>,
        cx: &mut Context<Self>,
    ) {
        self.pending_preset_editor = edit;
        let library = library.downgrade();
        self.read(
            Read::LibraryPresets,
            list_presets,
            move |view, listed, window, cx| {
                if let Some(library) = library.upgrade() {
                    view.show_listed_presets(&library, listed, window, cx);
                }
            },
            cx,
        );
    }

    /// Shows `listed` in the Library, then opens the editor the listing was waited for.
    fn show_listed_presets(
        &mut self,
        library: &Entity<Library>,
        listed: anyhow::Result<Vec<SamplingPreset>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edit = self.pending_preset_editor.take();
        let waited = edit.is_some();
        library.update(cx, |library, cx| {
            library.show_presets(listed, cx);
            if let Some(start) = edit {
                library.edit_preset_from_outside(start, window, cx);
            }
        });
        if waited {
            self.reveal_library(library, window, cx);
        }
    }

    /// Shows the presets as a change left them wherever they are listed.
    fn sampling_presets_changed(&mut self, listed: Listed, cx: &mut Context<Self>) {
        // A reading still under way may predate the change. One an editor waits for is made again
        // rather than done without: a change asked for after this one may still be under way.
        self.work.forget_read(&Read::LibraryPresets);
        if let Some(library) = self.library.clone() {
            library.update(cx, |library, cx| {
                library.show_presets(listed.map_err(Into::into), cx);
            });
            if let Some(edit) = self.pending_preset_editor.take() {
                self.show_library_presets(&library, Some(edit), cx);
            }
        }
        self.publish_sampling_chip(cx);
    }

    /// Lists the presets again in the wizard whose "+ New preset" opened the editor, and
    /// chooses the one it saved under `id`. A listing that failed leaves the wizard's choice as
    /// it was; the Library and the chip say why.
    fn choose_for_wizard(
        &mut self,
        listed: &Listed,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(wizard) = self
            .preset_for_wizard
            .take()
            .and_then(|wizard| wizard.upgrade())
        else {
            return;
        };
        if let Ok(presets) = listed {
            wizard.update(cx, |wizard, cx| {
                wizard.preset_saved(presets, id, window, cx)
            });
        }
    }

    pub(super) fn library_preset_request(
        &mut self,
        library: &Entity<Library>,
        request: &PresetRequest,
        cx: &mut Context<Self>,
    ) {
        match request {
            PresetRequest::Save(editor, draft) => {
                self.save_preset(library, *editor, draft.clone(), cx);
            }
            PresetRequest::Rename { id, name } => {
                self.rename_preset(library, *id, name.clone(), cx);
            }
            PresetRequest::Duplicate(id) => self.duplicate_preset(library, *id, cx),
            PresetRequest::Delete(id) => self.confirm_preset_deletion(*id, cx),
        }
    }

    fn save_preset(
        &mut self,
        library: &Entity<Library>,
        editor: EditorId,
        draft: PresetDraft,
        cx: &mut Context<Self>,
    ) {
        let PresetDraft { id, name, params } = draft.clone();
        let library = library.clone();
        self.write(
            PresetRequest::Save(editor, draft.clone()),
            move |db| {
                let saved = match id {
                    Some(id) => db.save_sampling_preset(id, &name, &params).map(|()| id),
                    None => sampling_presets::create(db, &name, &params),
                };
                saved.map(|id| (id, list_presets(db)))
            },
            move |view, saved, window, cx| match saved {
                Ok((id, listed)) => {
                    if library.read(cx).holds_editor(editor) {
                        view.choose_for_wizard(&listed, id, window, cx);
                    }
                    view.sampling_presets_changed(listed, cx);
                    library.update(cx, |library, cx| {
                        library.saved::<SamplingEditor>(
                            editor,
                            PresetDraft {
                                id: Some(id),
                                ..draft
                            },
                            |library, _, cx| library.select_preset(id, cx),
                            window,
                            cx,
                        );
                    });
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.sampling_preset_save");
                    library.update(cx, |library, cx| {
                        library.refused(editor, refusal(&error), window, cx);
                    });
                }
            },
            cx,
        );
    }

    fn rename_preset(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        let typed = name.clone();
        self.write(
            PresetRequest::Rename {
                id,
                name: name.clone(),
            },
            move |db| db.rename_preset::<SamplingPreset>(id, &name).map(|()| list_presets(db)),
            move |view, renamed, window, cx| match renamed {
                Ok(listed) => {
                    view.sampling_presets_changed(listed, cx);
                    library.update(cx, |library, cx| {
                        library.renamed::<SamplingPreset>(id, &typed, window, cx);
                    });
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.sampling_preset_rename");
                    library.update(cx, |library, cx| {
                        library.rename_refused::<SamplingPreset>(id, &typed, format!("{error:#}"), window, cx);
                    });
                }
            },
            cx,
        );
    }

    fn duplicate_preset(&mut self, library: &Entity<Library>, id: Uuid, cx: &mut Context<Self>) {
        let library = library.clone();
        self.write(
            PresetRequest::Duplicate(id),
            move |db| {
                sampling_presets::duplicate_as_copy(db, id).map(|copy| (copy, list_presets(db)))
            },
            move |view, duplicated, window, cx| match duplicated {
                Ok((copy, listed)) => {
                    view.sampling_presets_changed(listed, cx);
                    library.update(cx, |library, cx| library.select_preset(copy, cx));
                }
                Err(error) => duplicate_failed(&error, window, cx),
            },
            cx,
        );
    }

    /// Opens an editor on a copy of the preset, which only a save stores.
    pub(super) fn edit_preset_copy(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.read(
            Read::NextPreset,
            move |db| sampling_presets::copy_of(db, id),
            |view, copied, window, cx| match copied {
                Ok((name, params)) => {
                    let draft = PresetDraft {
                        id: None,
                        name,
                        params,
                    };
                    view.open_preset_editor(EditorStart::Unsaved(draft), window, cx);
                }
                Err(error) => duplicate_failed(&error, window, cx),
            },
            cx,
        );
    }

    /// Asks before deleting, naming how many sessions would move to Default.
    fn confirm_preset_deletion(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.read(
            Read::NextPreset,
            move |db| {
                db.get_sampling_preset(id).and_then(|preset| {
                    db.count_sessions_using_sampling_preset(id)
                        .map(|sessions| deletion_consequence(&preset.name, sessions))
                })
            },
            move |_, asked, window, cx| match asked {
                Ok(consequence) => {
                    let this = cx.weak_entity();
                    confirm::destructive(
                        "Delete preset",
                        consequence,
                        "Delete preset",
                        window,
                        cx,
                        move |_, cx| {
                            this.update(cx, |view, cx| view.delete_preset(id, cx)).ok();
                        },
                    );
                }
                Err(error) => deletion_failed(&error, window, cx),
            },
            cx,
        );
    }

    fn delete_preset(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.write(
            PresetRequest::Delete(id),
            move |db| {
                db.delete_sampling_preset(id)
                    .map(|moved| (moved, list_presets(db)))
            },
            move |view, deleted, window, cx| match deleted {
                Ok((moved, listed)) => {
                    tracing::info!(preset = %id, moved, "app_view.sampling_preset_delete");
                    view.sampling_presets_changed(listed, cx);
                }
                Err(error) => deletion_failed(&error, window, cx),
            },
            cx,
        );
    }
}

fn duplicate_failed(error: &anyhow::Error, window: &mut Window, cx: &mut Context<AppView>) {
    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.sampling_preset_duplicate");
    feedback::failure(
        "Could not duplicate the preset",
        format!("{error:#}"),
        window,
        cx,
    );
}

fn deletion_failed(error: &anyhow::Error, window: &mut Window, cx: &mut Context<AppView>) {
    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.sampling_preset_delete");
    feedback::failure(
        "Could not delete the preset",
        format!("{error:#}"),
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::deletion_consequence;

    #[test]
    fn a_delete_confirmation_names_the_sessions_that_move() {
        assert_eq!(
            deletion_consequence("Warm", 0),
            "Delete the sampling preset \"Warm\"? This cannot be undone."
        );
        assert_eq!(
            deletion_consequence("Warm", 1),
            "Delete the sampling preset \"Warm\"? Used by 1 session; it moves to Default. \
             This cannot be undone."
        );
        assert_eq!(
            deletion_consequence("Warm", 3),
            "Delete the sampling preset \"Warm\"? Used by 3 sessions; they move to Default. \
             This cannot be undone."
        );
    }
}
