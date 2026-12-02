//! Moving between the branches of a conversation: regenerating a reply, editing a message and
//! switching to a sibling.
//!
//! Every operation keeps the branches it leaves behind and stores its change before it returns.
//! Retrying and editing add a sibling next to the message they act on; switching only moves the
//! session's head and the branch choices along the way.

use adamantine_core::session::{Message, NodeId, Role, Session, now_iso8601};
use adamantine_storage::db::Database;

use crate::chat::{
    ChatContext, ChatError, Direction, Generation, ReplyTarget, StopHandle, append_message,
    load_existing, open_session, start_generation,
};

/// What an edit produced.
pub enum EditOutcome {
    /// A user message was edited and its new sibling is being answered.
    Generating(Generation),
    /// A reply was edited and its new sibling is stored; nothing is generated.
    Stored { node_id: NodeId },
}

/// Where `node_id` stands among its siblings as (zero-based index, how many there are, itself
/// included). Errors with [`ChatError::NodeNotFound`] for an unknown message.
pub fn siblings(session: &Session, node_id: NodeId) -> Result<(usize, usize), ChatError> {
    session
        .tree
        .sibling_info(node_id)
        .ok_or(ChatError::NodeNotFound { id: node_id })
}

/// Moves to the sibling of `node_id` in `direction` and makes the deepest descendant that
/// branch last followed the head. Returns that head.
///
/// The head and the branch choices are stored together. Errors with [`ChatError::NoSibling`] at
/// the end of the siblings, [`ChatError::NodeNotFound`], [`ChatError::SessionNotFound`] and
/// [`ChatError::Storage`].
pub fn switch_branch(
    db: &mut Database,
    session_id: &str,
    node_id: NodeId,
    direction: Direction,
) -> Result<NodeId, ChatError> {
    let mut session = load_existing(db, session_id)?;
    let (index, count) = siblings(&session, node_id)?;
    let target_index = match direction {
        Direction::Previous => index.checked_sub(1),
        Direction::Next => Some(index + 1).filter(|&next| next < count),
    }
    .ok_or(ChatError::NoSibling { node_id, direction })?;
    let target = session.tree.siblings_of(node_id)[target_index];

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

/// Asks for another reply to the user message that the reply `assistant_node` answers and
/// stores it as a sibling of that reply.
///
/// The prompt is the branch from the first message down to that user message, wherever the
/// session's head is, and the head moves to the new reply once it is stored. Events and storage
/// order are those of [`crate::chat::send`]. Errors with [`ChatError::NotRetryable`] when the
/// message is not an assistant reply to a user message, plus the errors of
/// [`crate::chat::retry`].
pub fn retry_reply(
    ctx: &ChatContext,
    session_id: &str,
    assistant_node: NodeId,
    stop: StopHandle,
) -> Result<Generation, ChatError> {
    let (db, mut session) = open_session(ctx, session_id)?;
    let node = session
        .tree
        .node(assistant_node)
        .ok_or(ChatError::NodeNotFound { id: assistant_node })?;
    let user_node = node
        .parent
        .filter(|&parent| {
            node.message.role == Role::Assistant
                && session
                    .tree
                    .node(parent)
                    .is_some_and(|parent| parent.message.role == Role::User)
        })
        .ok_or(ChatError::NotRetryable {
            node_id: assistant_node,
        })?;
    session.tree.set_head(Some(user_node));
    start_generation(
        ctx,
        db,
        session,
        session_id,
        ReplyTarget::Answer(user_node),
        stop,
    )
}

/// Stores `new_text` as a sibling of the message `node_id`, which stays as it was.
///
/// An edited user message is then answered, as [`crate::chat::send`] does, and an edited reply is
/// only stored. The new message takes over everything of the old one but its text, and becomes
/// the head. Errors with [`ChatError::EmptyMessage`] for a blank text,
/// [`ChatError::NotEditable`] for a message that is neither the user's nor the assistant's, plus
/// the errors of [`retry_reply`].
pub fn edit_message(
    ctx: &ChatContext,
    session_id: &str,
    node_id: NodeId,
    new_text: &str,
    stop: StopHandle,
) -> Result<EditOutcome, ChatError> {
    if new_text.trim().is_empty() {
        return Err(ChatError::EmptyMessage);
    }
    let (mut db, mut session) = open_session(ctx, session_id)?;
    let original = session
        .tree
        .node(node_id)
        .ok_or(ChatError::NodeNotFound { id: node_id })?;
    let role = original.message.role;
    if !matches!(role, Role::User | Role::Assistant) {
        return Err(ChatError::NotEditable { node_id, role });
    }
    let parent = original.parent;
    let edited = Message {
        timestamp: now_iso8601(),
        content: new_text.to_owned(),
        thought_seconds: None,
        ..original.message.clone()
    };
    let new_node = append_message(&mut db, session_id, &mut session, parent, edited)?;
    Ok(match role {
        Role::User => EditOutcome::Generating(start_generation(
            ctx,
            db,
            session,
            session_id,
            ReplyTarget::Answer(new_node),
            stop,
        )?),
        _ => EditOutcome::Stored { node_id: new_node },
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
    use crate::chat::tests::{
        Store, all_events, api_url, contents, context, sse_body, store, stored,
    };
    use crate::chat::{self, ChatEvent};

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

    async fn say(ctx: &ChatContext, store: &Store, text: &str) -> NodeId {
        let mut generation = chat::send(ctx, &store.session_id, text, &[], StopHandle::default())
            .expect("send starts");
        match all_events(&mut generation).await.last() {
            Some(ChatEvent::Finished { node_id }) => *node_id,
            other => panic!("the reply did not finish: {other:?}"),
        }
    }

    async fn finished(mut generation: Generation) -> NodeId {
        match all_events(&mut generation).await.last() {
            Some(ChatEvent::Finished { node_id }) => *node_id,
            other => panic!("the reply did not finish: {other:?}"),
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

        let retried = retry_reply(&ctx, &store.session_id, reply, StopHandle::default())
            .expect("retry starts");
        let second = finished(retried).await;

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

        let generation = retry_reply(&ctx, &store.session_id, first_reply, StopHandle::default())
            .expect("retry starts");
        let regenerated = finished(generation).await;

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
            retry_reply(&ctx, &store.session_id, user, StopHandle::default()),
            Err(ChatError::NotRetryable { node_id: 0 })
        ));
        assert!(matches!(
            retry_reply(&ctx, &store.session_id, 99, StopHandle::default()),
            Err(ChatError::NodeNotFound { id: 99 })
        ));
        assert!(matches!(
            retry_reply(&ctx, "no-such-session", reply, StopHandle::default()),
            Err(ChatError::SessionNotFound { .. })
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

        let outcome = edit_message(
            &ctx,
            &store.session_id,
            2,
            "Change the subject",
            StopHandle::default(),
        )
        .expect("edit starts");
        let EditOutcome::Generating(generation) = outcome else {
            panic!("editing a user message generates a reply");
        };
        let new_user = generation.prompt_head;
        let reply = finished(generation).await;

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

        let outcome = edit_message(
            &ctx,
            &store.session_id,
            0,
            "Better opening",
            StopHandle::default(),
        )
        .expect("edit starts");
        let EditOutcome::Generating(generation) = outcome else {
            panic!("editing a user message generates a reply");
        };
        let new_root = generation.prompt_head;
        finished(generation).await;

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

        let outcome = edit_message(
            &ctx,
            &store.session_id,
            reply,
            "  my own words\n",
            StopHandle::default(),
        )
        .expect("edit is stored");

        let EditOutcome::Stored { node_id } = outcome else {
            panic!("editing a reply does not generate");
        };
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
                4,
                1,
                &Message::new(Role::Summary, "They opened.".to_owned()),
            )
            .expect("summary is spliced");

        let edited = edit_message(
            &ctx,
            &store.session_id,
            0,
            "Reopening",
            StopHandle::default(),
        )
        .expect("the edit above the summary is allowed");
        let EditOutcome::Generating(generation) = edited else {
            panic!("an edited user message is answered");
        };
        finished(generation).await;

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
            .append_node(
                &store.session_id,
                &Node {
                    id: 2,
                    parent: Some(1),
                    children: Vec::new(),
                    message: Message::new(Role::Summary, "earlier events".to_owned()),
                },
            )
            .expect("summary is stored");
        let edit = |node_id: NodeId, text: &str| {
            edit_message(
                &ctx,
                &store.session_id,
                node_id,
                text,
                StopHandle::default(),
            )
        };

        assert!(matches!(edit(0, " \n"), Err(ChatError::EmptyMessage)));
        assert!(matches!(
            edit(99, "text"),
            Err(ChatError::NodeNotFound { id: 99 })
        ));
        assert!(matches!(
            edit(2, "text"),
            Err(ChatError::NotEditable {
                node_id: 2,
                role: Role::Summary
            })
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
        let regenerated = finished(
            retry_reply(&ctx, &store.session_id, first_reply, StopHandle::default())
                .expect("retry starts"),
        )
        .await;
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
        let EditOutcome::Generating(generation) = edit_message(
            &ctx,
            &store.session_id,
            2,
            "Change the subject",
            StopHandle::default(),
        )
        .expect("edit starts") else {
            panic!("editing a user message generates a reply");
        };
        let edited_user = generation.prompt_head;
        let edited_reply = finished(generation).await;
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
        let regenerated = finished(
            retry_reply(&ctx, &store.session_id, first_reply, StopHandle::default())
                .expect("retry starts"),
        )
        .await;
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
