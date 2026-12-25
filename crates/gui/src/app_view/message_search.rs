//! Message search from the sidebar: running the query on a read connection of its own and
//! jumping to a hit, which moves the stored Branch path to it and opens its session at the
//! message.

use adamantine_app::branches;
use adamantine_app::chat::ChatError;
use adamantine_app::message_search::{self, Found};
use adamantine_core::session::NodeId;
use adamantine_core::text::error_chain;
use gpui::{App, Context, Window};

use super::sessions::{Opening, SessionWrite};
use super::work::Read;
use super::{AppView, feedback};
use crate::chat_view::JumpInShown;
use crate::sidebar::message_hits::{MessageResults, UnopenedHit};

const SEARCH_FAILED: &str = "Message search failed";
const OPEN_MESSAGE_FAILED: &str = "Could not open the message";

/// The message a jump opens its session at, until the session is shown.
#[derive(Clone)]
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
        if self.session.open.is_none() {
            return;
        }
        let searched = query.clone();
        self.read(
            Read::MessageSearch,
            move |db| -> anyhow::Result<Found> {
                Ok(message_search::search_messages(db, &searched)?)
            },
            move |view, found, window, cx| {
                let results = shown_or_reported(found, window, cx);
                view.sidebar.update(cx, |sidebar, cx| match gone {
                    Some(gone) => sidebar.show_stale_hit(gone, &query, results, window, cx),
                    None => sidebar.show_message_results(&query, results, window, cx),
                });
            },
            cx,
        );
    }

    /// Searches the messages again for the query the Messages group shows hits for, if it shows
    /// any, so the group follows what was stored, though what a turn stores only once it has ended.
    /// A search asked for while the database was out on loan was dropped; the republish after the
    /// loan's return runs this.
    pub(super) fn search_messages_again(&mut self, cx: &mut Context<Self>) {
        let query = self.sidebar.read(cx).message_query().map(str::to_owned);
        if let Some(query) = query {
            self.search_messages(query, None, cx);
        }
    }

    /// Makes message `message_id` of session `session_id` part of its stored Branch path, then
    /// opens the session with that message focused at the top of the transcript, its reasoning
    /// expanded when `first_match`, a byte offset in its stored text, lies inside it. Into the
    /// open session the chat view decides first, as it does for a Branch switch: while a reply
    /// generates or an edit that changed is open nothing is stored, and a hit off the Branch shown
    /// says so inline. An editor whose text did not change is closed only once a jump to another
    /// Branch is stored, so a hit that was gone or is on the Branch shown leaves it.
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
        let target = MessageToReveal {
            session_id,
            message,
            first_match,
        };
        if self.open_session_id() == Some(target.session_id.as_str()) {
            let jump = self.chat.update(cx, |chat, cx| {
                chat.make_way_for_jump(message, first_match, window, cx)
            });
            match jump {
                JumpInShown::Store => self.jump_to(target, cx),
                JumpInShown::Revealed => {
                    self.sidebar
                        .update(cx, |sidebar, cx| sidebar.hit_opened(cx));
                }
                JumpInShown::Refused(reason) => {
                    self.sidebar
                        .update(cx, |sidebar, cx| sidebar.say_hit_unopened(reason, cx));
                }
            }
        } else if self.session_for_draft.is_some() {
            // The session of a message being sent opens first, and a jump under way would hold the
            // message back.
            self.focus_shown_chat(window, cx);
        } else {
            self.leave_session(window, cx, move |view, _, cx| {
                view.jump_to(target.clone(), cx)
            });
        }
    }

    /// Stores the jump to `target`, then shows its session there.
    fn jump_to(&mut self, target: MessageToReveal, cx: &mut Context<Self>) {
        let (id, message) = (target.session_id.clone(), target.message);
        let asked = SessionWrite::JumpTo {
            session: id.clone(),
            message,
        };
        self.write_branch_path(
            "jump_to_message",
            asked,
            move |db| anyhow::Ok(branches::jump_to_message(db, &id, message)),
            move |view, jumped, window, cx| view.jumped(target, jumped, window, cx),
            |_, report, window, cx| feedback::failure(OPEN_MESSAGE_FAILED, report, window, cx),
            cx,
        );
    }

    fn jumped(
        &mut self,
        target: MessageToReveal,
        jumped: Result<NodeId, ChatError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (session_id, message) = (target.session_id.clone(), target.message);
        match jumped {
            Ok(head) => {
                if self.open_session_id() == Some(session_id.as_str()) {
                    self.chat
                        .update(cx, |chat, cx| chat.jumped(head, window, cx));
                }
                self.message_to_reveal = Some(target);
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
                feedback::failure(OPEN_MESSAGE_FAILED, error_chain(&error), window, cx);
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
