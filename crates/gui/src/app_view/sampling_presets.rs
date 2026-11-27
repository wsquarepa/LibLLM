//! The database work behind the Sampling preset chip and the Library's sampling presets.

use adamantine_app::sampling_presets;
use gpui::{Context, Entity, Window};
use uuid::Uuid;

use super::{AppView, feedback};
use crate::composer_chips::SamplingChoices;
use crate::confirm;
use crate::library::{EditorStart, Library, PresetDraft, PresetRequest};

const DATABASE_CLOSED: &str = "The data directory is not open.";

/// What a delete confirmation says: the preset, and what happens to the sessions that use it.
fn deletion_consequence(name: &str, sessions: usize) -> String {
    let moved = match sessions {
        0 => String::new(),
        1 => " Used by 1 session; it moves to Default.".to_owned(),
        count => format!(" Used by {count} sessions; they move to Default."),
    };
    format!("Delete the sampling preset \"{name}\"?{moved} This cannot be undone.")
}

impl AppView {
    /// Gives the Sampling preset chip the stored presets and the open session's link.
    pub(super) fn publish_sampling_chip(&mut self, cx: &mut Context<Self>) {
        let Some(db) = self.session.database.as_ref() else {
            return;
        };
        let listed = sampling_presets::list(db).and_then(|presets| {
            let active = self
                .open
                .as_ref()
                .map(|open| sampling_presets::for_session(db, &open.id))
                .transpose()?
                .map(|preset| preset.id);
            Ok(SamplingChoices { presets, active })
        });
        let listed = listed.map_err(|error| {
            tracing::error!(error = %error, "app_view.list_sampling_presets");
            format!("The sampling presets cannot be listed: {error}")
        });
        self.composer_chips(cx)
            .update(cx, |chips, cx| chips.show_sampling(listed, cx));
    }

    /// Links the session to the preset, which the next request resolves.
    pub(super) fn set_session_sampling(
        &mut self,
        session_id: &str,
        preset_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.session.database.as_ref() else {
            return;
        };
        match sampling_presets::set_for_session(db, session_id, preset_id) {
            Ok(()) => self.refresh_open_session(cx),
            Err(error) => {
                tracing::error!(error = %error, "app_view.session_sampling");
                let message = error.to_string();
                self.composer_chips(cx)
                    .update(cx, |chips, cx| chips.fail(message, cx));
            }
        }
    }

    pub(super) fn show_library_presets(
        &mut self,
        library: &Entity<Library>,
        cx: &mut Context<Self>,
    ) {
        let listed = match self.session.database.as_ref() {
            Some(db) => sampling_presets::list(db).map_err(|error| {
                tracing::error!(error = %error, "app_view.list_sampling_presets");
                error.to_string()
            }),
            None => Err(DATABASE_CLOSED.to_owned()),
        };
        library.update(cx, |library, cx| library.show_presets(listed, cx));
    }

    /// Shows the stored presets again wherever they are listed.
    fn sampling_presets_changed(&mut self, library: &Entity<Library>, cx: &mut Context<Self>) {
        self.show_library_presets(library, cx);
        self.publish_sampling_chip(cx);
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
                self.rename_preset(library, *id, name, window, cx);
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
        let Some(db) = self.session.database.as_ref() else {
            library.update(cx, |library, cx| {
                library.preset_save_failed(DATABASE_CLOSED.to_owned(), cx);
            });
            return;
        };
        let PresetDraft { id, name, params } = draft;
        let saved = match id {
            Some(id) => sampling_presets::save(db, *id, name, params).map(|()| *id),
            None => sampling_presets::create(db, name, params),
        };
        match saved {
            Ok(id) => {
                self.sampling_presets_changed(library, cx);
                library.update(cx, |library, cx| library.preset_saved(id, window, cx));
            }
            Err(error) => {
                tracing::warn!(error = %error, "app_view.sampling_preset_save");
                library.update(cx, |library, cx| {
                    library.preset_save_failed(error.to_string(), cx);
                });
            }
        }
    }

    fn rename_preset(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.session.database.as_ref() else {
            return;
        };
        match sampling_presets::rename(db, id, name) {
            Ok(()) => {
                self.sampling_presets_changed(library, cx);
                library.update(cx, |library, cx| {
                    library.finish_rename(window, cx);
                    library.select_preset(id, cx);
                });
            }
            Err(error) => {
                tracing::warn!(error = %error, "app_view.sampling_preset_rename");
                library.update(cx, |library, cx| library.fail_rename(error.to_string(), cx));
            }
        }
    }

    fn duplicate_preset(
        &mut self,
        library: &Entity<Library>,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.session.database.as_ref() else {
            return;
        };
        match sampling_presets::duplicate_as_copy(db, id) {
            Ok(copy) => {
                self.sampling_presets_changed(library, cx);
                library.update(cx, |library, cx| library.select_preset(copy, cx));
            }
            Err(error) => duplicate_failed(&error, window, cx),
        }
    }

    /// Opens an editor on a copy of the preset, which only a save stores.
    pub(super) fn edit_preset_copy(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.session.database.as_ref() else {
            return;
        };
        match sampling_presets::copy_of(db, id) {
            Ok((name, params)) => {
                let draft = PresetDraft {
                    id: None,
                    name,
                    params,
                };
                self.open_preset_editor(EditorStart::Unsaved(draft), window, cx);
            }
            Err(error) => duplicate_failed(&error, window, cx),
        }
    }

    /// Asks before deleting, naming how many sessions would move to Default.
    fn confirm_preset_deletion(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(db) = self.session.database.as_ref() else {
            return;
        };
        let asked = sampling_presets::get(db, id).and_then(|preset| {
            let sessions = sampling_presets::session_count(db, id)?;
            Ok(deletion_consequence(&preset.name, sessions))
        });
        match asked {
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
        }
    }

    fn delete_preset(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(db) = self.session.database.as_mut() else {
            return;
        };
        match sampling_presets::delete(db, id) {
            Ok(moved) => {
                tracing::info!(preset = %id, moved, "app_view.sampling_preset_delete");
                if let Some(library) = self.library.clone() {
                    self.show_library_presets(&library, cx);
                }
                self.publish_sampling_chip(cx);
            }
            Err(error) => deletion_failed(&error, window, cx),
        }
    }
}

fn duplicate_failed(error: &dyn std::fmt::Display, window: &mut Window, cx: &mut Context<AppView>) {
    tracing::warn!(error = %error, "app_view.sampling_preset_duplicate");
    feedback::failure(
        "Could not duplicate the preset",
        error.to_string(),
        window,
        cx,
    );
}

fn deletion_failed(error: &dyn std::fmt::Display, window: &mut Window, cx: &mut Context<AppView>) {
    tracing::warn!(error = %error, "app_view.sampling_preset_delete");
    feedback::failure("Could not delete the preset", error.to_string(), window, cx);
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
