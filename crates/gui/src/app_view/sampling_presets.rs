//! The database work behind the Sampling preset chip.

use adamantine_app::sampling_presets;
use gpui::Context;
use uuid::Uuid;

use super::AppView;
use crate::composer_chips::SamplingChoices;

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
}
