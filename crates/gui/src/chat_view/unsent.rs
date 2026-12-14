//! The message typed and not sent. It belongs to the session it was typed in: while another one is
//! shown it is set aside in memory, and it comes back with its session.

use gpui::{App, Context, FocusHandle, Window};
use gpui_component::input::InputContent;

use super::ChatView;
use super::pending_attachments::PendingAttachments;

/// A message typed and not sent: its text, with its mention chip, and its files, which go on being
/// read while it is set aside.
pub(super) struct Unsent {
    /// What the session it was typed in is called. `None` when none was open.
    session_name: Option<String>,
    content: InputContent,
    files: PendingAttachments,
}

/// A message that closing the window would lose: the name of its session, its text and its
/// thumbnails.
pub(super) type AtRisk = (Option<String>, InputContent, Vec<FocusHandle>);

/// What is lost of a message in session `session_name`, unless it has neither text nor files.
fn at_risk(
    session_name: Option<&String>,
    content: &InputContent,
    files: &PendingAttachments,
) -> Option<AtRisk> {
    let files = files.thumbnails();
    let written = !content.text().trim().is_empty() || !files.is_empty();
    written.then(|| (session_name.cloned(), content.clone(), files))
}

/// Where `messages` were left, which may be files without text, and how to keep them.
pub(super) fn how_to_keep(messages: &[AtRisk]) -> String {
    let sessions: Vec<String> = messages
        .iter()
        .map(|(session_name, _, _)| match session_name {
            Some(name) => format!("\u{201c}{name}\u{201d}"),
            None => "no session".to_owned(),
        })
        .collect();
    format!(
        "It was left in {}. To keep it, send it there. Closing the window again discards it.",
        sessions.join(" and in ")
    )
}

impl Unsent {
    fn at_risk(&self) -> Option<AtRisk> {
        at_risk(self.session_name.as_ref(), &self.content, &self.files)
    }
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
        self.recount_prompt(cx);
        cx.notify();
        Unsent {
            session_name: self.open.session.as_ref().map(|shown| shown.name.clone()),
            content: held,
            files: std::mem::replace(&mut self.attachments, files),
        }
    }

    /// Puts `unsent` back in the composer, and returns what it held.
    pub(super) fn bring_back(
        &mut self,
        unsent: Unsent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Unsent {
        self.compose(unsent.content, unsent.files, window, cx)
    }

    /// Sets aside what the composer holds for the session being left, and brings back what it held
    /// in session `entered`. A message typed with no session open goes along into the session
    /// shown next, such as the one created for it, unless one waits there.
    pub(super) fn change_unsent(
        &mut self,
        entered: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let left = self.open.session.as_ref().map(|shown| shown.id.clone());
        let waiting = self.unsent.remove(&entered);
        let held = match waiting {
            Some(waiting) => self.bring_back(waiting, window, cx),
            None if left.is_none() => return,
            None => self.compose("", PendingAttachments::default(), window, cx),
        };
        if held.at_risk().is_some() {
            self.unsent.insert(left, held);
        }
    }

    /// Every message that closing the window would lose.
    pub(super) fn messages_at_risk(&self, cx: &App) -> Vec<AtRisk> {
        let here = match &self.composer_edit {
            Some(edit) => edit.set_aside.at_risk(),
            None => {
                let name = self.open.session.as_ref().map(|shown| &shown.name);
                at_risk(name, &self.composer.read(cx).content(), &self.attachments)
            }
        };
        let elsewhere = self.unsent.values().filter_map(Unsent::at_risk);
        here.into_iter().chain(elsewhere).collect()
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
