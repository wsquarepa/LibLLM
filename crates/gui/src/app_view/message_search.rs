//! Message search from the sidebar: running the query on a read connection of its own and
//! jumping to a hit, which moves the stored Branch path to it and opens its session at the
//! message.

use adamantine_app::branches;
use adamantine_app::chat::ChatError;
use adamantine_app::message_search::{self, Found};
use adamantine_core::session::NodeId;
use adamantine_core::text::error_chain;
use gpui::{App, AppContext as _, Context, Window};

use super::sessions::Opening;
use super::worker::read_database;
use super::{AppView, feedback};
use crate::chat_view::JumpInShown;
use crate::sidebar::message_hits::{MessageResults, UnopenedHit};

const SEARCH_FAILED: &str = "Message search failed";
const OPEN_MESSAGE_FAILED: &str = "Could not open the message";

/// The message a jump opens its session at, until the session is shown.
pub(super) struct MessageToReveal {
    session_id: String,
    message: NodeId,
    /// Where the hit's first match starts in the message's stored text.
    first_match: Option<usize>,
}

/// What the Messages group shows for what a search found, or, when it failed, nothing shown and
/// a failure toast with Details.
fn shown_or_reported(
    found: anyhow::Result<Found>,
    window: &mut Window,
    cx: &mut App,
) -> MessageResults {
    match found {
        Ok(Found::Hits(hits)) => MessageResults::Hits(hits),
        Ok(Found::Invalid(reason)) => MessageResults::Invalid(reason),
        Err(error) => {
            tracing::error!(error = %error_chain(&*error), "app_view.message_search");
            feedback::failure(SEARCH_FAILED, error_chain(&*error), window, cx);
            MessageResults::NotShown
        }
    }
}

impl AppView {
    /// Searches the stored messages for `query` off the foreground, on a read connection of its
    /// own, and shows what was found in the sidebar, with the line saying the hit chosen last was
    /// gone when `gone` names what was. A search asked for later drops what this one would still
    /// show, so the group never goes back to an older answer. Ceiling: the replaced search still
    /// runs to its end on the blocking pool, one indexed query capped at [`DEFAULT_MAX_HITS`]
    /// rows plus one read of the Session row, cast, persona and recorded speakers for each
    /// distinct Session among the hits; upgrade path: interrupt its connection. A storage failure
    /// is a toast with Details.
    ///
    /// [`DEFAULT_MAX_HITS`]: adamantine_storage::search::DEFAULT_MAX_HITS
    pub(super) fn search_messages(
        &mut self,
        query: String,
        gone: Option<UnopenedHit>,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.database_location() else {
            return;
        };
        let searched = query.clone();
        let reading = read_database(cx, location, move |db| -> anyhow::Result<Found> {
            Ok(message_search::search_messages(db, &searched)?)
        });
        let window = self.window;
        let sidebar = self.sidebar.clone();
        self.message_search = Some(cx.spawn(async move |this, cx| {
            let found = reading.await;
            // A window that is gone has no group left to fill.
            cx.update_window(window, |_, window, cx| {
                this.update(cx, |view, _| view.message_search = None).ok();
                let results = shown_or_reported(found, window, cx);
                sidebar.update(cx, |sidebar, cx| match gone {
                    Some(gone) => sidebar.show_stale_hit(gone, &query, results, window, cx),
                    None => sidebar.show_message_results(&query, results, window, cx),
                });
            })
            .ok();
        }));
    }

    /// Searches the messages again for the query the Messages group shows hits for, if it shows
    /// any, so the group follows what was stored. A search asked for while the database was out
    /// on loan was dropped; the republish after the loan's return runs this.
    pub(super) fn search_messages_again(&mut self, cx: &mut Context<Self>) {
        let query = self.sidebar.read(cx).message_query().map(str::to_owned);
        if let Some(query) = query {
            self.search_messages(query, None, cx);
        }
    }

    /// Whether a message search is under way.
    #[doc(hidden)]
    pub fn message_search_busy(&self) -> bool {
        self.message_search.is_some()
    }

    /// Makes message `message_id` of session `session_id` part of its stored Branch path, then
    /// opens the session with that message focused at the top of the transcript, its reasoning
    /// expanded when `first_match`, a byte offset in its stored text, lies inside it. Into the
    /// open session the chat view decides first, as it does for a Branch switch: while a reply
    /// generates nothing is stored, and a hit off the Branch shown says so inline. An open edit of
    /// that session is dropped only once the jump is stored, so a hit that was gone leaves it.
    /// Nothing is sent until the jump is stored or has failed.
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
            let jump = self.chat.update(cx, |chat, cx| {
                chat.make_way_for_jump(message, first_match, window, cx)
            });
            match jump {
                JumpInShown::Store => {}
                JumpInShown::Revealed => {
                    self.sidebar
                        .update(cx, |sidebar, cx| sidebar.hit_opened(cx));
                    return;
                }
                JumpInShown::Refused => {
                    self.sidebar.update(cx, |sidebar, cx| {
                        sidebar.say_hit_unopened(UnopenedHit::ReplyGenerating, cx);
                    });
                    return;
                }
            }
        }
        let id = session_id.clone();
        self.path_write_started(cx);
        self.write_sessions(
            "jump_to_message",
            move |db| anyhow::Ok(branches::jump_to_message(db, &id, message)),
            move |view, jumped, cx| {
                view.path_write_ended(cx);
                view.jumped(session_id, message, first_match, jumped, cx);
            },
            |view, report, cx| {
                view.path_write_ended(cx);
                view.report_jump_failure(report, cx);
            },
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
                if self.open_session_id() == Some(session_id.as_str()) {
                    self.chat.update(cx, |chat, cx| chat.jumped_away(cx));
                }
                self.message_to_reveal = Some(MessageToReveal {
                    session_id: session_id.clone(),
                    message,
                    first_match,
                });
                self.show_sessions(Opening::Session(session_id), cx);
            }
            Err(ChatError::SessionNotFound { .. }) => {
                self.show_stale_hit(UnopenedHit::SessionGone, &session_id, message, cx);
            }
            Err(ChatError::NodeNotFound { .. }) => {
                self.show_stale_hit(UnopenedHit::MessageGone, &session_id, message, cx);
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
        stale: UnopenedHit,
        session_id: &str,
        message: NodeId,
        cx: &mut Context<Self>,
    ) {
        tracing::warn!(session_id, message, stale = ?stale, "app_view.stale_search_hit");
        let query = self.sidebar.read(cx).message_query().map(str::to_owned);
        if let Some(query) = query {
            self.search_messages(query, Some(stale), cx);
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
            chat.reveal_message(reveal.message, reveal.first_match, window, cx)
        });
        if shown {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.hit_opened(cx));
        } else {
            tracing::warn!(
                session_id = reveal.session_id,
                message = reveal.message,
                "app_view.jumped_message_not_shown"
            );
        }
    }
}
