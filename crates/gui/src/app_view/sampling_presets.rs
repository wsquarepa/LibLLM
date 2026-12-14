//! The work behind the Sampling preset chip, and the preset the new-chat wizard chooses.

use adamantine_core::sampling::SamplingPreset;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::error::DbError;
use gpui::{Context, Window};
use uuid::Uuid;

use super::AppView;
use super::sessions::SessionWrite;
use super::work::Read;
use crate::composer_chips::SamplingChoices;
use crate::library::EditorId;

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

    /// Chooses the preset `id`, just stored from `editor`, in the wizard whose "+ New preset" opened
    /// that editor, which offers `presets`.
    pub(super) fn choose_in_wizard(
        &mut self,
        editor: EditorId,
        presets: &[SamplingPreset],
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, wizard)) = self
            .preset_for_wizard
            .take_if(|(opened, _)| *opened == editor)
        {
            wizard
                .update(cx, |wizard, cx| {
                    wizard.preset_saved(presets, id, window, cx)
                })
                .ok();
        }
    }
}
