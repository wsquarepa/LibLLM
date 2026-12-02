//! The database work behind the Sampling preset chip and the Library's sampling presets.

use adamantine_app::sampling_presets;
use adamantine_core::sampling::SamplingPreset;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{Context, Entity, Window};
use uuid::Uuid;

use super::worker::{read_database, run_blocking};
use super::{AppView, feedback};
use crate::composer_chips::SamplingChoices;
use crate::confirm;
use crate::library::{EditorStart, Library, PresetDraft, PresetRequest};

pub(super) const DATABASE_CLOSED: &str = "The data directory is not open.";
const PRESET_WORK_BUSY: &str =
    "Another change to the sampling presets is under way. Try again once it ends.";

/// A change to the sampling presets, or a question about one, with what it was asked for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PresetWork {
    Save(PresetDraft),
    Rename { id: Uuid, name: String },
    Duplicate(Uuid),
    EditCopy(Uuid),
    AskDelete(Uuid),
    Delete(Uuid),
}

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
    sampling_presets::list(db).inspect_err(|error| {
        tracing::error!(error = %error_chain(error), "app_view.list_sampling_presets");
    })
}

/// What the chip offers: every preset, and the one `session_id` is linked to.
fn read_choices(db: &Database, session_id: Option<&str>) -> Result<SamplingChoices, DbError> {
    let presets = sampling_presets::list(db)?;
    let active = session_id
        .map(|id| sampling_presets::for_session(db, id))
        .transpose()?
        .map(|preset| preset.id);
    Ok(SamplingChoices { presets, active })
}

impl AppView {
    /// Gives the Sampling preset chip the stored presets and the open session's link, read off
    /// the foreground. A reading that a later one overtakes is dropped. Until the reading for
    /// another session lands, the chip shows no preset as that session's.
    pub(super) fn publish_sampling_chip(&mut self, cx: &mut Context<Self>) {
        let Some(location) = self.database_location() else {
            return;
        };
        let session = self.open_session_id().map(str::to_owned);
        if self.sampling_chip_session != session {
            self.sampling_chip_session = session.clone();
            self.composer_chips(cx)
                .update(cx, |chips, cx| chips.forget_active_sampling(cx));
        }
        let reading = read_database(cx, location, move |db| read_choices(db, session.as_deref()));
        self.sampling_chip_reading = Some(cx.spawn(async move |this, cx| {
            let listed = reading.await.map_err(|error| {
                tracing::error!(error = %error_chain(error.as_ref()), "app_view.list_sampling_presets");
                error.context("The sampling presets cannot be listed")
            });
            this.update(cx, |view, cx| {
                view.composer_chips(cx)
                    .update(cx, |chips, cx| chips.show_sampling(listed, cx));
                view.sampling_chip_reading = None;
            })
            .ok();
        }));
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
            move |db| sampling_presets::set_for_session(db, &session_id, preset_id),
            |view, (), cx| view.refresh_open_session(cx),
            Self::report_role_failure,
            cx,
        );
    }

    /// Runs `work`, which `asked` names, off the foreground on a connection of its own, then
    /// gives `done` what came of it. A request equal to the one running is dropped, since the
    /// running one answers it, so a repeated key stores one change and asks one question. Any
    /// other request made meanwhile gets [`PRESET_WORK_BUSY`] at once.
    fn request_preset_work<T: Send + 'static, E: Into<anyhow::Error>>(
        &mut self,
        asked: PresetWork,
        work: impl FnOnce(&mut Database) -> Result<T, E> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(running) = &self.preset_work {
            if *running != asked {
                done(self, Err(anyhow::Error::msg(PRESET_WORK_BUSY)), window, cx);
            }
            return;
        }
        let Some((path, key)) = self.database_location() else {
            done(self, Err(anyhow::Error::msg(DATABASE_CLOSED)), window, cx);
            return;
        };
        self.preset_work = Some(asked);
        let working = run_blocking(cx, move || -> anyhow::Result<T> {
            let mut db = Database::open_current(&path, key.as_ref())?;
            work(&mut db).map_err(Into::into)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = working.await;
            this.update_in(cx, |view, window, cx| {
                view.preset_work = None;
                done(view, outcome, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Lists the stored presets in the Library, read off the foreground, then opens the editor
    /// on `edit`, which may name one of them. A change that lands first lists the presets and
    /// opens the editor in its place.
    pub(super) fn show_library_presets(
        &mut self,
        library: &Entity<Library>,
        edit: Option<EditorStart>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            library.update(cx, |library, cx| {
                library.show_presets(Err(anyhow::Error::msg(DATABASE_CLOSED)), cx);
            });
            return;
        };
        self.pending_preset_editor = edit;
        let reading = read_database(cx, location, list_presets);
        let library = library.downgrade();
        self.library_presets_reading = Some(cx.spawn_in(window, async move |this, cx| {
            let listed = reading.await;
            this.update_in(cx, |view, window, cx| {
                if let Some(library) = library.upgrade() {
                    view.show_listed_presets(&library, listed, window, cx);
                }
                view.library_presets_reading = None;
            })
            .ok();
        }));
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
        library.update(cx, |library, cx| {
            library.show_presets(listed, cx);
            if let Some(start) = edit {
                library.edit_preset_from_outside(start, window, cx);
            }
        });
    }

    /// Whether the sampling presets are still being read or changed.
    #[doc(hidden)]
    pub fn sampling_presets_busy(&self) -> bool {
        self.preset_work.is_some()
            || self.sampling_chip_reading.is_some()
            || self.library_presets_reading.is_some()
    }

    /// Shows the presets as a change left them wherever they are listed.
    fn sampling_presets_changed(
        &mut self,
        listed: Listed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A reading still under way may predate the change.
        self.library_presets_reading = None;
        if let Some(library) = self.library.clone() {
            self.show_listed_presets(&library, listed.map_err(Into::into), window, cx);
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            PresetRequest::Save(draft) => self.save_preset(library, draft, window, cx),
            PresetRequest::Rename { id, name } => {
                self.rename_preset(library, *id, name.clone(), window, cx);
            }
            PresetRequest::Duplicate(id) => self.duplicate_preset(library, *id, window, cx),
            PresetRequest::Delete(id) => self.confirm_preset_deletion(*id, window, cx),
        }
    }

    fn save_preset(
        &mut self,
        library: &Entity<Library>,
        draft: &PresetDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PresetDraft { id, name, params } = draft.clone();
        let library = library.clone();
        self.request_preset_work(
            PresetWork::Save(draft.clone()),
            move |db| {
                let saved = match id {
                    Some(id) => sampling_presets::save(db, id, &name, &params).map(|()| id),
                    None => sampling_presets::create(db, &name, &params),
                };
                saved.map(|id| (id, list_presets(db)))
            },
            move |view, saved, window, cx| match saved {
                Ok((id, listed)) => {
                    view.choose_for_wizard(&listed, id, window, cx);
                    view.sampling_presets_changed(listed, window, cx);
                    library.update(cx, |library, cx| library.preset_saved(id, window, cx));
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.sampling_preset_save");
                    library.update(cx, |library, cx| {
                        library.preset_save_failed(format!("{error:#}"), cx);
                    });
                }
            },
            window,
            cx,
        );
    }

    fn rename_preset(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.request_preset_work(
            PresetWork::Rename {
                id,
                name: name.clone(),
            },
            move |db| sampling_presets::rename(db, id, &name).map(|()| list_presets(db)),
            move |view, renamed, window, cx| match renamed {
                Ok(listed) => {
                    view.sampling_presets_changed(listed, window, cx);
                    library.update(cx, |library, cx| {
                        library.finish_rename(window, cx);
                        library.select_preset(id, cx);
                    });
                }
                Err(error) => {
                    tracing::warn!(error = %error_chain(error.as_ref()), "app_view.sampling_preset_rename");
                    library.update(cx, |library, cx| {
                        library.fail_rename(format!("{error:#}"), cx);
                    });
                }
            },
            window,
            cx,
        );
    }

    fn duplicate_preset(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let library = library.clone();
        self.request_preset_work(
            PresetWork::Duplicate(id),
            move |db| {
                sampling_presets::duplicate_as_copy(db, id).map(|copy| (copy, list_presets(db)))
            },
            move |view, duplicated, window, cx| match duplicated {
                Ok((copy, listed)) => {
                    view.sampling_presets_changed(listed, window, cx);
                    library.update(cx, |library, cx| library.select_preset(copy, cx));
                }
                Err(error) => duplicate_failed(&error, window, cx),
            },
            window,
            cx,
        );
    }

    /// Opens an editor on a copy of the preset, which only a save stores.
    pub(super) fn edit_preset_copy(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_preset_work(
            PresetWork::EditCopy(id),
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
            window,
            cx,
        );
    }

    /// Asks before deleting, naming how many sessions would move to Default.
    fn confirm_preset_deletion(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.request_preset_work(
            PresetWork::AskDelete(id),
            move |db| {
                sampling_presets::get(db, id).and_then(|preset| {
                    sampling_presets::session_count(db, id)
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
                        move |window, cx| {
                            this.update(cx, |view, cx| view.delete_preset(id, window, cx))
                                .ok();
                        },
                    );
                }
                Err(error) => deletion_failed(&error, window, cx),
            },
            window,
            cx,
        );
    }

    fn delete_preset(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.request_preset_work(
            PresetWork::Delete(id),
            move |db| sampling_presets::delete(db, id).map(|moved| (moved, list_presets(db))),
            move |view, deleted, window, cx| match deleted {
                Ok((moved, listed)) => {
                    tracing::info!(preset = %id, moved, "app_view.sampling_preset_delete");
                    view.sampling_presets_changed(listed, window, cx);
                }
                Err(error) => deletion_failed(&error, window, cx),
            },
            window,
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
