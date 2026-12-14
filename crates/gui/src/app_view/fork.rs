//! Forking the open session at one of its messages.

use adamantine_app::sessions_store;
use adamantine_core::session::NodeId;
use gpui::{Context, Focusable as _, Window};

use super::AppView;
use super::sessions::{Opening, SessionWrite};

impl AppView {
    /// Forks the open session at `node_id` off the foreground and opens the fork, or says in the
    /// chat why it could not. A request made while a fork is being stored is dropped, so a
    /// repeated key adds one fork.
    pub(super) fn fork_session(&mut self, node_id: NodeId, cx: &mut Context<Self>) {
        let Some(id) = self.open_session_id().map(str::to_owned) else {
            return;
        };
        let asked = SessionWrite::Fork {
            session: id.clone(),
            at: node_id,
        };
        self.write_sessions(
            "fork",
            asked,
            move |db| sessions_store::fork_session(db, &id, node_id),
            |view, fork, window, cx| view.open_fork(fork, window, cx),
            |view, reason, _, cx| {
                let message = format!("The session could not be forked: {reason}");
                view.chat
                    .update(cx, |chat, cx| chat.show_error(message, cx));
            },
            cx,
        );
    }

    fn open_fork(&mut self, fork: String, window: &mut Window, cx: &mut Context<Self>) {
        // Opening another session drops the message rows, so a focus on one of them would be
        // lost. The message list takes it instead.
        let messages = self.chat.read(cx).focus_handle(cx);
        if messages.contains_focused(window, cx) {
            window.focus(&messages, cx);
        }
        self.show_sessions(Opening::Session(fork), cx);
    }
}
