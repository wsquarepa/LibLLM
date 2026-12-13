//! The work behind the Prompt chip: what it offers the open session, and the Library editor it
//! opens.

use std::rc::Rc;

use adamantine_app::session_prompt;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::text::error_chain;
use gpui::{App, Context, Window};
use uuid::Uuid;

use super::sessions::SessionWrite;
use super::work::Read;
use super::{AppView, feedback};
use crate::library::{EditorRefused, SystemPromptEditorStart};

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
            move |db| db.set_session_system_prompt(&session_id, prompt_id),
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
            move |db| db.set_session_author_note(&session_id, &note),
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
            Rc::new(move |prompt, _, cx| {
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
        EditorRefused::NotListed => feedback::failure(
            "Could not open the system prompt editor",
            "The system prompts could not be listed.",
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
