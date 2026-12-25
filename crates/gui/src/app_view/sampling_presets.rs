//! The work behind the Sampling preset chip, and the Library editors of sampling presets.

use adamantine_app::sampling_presets;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::Context;
use uuid::Uuid;

use super::AppView;
use super::library::{PRESET_EDITOR, say_if_refused};
use super::sessions::SessionWrite;
use super::work::Read;
use crate::composer_chips::{PRESETS_UNLISTED, SamplingChoices};
use crate::library::editing::{EditorStart, OnSaved};
use crate::library::sampling_editor::PresetDraft;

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
                    error.context(PRESETS_UNLISTED)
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
            |view, (), _, cx| {
                view.chip_change_stored(cx);
                view.refresh_open_session(cx);
            },
            |view, message, _, cx| view.report_chip_failure(message, cx),
            cx,
        );
    }

    /// Opens the Library at the editor of a copy of the sampling preset `id`, which only a save
    /// stores.
    pub(super) fn open_preset_copy(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.open_library_on(
            "Could not duplicate the preset",
            move |db| sampling_presets::copy_of(db, id),
            |library, (name, params), window, cx| {
                let copy = PresetDraft {
                    id: None,
                    name,
                    params,
                };
                let opened = library.edit_sampling_preset_from_outside(
                    EditorStart::Unsaved(copy),
                    window,
                    cx,
                );
                say_if_refused(opened, &PRESET_EDITOR, window, cx);
            },
            cx,
        );
    }

    /// Opens the Library at the sampling preset editor, which tells `on_saved` what it stores.
    pub(super) fn open_preset_editor(
        &mut self,
        start: EditorStart,
        on_saved: Option<OnSaved>,
        cx: &mut Context<Self>,
    ) {
        self.open_library_editor(
            &PRESET_EDITOR,
            |library, window, cx| {
                library.edit_sampling_preset_from_outside(start, window, cx)?;
                library.tell_when_saved(on_saved);
                Ok(())
            },
            cx,
        );
    }
}
