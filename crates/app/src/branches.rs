//! Moving between the branches of a conversation: editing a message and switching to another
//! version of a message.
//!
//! Every operation keeps the branches it leaves behind and stores its change before it returns.
//! Editing adds a sibling next to the message it acts on, or, for an edit that changes a user
//! message's attachments, next to its first file snapshot; switching only moves the session's
//! head and the branch choices along the way.

use adamantine_core::files::{snapshot_basename, snapshot_inner_text};
use adamantine_core::session::{Message, NodeId, Role, Session, now_iso8601};
use adamantine_storage::db::Database;

use crate::attachments::Attachment;
use crate::chat::{
    ChatContext, ChatError, Direction, open_session, push_node, snapshot_messages,
    stored_after_condensing,
};
use crate::condensing::is_file_snapshot;

/// Where `node_id` stands among the versions of its message as (zero-based index, how many there
/// are, itself included), which its Branch controls show and step through. Errors with
/// [`ChatError::NodeNotFound`] for an unknown message.
///
/// The versions of a message are its siblings, in the order they were added. A user message's
/// are instead every user message reachable from the siblings of its first file snapshot
/// (itself, when it has none) through file snapshot nodes only, in tree order, so that edits
/// which kept the attachments and edits which changed them are all versions of the one message.
/// A sibling there that is neither a file snapshot nor a user message stands for itself, as it
/// does among any other message's siblings.
pub fn siblings(session: &Session, node_id: NodeId) -> Result<(usize, usize), ChatError> {
    let versions = versions(session, node_id);
    versions
        .iter()
        .position(|&version| version == node_id)
        .map(|index| (index, versions.len()))
        .ok_or(ChatError::NodeNotFound { id: node_id })
}

/// The versions of `node_id`'s message, as [`siblings`] defines them, or none for an unknown
/// message.
fn versions(session: &Session, node_id: NodeId) -> Vec<NodeId> {
    let is_user = session
        .tree
        .node(node_id)
        .is_some_and(|node| node.message.role == Role::User);
    if !is_user {
        return session.tree.siblings_of(node_id);
    }
    let first = snapshot_run(session, node_id)
        .first()
        .copied()
        .unwrap_or(node_id);
    session
        .tree
        .siblings_of(first)
        .into_iter()
        .flat_map(|sibling| versions_from(session, sibling, true))
        .collect()
}

/// The messages `id` stands for among a user message's versions: the user messages its run
/// of file snapshots leads to, in tree order, when it is a file snapshot, and otherwise itself
/// when it is a sibling of the run's start (`top`) or a user message.
fn versions_from(session: &Session, id: NodeId, top: bool) -> Vec<NodeId> {
    let Some(node) = session.tree.node(id) else {
        return Vec::new();
    };
    if is_file_snapshot(&node.message) {
        node.children
            .iter()
            .flat_map(|&child| versions_from(session, child, false))
            .collect()
    } else if top || node.message.role == Role::User {
        vec![id]
    } else {
        Vec::new()
    }
}

/// The file snapshots directly above `node_id` on its path, oldest first: the attachments of a
/// user message.
pub(crate) fn snapshot_run(session: &Session, node_id: NodeId) -> Vec<NodeId> {
    let mut run = Vec::new();
    let mut parent = session.tree.node(node_id).and_then(|node| node.parent);
    while let Some(id) = parent {
        let Some(node) = session.tree.node(id) else {
            break;
        };
        if !is_file_snapshot(&node.message) {
            break;
        }
        run.push(id);
        parent = node.parent;
    }
    run.reverse();
    run
}

/// Moves to the version of `node_id`'s message (see [`siblings`]) in `direction` and makes the deepest
/// descendant that branch last followed the head. Returns that head.
///
/// The head and the branch choices along the whole path are stored together, so a user
/// message's file snapshots and the message itself are chosen at once. Errors with
/// [`ChatError::NoSibling`] at the end of the versions, [`ChatError::NodeNotFound`],
/// [`ChatError::SessionNotFound`] and [`ChatError::Storage`].
pub fn switch_branch(
    db: &mut Database,
    session_id: &str,
    node_id: NodeId,
    direction: Direction,
) -> Result<NodeId, ChatError> {
    let mut session = db.load_session(session_id)?;
    let (index, count) = siblings(&session, node_id)?;
    let target_index = match direction {
        Direction::Previous => index.checked_sub(1),
        Direction::Next => Some(index + 1).filter(|&next| next < count),
    }
    .ok_or(ChatError::NoSibling { node_id, direction })?;
    let target = versions(&session, node_id)[target_index];
    select_path_through(db, session_id, &mut session, target)
}

/// Makes message `message_id` of the session part of its Branch path, as choosing a message
/// search hit does: the head moves to the leaf reached by following preferred children down from
/// the message, and the head and the branch choices along the path are stored in one write, as
/// [`switch_branch`] stores them. Returns that head. A message id is its node index.
///
/// Errors with [`ChatError::SessionNotFound`] for a session that is gone,
/// [`ChatError::NodeNotFound`] for a message the session does not hold, and
/// [`ChatError::Storage`].
pub fn jump_to_message(
    db: &mut Database,
    session_id: &str,
    message_id: NodeId,
) -> Result<NodeId, ChatError> {
    let mut session = db.load_session(session_id)?;
    if session.tree.node(message_id).is_none() {
        return Err(ChatError::NodeNotFound { id: message_id });
    }
    select_path_through(db, session_id, &mut session, message_id)
}

/// Moves the head of `session` to the leaf reached through preferred children from `target`,
/// which the caller checked is a node of it, and stores that head with the branch choices along
/// the whole path. Returns the head.
///
/// # Errors
///
/// [`ChatError::NodeNotFound`] naming `target` when no path runs through it, which a node of the
/// tree never gives. When the head and choices cannot be stored, [`ChatError::SessionNotFound`]
/// if the session is no longer stored and [`ChatError::Storage`] otherwise.
fn select_path_through(
    db: &mut Database,
    session_id: &str,
    session: &mut Session,
    target: NodeId,
) -> Result<NodeId, ChatError> {
    session.tree.switch_to(target);
    let path = session.tree.current_branch_ids();
    let choices: Vec<(NodeId, NodeId)> = path.windows(2).map(|pair| (pair[0], pair[1])).collect();
    let head = path
        .last()
        .copied()
        .ok_or(ChatError::NodeNotFound { id: target })?;
    db.select_branch(session_id, &choices, head)?;
    Ok(head)
}

/// Where an edit of a user message goes: the stored message `replaced` gets a sibling, which is
/// the first of `messages`, each of them under the one before.
pub(crate) struct UserEdit {
    pub(crate) replaced: NodeId,
    pub(crate) messages: Vec<Message>,
}

/// Where the edit of user message `node_id` in `session` to `text` with `attachments` goes. Blank
/// `text`, which cannot be stored, gives no message.
///
/// When `attachments` are the message's own, by name and stored text in order, the edit is a
/// sibling of the message under its last file snapshot and stores no new one. Otherwise it is a
/// sibling of the message's first file snapshot (of the message itself, when it has none) with a
/// fresh file snapshot of each of `attachments`; the files it kept hold the text they were stored
/// with, because that is the text an edit is seeded with. Errors with
/// [`ChatError::NodeNotFound`] for an unknown message and [`ChatError::NotEditable`] for one
/// that is not the user's.
pub(crate) fn user_edit(
    session: &Session,
    node_id: NodeId,
    text: &str,
    attachments: &[Attachment],
) -> Result<UserEdit, ChatError> {
    let node = session
        .tree
        .node(node_id)
        .ok_or(ChatError::NodeNotFound { id: node_id })?;
    if node.message.role != Role::User {
        return Err(ChatError::NotEditable {
            node_id,
            role: node.message.role,
        });
    }
    let run = snapshot_run(session, node_id);
    let kept = run.len() == attachments.len()
        && run.iter().zip(attachments).all(|(&id, attachment)| {
            session.tree.node(id).is_some_and(|snapshot| {
                let content = &snapshot.message.content;
                snapshot_basename(content).as_deref() == Some(attachment.basename())
                    && snapshot_inner_text(content) == attachment.text()
            })
        });
    let (replaced, mut messages) = if kept {
        (node_id, Vec::new())
    } else {
        let first = run.first().copied().unwrap_or(node_id);
        (first, snapshot_messages(attachments))
    };
    if !text.trim().is_empty() {
        messages.push(edited(&node.message, text));
    }
    Ok(UserEdit { replaced, messages })
}

/// `original` with `text` in place of its text, written now.
fn edited(original: &Message, text: &str) -> Message {
    Message {
        timestamp: now_iso8601(),
        content: text.to_owned(),
        thought_seconds: None,
        ..original.clone()
    }
}

/// Stores `new_text` as a sibling of the assistant reply `node_id`, which stays as it was, and
/// makes it the head. Nothing is generated. Returns the new reply. Errors with
/// [`ChatError::EmptyMessage`] for a blank text, [`ChatError::NotEditable`] for a message that is
/// not the assistant's, [`ChatError::NodeNotFound`] for an unknown message,
/// [`ChatError::SessionNotFound`] for an unknown session, and [`ChatError::Storage`] when the
/// database cannot be read or written.
pub fn edit_reply(
    ctx: &ChatContext,
    session_id: &str,
    node_id: NodeId,
    new_text: &str,
) -> Result<NodeId, ChatError> {
    if new_text.trim().is_empty() {
        return Err(ChatError::EmptyMessage);
    }
    stored_after_condensing(|| {
        let (mut db, mut session) = open_session(ctx, session_id)?;
        let original = session
            .tree
            .node(node_id)
            .ok_or(ChatError::NodeNotFound { id: node_id })?;
        let role = original.message.role;
        if role != Role::Assistant {
            return Err(ChatError::NotEditable { node_id, role });
        }
        let (parent, message) = (original.parent, edited(&original.message, new_text));
        let node = push_node(&mut session, parent, message);
        let id = node.id;
        db.append_nodes(session_id, &[node])?;
        Ok(id)
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use adamantine_core::session::Node;
    use serde_json::Value;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::chat::StopHandle;
    use crate::chat::tests::{
        self, Store, all_events, api_url, contents, context, refusal, sse_body, start, store,
        stored,
    };
    use crate::chat::turn::{Ask, TurnEvent};

    /// Serves one reply per request, in the order given.
    async fn replies(texts: &[&str]) -> MockServer {
        let server = MockServer::start().await;
        for text in texts {
            Mock::given(method("POST"))
                .and(path("/v1/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(&[text])))
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        server
    }

    /// Runs the turn `ask` asks and returns the reply it stored.
    async fn reply_to(ctx: &ChatContext, store: &Store, ask: Ask) -> NodeId {
        let mut running = start(ctx, &store.session_id, ask, StopHandle::default());
        let events = all_events(&mut running).await;
        events
            .iter()
            .find_map(|event| match event {
                TurnEvent::ReplyStored { node_id } => Some(*node_id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("the reply did not finish: {events:?}"))
    }

    async fn say(ctx: &ChatContext, store: &Store, text: &str) -> NodeId {
        reply_to(ctx, store, tests::say(text)).await
    }

    /// An edit of user message `node_id` to `text`, without attachments.
    fn edit(node_id: NodeId, text: &str) -> Ask {
        Ask::Edit {
            node_id,
            text: text.to_owned(),
            attachments: Vec::new(),
        }
    }

    async fn prompts(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .expect("requests are recorded")
            .iter()
            .map(|request| {
                let body: Value = serde_json::from_slice(&request.body).expect("body is JSON");
                body["prompt"].as_str().expect("prompt is text").to_owned()
            })
            .collect()
    }

    fn reload(path: &Path, session_id: &str) -> Session {
        Database::open(path, None)
            .expect("database opens")
            .load_session(session_id)
            .expect("session loads")
    }

    #[tokio::test]
    async fn retrying_a_reply_adds_a_sibling_and_keeps_the_old_reply() {
        let store = store();
        let server = replies(&["first answer", "second answer"]).await;
        let ctx = context(&store, &api_url(&server));
        let reply = say(&ctx, &store, "Hello").await;

        let second = reply_to(&ctx, &store, Ask::RetryReply(reply)).await;

        let session = reload(&store.path, &store.session_id);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "first answer".to_owned()),
                (Role::Assistant, "second answer".to_owned())
            ]
        );
        assert_eq!(session.tree.head(), Some(second));
        assert_eq!(siblings(&session, reply).expect("node exists"), (0, 2));
        assert_eq!(siblings(&session, second).expect("node exists"), (1, 2));
        let prompts = prompts(&server).await;
        assert_eq!(prompts[0], prompts[1], "the same prompt is asked again");
    }

    #[tokio::test]
    async fn retrying_an_earlier_reply_asks_only_for_the_path_to_its_user_message() {
        let store = store();
        let server = replies(&["alpha", "beta", "gamma"]).await;
        let ctx = context(&store, &api_url(&server));
        let first_reply = say(&ctx, &store, "Opening question").await;
        say(&ctx, &store, "Follow-up question").await;

        let regenerated = reply_to(&ctx, &store, Ask::RetryReply(first_reply)).await;

        let prompts = prompts(&server).await;
        assert!(prompts[2].contains("Opening question"), "{}", prompts[2]);
        assert!(!prompts[2].contains("Follow-up question"), "{}", prompts[2]);
        assert!(!prompts[2].contains("alpha"), "{}", prompts[2]);
        let session = reload(&store.path, &store.session_id);
        assert_eq!(session.tree.node_count(), 5, "the old branch stays");
        assert_eq!(session.tree.current_branch_ids(), [0, regenerated]);
        assert_eq!(
            session.tree.node(regenerated).and_then(|n| n.parent),
            Some(0)
        );
    }

    #[tokio::test]
    async fn only_a_reply_to_a_user_message_can_be_retried() {
        let store = store();
        let server = replies(&["answer"]).await;
        let ctx = context(&store, &api_url(&server));
        let reply = say(&ctx, &store, "Hello").await;
        let user = 0;

        assert!(matches!(
            refusal(&ctx, &store.session_id, Ask::RetryReply(user)).await,
            ChatError::NotRetryable { node_id: 0 }
        ));
        assert!(matches!(
            refusal(&ctx, &store.session_id, Ask::RetryReply(99)).await,
            ChatError::NodeNotFound { id: 99 }
        ));
        assert!(matches!(
            refusal(&ctx, "no-such-session", Ask::RetryReply(reply)).await,
            ChatError::SessionNotFound { .. }
        ));
        assert_eq!(stored(&store).tree.node_count(), 2);
    }

    #[tokio::test]
    async fn editing_a_user_message_adds_a_sibling_and_answers_it() {
        let store = store();
        let server = replies(&["alpha", "beta", "gamma"]).await;
        let ctx = context(&store, &api_url(&server));
        say(&ctx, &store, "Opening question").await;
        say(&ctx, &store, "Tell me more").await;

        let reply = reply_to(&ctx, &store, edit(2, "Change the subject")).await;
        let new_user = 4;

        let prompts = prompts(&server).await;
        assert!(prompts[2].contains("Opening question"), "{}", prompts[2]);
        assert!(prompts[2].contains("alpha"), "{}", prompts[2]);
        assert!(prompts[2].contains("Change the subject"), "{}", prompts[2]);
        assert!(!prompts[2].contains("Tell me more"), "{}", prompts[2]);
        assert!(!prompts[2].contains("beta"), "{}", prompts[2]);
        let session = reload(&store.path, &store.session_id);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Opening question".to_owned()),
                (Role::Assistant, "alpha".to_owned()),
                (Role::User, "Tell me more".to_owned()),
                (Role::Assistant, "beta".to_owned()),
                (Role::User, "Change the subject".to_owned()),
                (Role::Assistant, "gamma".to_owned()),
            ]
        );
        assert_eq!(session.tree.current_branch_ids(), [0, 1, new_user, reply]);
        assert_eq!(siblings(&session, 2).expect("node exists"), (0, 2));
        assert_eq!(siblings(&session, new_user).expect("node exists"), (1, 2));
    }

    #[tokio::test]
    async fn editing_the_first_message_adds_a_sibling_root() {
        let store = store();
        let server = replies(&["alpha", "beta"]).await;
        let ctx = context(&store, &api_url(&server));
        say(&ctx, &store, "Opening question").await;

        reply_to(&ctx, &store, edit(0, "Better opening")).await;
        let new_root = 2;

        let session = reload(&store.path, &store.session_id);
        assert_eq!(siblings(&session, 0).expect("node exists"), (0, 2));
        assert_eq!(siblings(&session, new_root).expect("node exists"), (1, 2));
        assert_eq!(session.tree.current_branch_ids().len(), 2);
        assert_eq!(session.tree.current_branch_ids()[0], new_root);
    }

    #[tokio::test]
    async fn editing_a_reply_adds_a_sibling_without_asking_the_model() {
        let store = store();
        let server = replies(&["alpha"]).await;
        let ctx = context(&store, &api_url(&server));
        let reply = say(&ctx, &store, "Hello").await;

        let node_id =
            edit_reply(&ctx, &store.session_id, reply, "  my own words\n").expect("edit is stored");

        let session = reload(&store.path, &store.session_id);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "alpha".to_owned()),
                (Role::Assistant, "  my own words\n".to_owned())
            ]
        );
        assert_eq!(session.tree.head(), Some(node_id));
        assert_eq!(siblings(&session, node_id).expect("node exists"), (1, 2));
        assert_eq!(prompts(&server).await.len(), 1, "no second request is made");
    }

    #[tokio::test]
    async fn editing_a_message_above_a_summary_branches_without_the_summary() {
        let mut store = store();
        let server = replies(&["alpha", "beta", "gamma"]).await;
        let ctx = context(&store, &api_url(&server));
        say(&ctx, &store, "Opening").await;
        let second_reply = say(&ctx, &store, "Middle").await;
        store
            .reader
            .splice_message(
                &store.session_id,
                1,
                &Message::new(Role::Summary, "They opened.".to_owned()),
            )
            .expect("summary is spliced");

        reply_to(&ctx, &store, edit(0, "Reopening")).await;

        let session = stored(&store);
        assert_eq!(
            contents_of_branch(&session),
            [
                (Role::User, "Reopening".to_owned()),
                (Role::Assistant, "gamma".to_owned())
            ]
        );
        assert!(!prompts(&server).await[2].contains("They opened."));
        session
            .tree
            .node(second_reply)
            .expect("the old branch is kept");
    }

    fn contents_of_branch(session: &Session) -> Vec<(Role, String)> {
        session
            .tree
            .branch_path()
            .into_iter()
            .map(|message| (message.role, message.content.clone()))
            .collect()
    }

    #[tokio::test]
    async fn edits_to_a_blank_text_an_unknown_message_or_a_summary_are_refused() {
        let mut store = store();
        let server = replies(&["alpha"]).await;
        let ctx = context(&store, &api_url(&server));
        say(&ctx, &store, "Hello").await;
        store
            .reader
            .append_nodes(
                &store.session_id,
                &[Node {
                    id: 2,
                    parent: Some(1),
                    children: Vec::new(),
                    message: Message::new(Role::Summary, "earlier events".to_owned()),
                }],
            )
            .expect("summary is stored");

        let blank = refusal(&ctx, &store.session_id, edit(0, " \n")).await;
        let unknown = refusal(&ctx, &store.session_id, edit(99, "text")).await;
        let summary = refusal(&ctx, &store.session_id, edit(2, "text")).await;

        assert!(matches!(blank, ChatError::EmptyMessage));
        assert!(matches!(unknown, ChatError::NodeNotFound { id: 99 }));
        assert!(matches!(
            summary,
            ChatError::NotEditable {
                node_id: 2,
                role: Role::Summary
            }
        ));
        assert!(matches!(
            edit_reply(&ctx, &store.session_id, 0, "text"),
            Err(ChatError::NotEditable {
                node_id: 0,
                role: Role::User
            })
        ));
        assert!(matches!(
            edit_reply(&ctx, &store.session_id, 1, " "),
            Err(ChatError::EmptyMessage)
        ));
        assert_eq!(stored(&store).tree.node_count(), 3);
        assert_eq!(prompts(&server).await.len(), 1);
    }

    #[tokio::test]
    async fn switching_moves_between_siblings_and_lands_on_the_deepest_preferred_descendant() {
        let mut store = store();
        let server = replies(&["alpha", "beta", "gamma"]).await;
        let ctx = context(&store, &api_url(&server));
        let first_reply = say(&ctx, &store, "Opening question").await;
        let deep_reply = say(&ctx, &store, "Tell me more").await;
        let regenerated = reply_to(&ctx, &store, Ask::RetryReply(first_reply)).await;
        let session_id = store.session_id.clone();

        let previous = switch_branch(
            &mut store.reader,
            &session_id,
            regenerated,
            Direction::Previous,
        )
        .expect("there is a previous sibling");

        assert_eq!(
            previous, deep_reply,
            "the branch's own continuation is shown"
        );
        let session = reload(&store.path, &session_id);
        assert_eq!(session.tree.head(), Some(deep_reply));
        assert_eq!(
            session.tree.current_branch_ids(),
            [0, first_reply, 2, deep_reply]
        );

        let next = switch_branch(&mut store.reader, &session_id, first_reply, Direction::Next)
            .expect("there is a next sibling");

        assert_eq!(next, regenerated);
        assert_eq!(
            reload(&store.path, &session_id).tree.head(),
            Some(regenerated)
        );
    }

    #[tokio::test]
    async fn switching_back_returns_to_the_branch_last_followed_below_an_edited_message() {
        let mut store = store();
        let server = replies(&["alpha", "beta", "gamma", "delta"]).await;
        let ctx = context(&store, &api_url(&server));
        say(&ctx, &store, "Opening question").await;
        say(&ctx, &store, "Tell me more").await;
        let edited_reply = reply_to(&ctx, &store, edit(2, "Change the subject")).await;
        let edited_user = 4;
        let session_id = store.session_id.clone();

        let old_head = switch_branch(
            &mut store.reader,
            &session_id,
            edited_user,
            Direction::Previous,
        )
        .expect("there is a previous sibling");
        let back = switch_branch(&mut store.reader, &session_id, 2, Direction::Next)
            .expect("there is a next sibling");

        assert_eq!(old_head, 3);
        assert_eq!(back, edited_reply);
    }

    #[tokio::test]
    async fn a_message_without_a_neighbour_in_that_direction_does_not_move() {
        let mut store = store();
        let server = replies(&["alpha", "beta"]).await;
        let ctx = context(&store, &api_url(&server));
        let reply = say(&ctx, &store, "Hello").await;
        let session_id = store.session_id.clone();

        assert!(matches!(
            switch_branch(&mut store.reader, &session_id, reply, Direction::Next),
            Err(ChatError::NoSibling { node_id: 1, .. })
        ));
        assert!(matches!(
            switch_branch(&mut store.reader, &session_id, 99, Direction::Next),
            Err(ChatError::NodeNotFound { id: 99 })
        ));
        assert!(matches!(
            switch_branch(&mut store.reader, "no-such-session", reply, Direction::Next),
            Err(ChatError::SessionNotFound { .. })
        ));
        assert_eq!(reload(&store.path, &session_id).tree.head(), Some(reply));
    }

    #[tokio::test]
    async fn the_next_message_after_switching_sends_exactly_the_visible_branch() {
        let mut store = store();
        let server = replies(&["alpha", "beta", "gamma", "delta"]).await;
        let ctx = context(&store, &api_url(&server));
        let first_reply = say(&ctx, &store, "Opening question").await;
        say(&ctx, &store, "Tell me more").await;
        let regenerated = reply_to(&ctx, &store, Ask::RetryReply(first_reply)).await;
        let session_id = store.session_id.clone();
        switch_branch(
            &mut store.reader,
            &session_id,
            regenerated,
            Direction::Previous,
        )
        .expect("there is a previous sibling");

        say(&ctx, &store, "And then").await;

        let prompts = prompts(&server).await;
        let last = &prompts[3];
        let positions: Vec<usize> = [
            "Opening question",
            "alpha",
            "Tell me more",
            "beta",
            "And then",
        ]
        .iter()
        .map(|text| {
            last.find(text)
                .unwrap_or_else(|| panic!("{text} missing: {last}"))
        })
        .collect();
        assert!(positions.is_sorted(), "{last}");
        assert!(!last.contains("gamma"), "{last}");
    }
}
