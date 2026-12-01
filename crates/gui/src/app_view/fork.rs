//! Forking the open session at one of its messages.

use adamantine_app::data_dir::Database;
use adamantine_app::sessions_store::{self, SessionStoreError};
use adamantine_core::session::NodeId;
use adamantine_core::text::error_chain;
use gpui::{Context, Focusable as _, Window};

use super::AppView;
use crate::tokio_bridge;

impl AppView {
    /// Forks the open session at `node_id` off the foreground and opens the fork, or says in the
    /// chat why it could not. A request made while a fork is being stored is dropped, so a
    /// repeated key adds one fork.
    pub(super) fn fork_session(
        &mut self,
        node_id: NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.forking {
            return;
        }
        let (Some(id), Some((path, key))) = (
            self.open_session_id().map(str::to_owned),
            self.database_location(),
        ) else {
            return;
        };
        self.forking = true;
        let storing = tokio_bridge::spawn_blocking(cx, move || -> Result<_, SessionStoreError> {
            let mut db = Database::open_current(&path, key.as_ref())?;
            sessions_store::fork_session(&mut db, &id, node_id)
        });
        cx.spawn_in(window, async move |this, cx| {
            let stored = match storing.await {
                Ok(stored) => stored.map_err(|error| error_chain(&error)),
                Err(error) => Err(error_chain(&error)),
            };
            this.update_in(cx, |view, window, cx| {
                view.forking = false;
                match stored {
                    Ok(fork) => view.open_fork(fork, window, cx),
                    Err(message) => {
                        tracing::error!(error = %message, "app_view.fork_session");
                        view.chat
                            .update(cx, |chat, cx| chat.show_error(message, cx));
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_fork(&mut self, fork: String, window: &mut Window, cx: &mut Context<Self>) {
        // Opening another session drops the message rows, so a focus on one of them would be
        // lost. The message list takes it instead.
        let messages = self.chat.read(cx).focus_handle(cx);
        if messages.contains_focused(window, cx) {
            window.focus(&messages, cx);
        }
        if let Some(sessions) = self.list_sessions(cx) {
            self.open_session(Some(fork), sessions, cx);
        }
    }
}
