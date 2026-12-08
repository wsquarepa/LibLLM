//! Message search from the sidebar: running the query on the open database and jumping to a
//! hit, which moves the stored Branch path to it and opens its session at the message.

use adamantine_app::branches;
use adamantine_app::chat::ChatError;
use adamantine_app::message_header::authored_hits;
use adamantine_core::session::NodeId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::search::{self, DEFAULT_MAX_HITS, SearchError, query as search_query};
use gpui::{AppContext as _, Context, Window};

use super::sessions::Opening;
use super::{AppView, feedback};
use crate::sidebar::message_hits::MessageResults;

const SEARCH_FAILED: &str = "Message search failed";
const OPEN_MESSAGE_FAILED: &str = "Could not open the message";

/// The message a jump opens its session at, until the session is shown.
pub(super) struct MessageToReveal {
    session_id: String,
    message: NodeId,
}

/// What searching `db` for `query` shows: the hits with their authors, or the query's own error
/// when it cannot be searched. Errors with the [`SearchError`] of a storage failure, or the
/// [`DbError`](adamantine_storage::DbError) of an author that cannot be read.
fn search_results(db: &Database, query: &str) -> anyhow::Result<MessageResults> {
    let compiled = match search_query::compile(query, db) {
        Ok(compiled) => compiled,
        Err(error) => return Ok(MessageResults::Invalid(error.to_string())),
    };
    match search::search(db, &compiled, DEFAULT_MAX_HITS) {
        Ok(hits) => Ok(MessageResults::Hits(authored_hits(db, hits)?)),
        Err(error @ SearchError::InvalidMatch(_)) => Ok(MessageResults::Invalid(error.to_string())),
        Err(error) => Err(error.into()),
    }
}

impl AppView {
    /// Searches the stored messages for `query` and shows what was found in the sidebar. It runs
    /// on this view's connection on the UI thread. Ceiling: one indexed query capped at
    /// [`DEFAULT_MAX_HITS`] rows, plus, to name the authors, one read of the Session row, cast,
    /// persona and recorded speakers for each distinct Session among the hits; if that measures
    /// slow on a large store, move it to a background read connection. A storage failure is a
    /// toast with Details.
    pub(super) fn search_messages(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.database() else {
            return;
        };
        let results = search_results(db, &query).unwrap_or_else(|error| {
            tracing::error!(error = %error_chain(&*error), "app_view.message_search");
            feedback::failure(SEARCH_FAILED, error_chain(&*error), window, cx);
            MessageResults::NotShown
        });
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.show_message_results(&query, results, window, cx);
        });
    }

    /// Makes message `message_id` of session `session_id` part of its stored Branch path, then
    /// opens the session with that message focused at the top of the transcript. Into the open
    /// session the chat view decides first, as it does for a Branch switch: while a reply
    /// generates nothing is stored.
    pub(super) fn open_message(
        &mut self,
        session_id: String,
        message_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(message) = NodeId::try_from(message_id) else {
            tracing::error!(session_id, message_id, "app_view.search_hit_id");
            feedback::failure(
                OPEN_MESSAGE_FAILED,
                format!("message id {message_id} of session {session_id} is no message index"),
                window,
                cx,
            );
            return;
        };
        if self.open_session_id() == Some(session_id.as_str()) {
            let may_move = self
                .chat
                .update(cx, |chat, cx| chat.make_way_for_jump(message, window, cx));
            if !may_move {
                return;
            }
        }
        let id = session_id.clone();
        self.write_sessions(
            "jump_to_message",
            move |db| anyhow::Ok(branches::jump_to_message(db, &id, message)),
            move |view, jumped, cx| view.jumped(session_id, message, jumped, cx),
            |view, report, cx| view.report_jump_failure(report, cx),
            cx,
        );
    }

    fn jumped(
        &mut self,
        session_id: String,
        message: NodeId,
        jumped: Result<NodeId, ChatError>,
        cx: &mut Context<Self>,
    ) {
        match jumped {
            Ok(_) => {
                self.message_to_reveal = Some(MessageToReveal {
                    session_id: session_id.clone(),
                    message,
                });
                self.show_sessions(Opening::Session(session_id), cx);
            }
            Err(error @ (ChatError::SessionNotFound { .. } | ChatError::NodeNotFound { .. })) => {
                tracing::warn!(session_id, message, error = %error, "app_view.stale_search_hit");
                self.fail_in_sidebar(error.to_string(), cx);
            }
            Err(error) => {
                tracing::error!(session_id, message, error = %error_chain(&error), "app_view.jump_to_message");
                self.report_jump_failure(error_chain(&error), cx);
            }
        }
    }

    fn report_jump_failure(&mut self, report: String, cx: &mut Context<Self>) {
        // A window that is gone has nowhere left to say so.
        cx.update_window(self.window, |_, window, cx| {
            feedback::failure(OPEN_MESSAGE_FAILED, report, window, cx);
        })
        .ok();
    }

    /// Focuses the message a jump asked for once its session is the one shown. Runs on every
    /// reading of the sessions, which drops the request whether or not it opened that session.
    pub(super) fn reveal_jumped_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reveal) = self.message_to_reveal.take() else {
            return;
        };
        if self.open_session_id() != Some(reveal.session_id.as_str()) {
            return;
        }
        let shown = self.chat.update(cx, |chat, cx| {
            chat.reveal_message(reveal.message, window, cx)
        });
        if !shown {
            tracing::warn!(
                session_id = reveal.session_id,
                message = reveal.message,
                "app_view.jumped_message_not_shown"
            );
        }
    }
}
