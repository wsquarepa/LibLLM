//! Message search from the sidebar: running the query on the open database and jumping to a
//! hit, which moves the stored Branch path to it and opens its session at the message.

use adamantine_app::branches;
use adamantine_app::chat::ChatError;
use adamantine_app::message_header::authored_hits;
use adamantine_core::session::NodeId;
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use adamantine_storage::search::query::CompileError;
use adamantine_storage::search::{self, DEFAULT_MAX_HITS, SearchError, query as search_query};
use gpui::{App, AppContext as _, Context, Window};

use super::sessions::Opening;
use super::{AppView, feedback};
use crate::sidebar::message_hits::{MessageResults, StaleHit};

const SEARCH_FAILED: &str = "Message search failed";
const OPEN_MESSAGE_FAILED: &str = "Could not open the message";

/// The message a jump opens its session at, until the session is shown.
pub(super) struct MessageToReveal {
    session_id: String,
    message: NodeId,
    /// Where the hit's first match starts in the message's stored text.
    first_match: Option<usize>,
}

/// What searching `db` for `query` shows: the hits with their authors, or the query's own error
/// when it cannot be searched. Errors with the [`SearchError`] of a storage failure, or the
/// [`DbError`](adamantine_storage::DbError) of an author that cannot be read.
fn search_results(db: &Database, query: &str) -> anyhow::Result<MessageResults> {
    let compiled = match search_query::compile(query, db) {
        Ok(compiled) => compiled,
        Err(CompileError::Query(error)) => return Ok(MessageResults::Invalid(error.to_string())),
        Err(error) => return Err(error.into()),
    };
    match search::search(db, &compiled, DEFAULT_MAX_HITS) {
        Ok(hits) => Ok(MessageResults::Hits(authored_hits(db, hits)?)),
        Err(error @ SearchError::InvalidMatch(_)) => Ok(MessageResults::Invalid(error.to_string())),
        Err(error) => Err(error.into()),
    }
}

/// The results a search found, or, when it failed, nothing shown and a failure toast with
/// Details.
fn shown_or_reported(
    results: anyhow::Result<MessageResults>,
    window: &mut Window,
    cx: &mut App,
) -> MessageResults {
    results.unwrap_or_else(|error| {
        tracing::error!(error = %error_chain(&*error), "app_view.message_search");
        feedback::failure(SEARCH_FAILED, error_chain(&*error), window, cx);
        MessageResults::NotShown
    })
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
        let results = shown_or_reported(search_results(db, &query), window, cx);
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.show_message_results(&query, results, window, cx);
        });
    }

    /// Searches the messages again for the query the Messages group shows hits for, if it shows
    /// any, so the group follows what was stored. A search asked for while the database was out
    /// on loan was dropped; the republish after the loan's return runs this.
    pub(super) fn search_messages_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.sidebar.read(cx).message_query().map(str::to_owned);
        if let Some(query) = query {
            self.search_messages(query, window, cx);
        }
    }

    /// Makes message `message_id` of session `session_id` part of its stored Branch path, then
    /// opens the session with that message focused at the top of the transcript, its reasoning
    /// expanded when `first_match`, a byte offset in its stored text, lies inside it. Into the
    /// open session the chat view decides first, as it does for a Branch switch: while a reply
    /// generates nothing is stored.
    pub(super) fn open_message(
        &mut self,
        session_id: String,
        message_id: i64,
        first_match: Option<usize>,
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
            let may_move = self.chat.update(cx, |chat, cx| {
                chat.make_way_for_jump(message, first_match, window, cx)
            });
            if !may_move {
                return;
            }
        }
        let id = session_id.clone();
        self.write_sessions(
            "jump_to_message",
            move |db| anyhow::Ok(branches::jump_to_message(db, &id, message)),
            move |view, jumped, cx| view.jumped(session_id, message, first_match, jumped, cx),
            |view, report, cx| view.report_jump_failure(report, cx),
            cx,
        );
    }

    fn jumped(
        &mut self,
        session_id: String,
        message: NodeId,
        first_match: Option<usize>,
        jumped: Result<NodeId, ChatError>,
        cx: &mut Context<Self>,
    ) {
        match jumped {
            Ok(_) => {
                self.message_to_reveal = Some(MessageToReveal {
                    session_id: session_id.clone(),
                    message,
                    first_match,
                });
                self.show_sessions(Opening::Session(session_id), cx);
            }
            Err(ChatError::SessionNotFound { .. }) => {
                self.show_stale_hit(StaleHit::Session, &session_id, message, cx);
            }
            Err(ChatError::NodeNotFound { .. }) => {
                self.show_stale_hit(StaleHit::Message, &session_id, message, cx);
            }
            Err(error) => {
                tracing::error!(session_id, message, error = %error_chain(&error), "app_view.jump_to_message");
                self.report_jump_failure(error_chain(&error), cx);
            }
        }
    }

    /// Says inline in the Messages group that the hit chosen was gone, with the results searched
    /// again. The open session stays as it was.
    fn show_stale_hit(
        &mut self,
        stale: StaleHit,
        session_id: &str,
        message: NodeId,
        cx: &mut Context<Self>,
    ) {
        tracing::warn!(session_id, message, stale = ?stale, "app_view.stale_search_hit");
        let sidebar = self.sidebar.clone();
        let Some(query) = sidebar.read(cx).message_query().map(str::to_owned) else {
            return;
        };
        let Some(db) = self.database() else {
            return;
        };
        let results = search_results(db, &query);
        // A window that is gone has no group left to fill.
        cx.update_window(self.window, |_, window, cx| {
            let results = shown_or_reported(results, window, cx);
            sidebar.update(cx, |sidebar, cx| {
                sidebar.show_stale_hit(stale, &query, results, window, cx);
            });
        })
        .ok();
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
            chat.reveal_message(reveal.message, reveal.first_match, window, cx)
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
