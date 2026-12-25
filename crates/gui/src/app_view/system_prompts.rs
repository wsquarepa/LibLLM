//! The work behind the Prompt chip: what it offers the open session, and the Library editor it
//! opens.

use std::rc::Rc;

use adamantine_app::session_prompt;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::text::error_chain;
use gpui::Context;
use uuid::Uuid;

use super::AppView;
use super::library::SYSTEM_PROMPT_EDITOR;
use super::sessions::SessionWrite;
use super::work::Read;
use crate::library::editing::OnSaved;
use crate::library::system_prompt_editor::SystemPromptEditorStart;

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
            |view, (), _, cx| {
                view.chip_change_stored(cx);
                view.refresh_open_session(cx);
            },
            |view, message, _, cx| view.report_chip_failure(message, cx),
            cx,
        );
    }

    /// Stores the author's note of the session `session_id` off the foreground, then shows the
    /// chip what is stored. A note that cannot be stored is reported on the chips, and a menu
    /// still editing it hands it over again on its next blur or close. Closing the window asks about
    /// it.
    pub(super) fn set_session_author_note(
        &mut self,
        session_id: String,
        note: AuthorNote,
        cx: &mut Context<Self>,
    ) {
        let stored = (session_id.clone(), note.clone());
        let unstored = stored.clone();
        self.write_sessions(
            "set_author_note",
            SessionWrite::SetAuthorNote {
                session: session_id.clone(),
                note: note.clone(),
            },
            move |db| db.set_session_author_note(&session_id, &note),
            move |view, (), _, cx| {
                let (session_id, note) = stored;
                view.forget_refused_note(&session_id);
                view.composer_chips(cx)
                    .update(cx, |chips, _| chips.note_stored(&session_id, &note));
                view.chip_change_stored(cx);
                view.publish_prompt_chip(cx);
            },
            move |view, message, _, cx| {
                let (session_id, note) = unstored;
                let is_wanted = view
                    .composer_chips(cx)
                    .update(cx, |chips, _| chips.note_not_stored(&session_id, &note));
                if is_wanted {
                    view.note_refused(session_id, note);
                }
                view.report_chip_failure(format!("The author's note was not saved: {message}"), cx);
            },
            cx,
        );
    }

    /// Opens the Library at a system prompt editor, which tells `on_saved` what it stores.
    pub fn open_system_prompt_editor(
        &mut self,
        start: SystemPromptEditorStart,
        on_saved: OnSaved,
        cx: &mut Context<Self>,
    ) {
        self.open_library_editor(
            &SYSTEM_PROMPT_EDITOR,
            move |library, window, cx| {
                library.edit_system_prompt_from_outside(start, window, cx)?;
                library.tell_when_saved(Some(on_saved));
                Ok(())
            },
            cx,
        );
    }

    /// Opens the Library at a system prompt editor for the session `session_id`. A new prompt
    /// the editor saves, from New or Duplicate, becomes the session's, and the chip shows what
    /// was saved either way.
    pub(super) fn edit_session_prompt(
        &mut self,
        session_id: String,
        start: SystemPromptEditorStart,
        cx: &mut Context<Self>,
    ) {
        let link = !matches!(start, SystemPromptEditorStart::Stored(_));
        self.open_system_prompt_editor(
            start,
            Rc::new(move |view, prompt, _, cx| {
                if link {
                    view.set_session_system_prompt(&session_id, prompt, cx);
                } else {
                    view.publish_prompt_chip(cx);
                }
            }),
            cx,
        );
    }
}
