//! The message typed and not sent. It belongs to the session it was typed in, or to the start screen:
//! while another one is shown it is set aside in memory, and it comes back with its session.

use gpui::{App, Context, FocusHandle, Window};
use gpui_component::input::InputContent;

use super::ChatView;
use super::composer_edit::ComposerEdit;
use super::pending_attachments::{PendingAttachments, PendingEntry};
use super::turn::message_report;

/// A message typed and not sent: its text, with its mention chip, and its files, which go on being
/// read while it is set aside.
pub(super) struct Unsent {
    pub(super) content: InputContent,
    pub(super) files: PendingAttachments,
}

/// A message that closing the window would lose: the id of its session, `None` for the start
/// screen, its text and its thumbnails.
pub(super) type AtRisk = (Option<String>, InputContent, Vec<FocusHandle>);

/// What is lost of a message in `session`, unless it has neither text nor files.
fn at_risk(
    session: Option<&String>,
    content: &InputContent,
    files: &PendingAttachments,
) -> Option<AtRisk> {
    let files = files.thumbnails();
    let written = !content.text().trim().is_empty() || !files.is_empty();
    written.then(|| (session.cloned(), content.clone(), files))
}

impl ChatView {
    /// Puts `content` and `files` in the composer, with the caret after the text, and returns what
    /// it held.
    pub(super) fn compose(
        &mut self,
        content: impl Into<InputContent>,
        files: PendingAttachments,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Unsent {
        let content = content.into();
        let end = content.text().len();
        let held = self.composer.update(cx, |composer, cx| {
            let held = composer.content();
            // Setting the value is no change the draft reports.
            composer.set_value(content, window, cx);
            composer.set_selected_range(end..end, cx);
            held
        });
        self.drawer = None;
        self.open.note = None;
        self.open.refused = None;
        self.recount_prompt(cx);
        cx.notify();
        Unsent {
            content: held,
            files: std::mem::replace(&mut self.attachments, files),
        }
    }

    /// Sets aside what the composer holds for the session being left, and brings back what it held
    /// in session `entered`, where `None` is the start screen. A message typed there goes along only
    /// into the session of [`Self::send_start_draft_to`].
    pub(super) fn change_unsent(
        &mut self,
        entered: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let left = self.open_session_id();
        let goes_along = entered.is_some() && entered == self.start_draft_for;
        if entered.is_none() {
            self.start_draft_for = None;
        }
        if goes_along && left.is_none() {
            return;
        }
        let mut waiting = self.unsent.remove(&entered);
        if goes_along && waiting.is_none() {
            waiting = self.unsent.remove(&None);
        }
        let held = match waiting {
            Some(waiting) => self.compose(waiting.content, waiting.files, window, cx),
            None => self.compose("", PendingAttachments::default(), window, cx),
        };
        if at_risk(left.as_ref(), &held.content, &held.files).is_some() {
            self.unsent.insert(left, held);
        }
    }

    /// Takes in that session `id` was created from the start screen, so that the message typed there
    /// goes along into it once it is shown.
    pub(crate) fn send_start_draft_to(&mut self, id: String) {
        self.start_draft_for = Some(id);
    }

    /// Takes in that the user stays on the start screen, so the session created from it does not
    /// take what is typed there from now on.
    pub(crate) fn keep_start_draft(&mut self) {
        self.start_draft_for = None;
    }

    /// Drops what is not stored of session `id`, which the user deleted.
    pub(crate) fn forget_deleted(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown().is_some_and(|shown| shown.id == id) {
            for unsaved in self.all_unsaved(cx) {
                self.discard(&unsaved, window, cx);
            }
            // An edit that changed nothing still holds the message aside.
            self.end_composer_edit(window, cx);
            self.compose("", PendingAttachments::default(), window, cx);
        }
        self.unsent.remove(&Some(id.to_owned()));
    }

    /// Takes in that only the `listed` sessions are stored, which after a restore may leave out
    /// some that were. The message not sent in `left`, the session shown before, goes back in the
    /// composer when no session is open and nothing is written there. Returns the messages of the
    /// other sessions that are gone: the id of each session, and the message as a report says it.
    pub(crate) fn keep_only(
        &mut self,
        listed: &[&str],
        left: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(String, String)> {
        self.active_entries
            .retain(|session, _| listed.contains(&session.as_str()));
        let mut lost = Vec::new();
        for (session, unsent) in std::mem::take(&mut self.unsent) {
            let Some(gone) = session
                .as_deref()
                .filter(|session| !listed.contains(session))
            else {
                self.unsent.insert(session, unsent);
                continue;
            };
            let composer = self.composer.read(cx).content();
            let room = self.open.session.is_none()
                && at_risk(None, &composer, &self.attachments).is_none();
            if room && left == Some(gone) {
                self.compose(unsent.content, unsent.files, window, cx);
            } else if at_risk(None, &unsent.content, &unsent.files).is_some() {
                let files = unsent.files.entries().iter().map(PendingEntry::name);
                let report = message_report(unsent.content.text(), files);
                lost.push((gone.to_owned(), report));
            }
        }
        lost
    }

    /// Every message that closing the window would lose.
    pub(super) fn messages_at_risk(&self, cx: &App) -> Vec<AtRisk> {
        let shown = self.open.session.as_ref().map(|shown| &shown.id);
        let here = match &self.composer_edit {
            Some(ComposerEdit { set_aside, .. }) => {
                at_risk(shown, &set_aside.content, &set_aside.files)
            }
            None => at_risk(shown, &self.composer.read(cx).content(), &self.attachments),
        };
        let elsewhere = self
            .unsent
            .iter()
            .filter_map(|(id, unsent)| at_risk(id.as_ref(), &unsent.content, &unsent.files));
        here.into_iter().chain(elsewhere).collect()
    }

    pub(super) fn open_session_id(&self) -> Option<String> {
        self.open.session.as_ref().map(|shown| shown.id.clone())
    }

    /// The files of the message not sent in `session`, where `None` is the start screen or the
    /// session its message went along into: in the composer while the session is shown, and set
    /// aside otherwise.
    pub(super) fn files_of(&mut self, session: &Option<String>) -> &mut PendingAttachments {
        let open = self.open_session_id();
        let went_along = session.is_none() && open.is_some() && !self.unsent.contains_key(session);
        let session = match &self.start_draft_for {
            Some(created) if went_along => Some(created.clone()),
            _ => session.clone(),
        };
        if session == open {
            return &mut self.attachments;
        }
        &mut self
            .unsent
            .entry(session)
            .or_insert_with(|| Unsent {
                content: "".into(),
                files: PendingAttachments::default(),
            })
            .files
    }

    /// The files `thumbnail` is one of: those in the composer, or those of a message set aside.
    pub(super) fn files_with(
        &mut self,
        thumbnail: &FocusHandle,
    ) -> Option<&mut PendingAttachments> {
        let edit = self.composer_edit.as_mut().map(|edit| &mut edit.set_aside);
        let set_aside = edit.into_iter().chain(self.unsent.values_mut());
        std::iter::once(&mut self.attachments)
            .chain(set_aside.map(|unsent| &mut unsent.files))
            .find(|files| files.position(thumbnail).is_some())
    }
}
