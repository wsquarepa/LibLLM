//! Condensing (ADR-0031): replacing the older part of a branch path with a Summary once the next
//! turn prompt nears the context limit, keeping the newest messages verbatim.
//!
//! A turn makes the Summary it needs itself (see [`crate::chat::turn::run_turn`]);
//! [`run_condensing`] makes one on its own, and makes the text of a stored Summary again.

use std::collections::HashMap;
use std::ops::Range;

use adamantine_core::files::{FileToSummarize, files_to_summarize_from_messages, is_snapshot};
use adamantine_core::session::{Message, Node, NodeId, Role, Session};
use adamantine_core::text::error_chain;
use adamantine_protocol::ApiError;
use adamantine_protocol::summarize::{MAX_CONVERSATION_SUMMARY_TOKENS, SAFETY_PAD, Summarizer};
use adamantine_storage::{DbError, db::Database};
use thiserror::Error;
use tokio::sync::mpsc;

use crate::chat::turn::{Ask, Storing, Turn, TurnEvent, asked, open_turn};
use crate::chat::{ChatContext, ChatError, StopHandle, TurnOverrides, open_session};
use crate::file_summarizer::{FileSummarizer, FileSummaryError};
use crate::prompt::{RoleNames, TurnPrompt};

/// What a front end tells the user while condensing runs: the desktop app's status line, and
/// `admc`'s stderr.
pub const CONDENSING_STATUS: &str = "Condensing conversation\u{2026}";

/// What condensing did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condensed {
    /// Condensing is off, the next turn prompt is within the trigger, or nothing is old enough.
    NotNeeded,
    /// The Summary is stored as `summary`, standing in for `condensed` messages above it.
    Stored { summary: NodeId, condensed: usize },
    /// It was stopped before the Summary was stored, so nothing was.
    Cancelled,
}

#[derive(Debug, Error)]
pub enum CondenseError {
    #[error("the conversation could not be read")]
    Read(#[source] ChatError),
    #[error("the next turn prompt could not be counted")]
    Count(#[source] ApiError),
    #[error("the summary request to {url} failed")]
    Request {
        url: String,
        #[source]
        source: ApiError,
    },
    #[error("the summary request to {url} returned no text")]
    EmptySummary { url: String },
    #[error("a summary cannot be empty")]
    BlankEdit,
    #[error("message {node_id} of session {session_id} is not a summary")]
    NotSummary { session_id: String, node_id: NodeId },
    #[error("summary {node_id} of session {session_id} has no earlier messages to summarize")]
    NoSummaryRange { session_id: String, node_id: NodeId },
    #[error("message {node_id} of session {session_id} changed before the summary could be saved")]
    BranchChanged { session_id: String, node_id: NodeId },
    /// The database failed a read or a write, as the Summary is planned or stored.
    #[error("the conversation's database could not be read or written")]
    Storage(#[from] DbError),
    #[error("the summaries of the attached files could not be made")]
    FileSummaries(#[source] FileSummaryError),
    #[error("the condensing task did not finish")]
    Interrupted(#[source] tokio::task::JoinError),
}

/// Replaces the text of Summary `node_id` in `session_id` without changing its branch links.
/// `original` is the stored text the edit started from. Errors if the text is blank, the
/// Summary has changed, or it cannot be read or stored.
pub fn edit_summary(
    db: &mut Database,
    session_id: &str,
    node_id: NodeId,
    original: &str,
    text: &str,
) -> Result<(), CondenseError> {
    if text.trim().is_empty() {
        return Err(CondenseError::BlankEdit);
    }
    let session = db
        .load_session(session_id)
        .map_err(|error| CondenseError::Read(error.into()))?;
    let summary = summary_node(&session, session_id, node_id)?;
    if summary.message.content != original {
        return Err(CondenseError::BranchChanged {
            session_id: session_id.to_owned(),
            node_id,
        });
    }
    store_summary_text(db, session_id, summary, text)
}

fn summary_node<'a>(
    session: &'a Session,
    session_id: &str,
    node_id: NodeId,
) -> Result<&'a Node, CondenseError> {
    let node = session
        .tree
        .node(node_id)
        .ok_or(CondenseError::Read(ChatError::NodeNotFound { id: node_id }))?;
    if node.message.role != Role::Summary {
        return Err(CondenseError::NotSummary {
            session_id: session_id.to_owned(),
            node_id,
        });
    }
    Ok(node)
}

fn store_summary_text(
    db: &mut Database,
    session_id: &str,
    summary: &Node,
    text: &str,
) -> Result<(), CondenseError> {
    let mut node = summary.clone();
    node.message.content = text.to_owned();
    db.upsert_message(session_id, &node)
        .map_err(CondenseError::Storage)
}

#[derive(Debug)]
enum SummaryDestination {
    SpliceAfter(Node),
    Replace(Node),
}

/// What a Summary of a branch is to stand in for, and where it goes.
#[derive(Debug)]
pub(crate) struct CondensePlan {
    session_id: String,
    destination: SummaryDestination,
    scenario: Option<String>,
    /// The previous Summary, if any, then the condensed messages, with the names filled in.
    request: Vec<Message>,
    condensed: usize,
}

/// What [`run_condensing`] makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    /// A Summary of the older part of the branch, if its next reply makes that due.
    IfDue,
    /// The text of this Summary, over the same messages.
    Again(NodeId),
}

/// Makes the Summary `wanted` in `session_id`, outside a turn, with the context `read_context`
/// reads, which may block. Returns the work, to be spawned on a tokio runtime, and what it reports:
/// [`TurnEvent::Condensing`] once the Summary is asked for, if it is, and then
/// [`TurnEvent::Condensed`], with why the Summary could not be planned, made or stored. A stop
/// before the Summary arrives stores nothing.
pub fn run_condensing(
    read_context: impl FnOnce() -> Result<ChatContext, ChatError> + Send + 'static,
    session_id: String,
    wanted: Wanted,
    stop: StopHandle,
) -> (
    impl Future<Output = ()> + Send + 'static,
    mpsc::Receiver<TurnEvent>,
) {
    let (events_tx, events) = mpsc::channel(2);
    let work = async move {
        let outcome = condense(read_context, session_id, wanted, &stop, &events_tx).await;
        // A receiver that is gone has nobody left to tell.
        events_tx.send(TurnEvent::Condensed(outcome)).await.ok();
    };
    (work, events)
}

async fn condense(
    read_context: impl FnOnce() -> Result<ChatContext, ChatError> + Send + 'static,
    session_id: String,
    wanted: Wanted,
    stop: &StopHandle,
    events: &mpsc::Sender<TurnEvent>,
) -> Result<Condensed, CondenseError> {
    let planning = async {
        let ctx = tokio::task::spawn_blocking(read_context)
            .await
            .map_err(CondenseError::Interrupted)?
            .map_err(CondenseError::Read)?;
        let plan = match wanted {
            Wanted::IfDue => {
                let next = Turn {
                    session_id,
                    ask: Ask::Answer { speaker: None },
                    overrides: TurnOverrides::default(),
                    storing: Storing::MessageFirst,
                };
                plan(&ctx, &next).await?
            }
            Wanted::Again(summary) => Some(plan_regeneration(&ctx, &session_id, summary).await?),
        };
        Ok::<_, CondenseError>(plan.map(|plan| (ctx, plan)))
    };
    let planned = tokio::select! {
        biased;
        () = stop.stopped() => return Ok(Condensed::Cancelled),
        planned = planning => planned?,
    };
    let Some((ctx, plan)) = planned else {
        return Ok(Condensed::NotNeeded);
    };
    events.send(TurnEvent::Condensing).await.ok();
    plan.run(&ctx, stop).await
}

/// Whether the branch `turn` is answered from is due for condensing, and what condensing it
/// covers. That is the branch its first reply is written after. The prompt counted is the one
/// [`crate::chat::turn::read_prompt`] reads, of the member asked for where the turn names or
/// implies one.
///
/// `None` when condensing is off, when that prompt is within `trigger_percent` of the context
/// limit, or when every message after the last Summary is kept verbatim: the `keep_last` newest
/// units, and besides them the user message the reply is to answer, when one ends the branch.
///
/// The range runs from the last Summary up to the oldest kept unit. A unit is a user message with
/// the file snapshots directly above it, or any other single message, so the splice point never
/// falls inside one; the newest unit is always kept, because a Summary has to sit above a kept
/// message to stay on the branch path.
///
/// Errors with [`CondenseError::Read`] when the session or what the prompt names cannot be read,
/// or the ask does not fit the session, [`CondenseError::Count`] when the prompt cannot be
/// counted, and [`CondenseError::Interrupted`] when the blocking read does not finish.
async fn plan(ctx: &ChatContext, turn: &Turn) -> Result<Option<CondensePlan>, CondenseError> {
    let (read_ctx, read_turn) = (ctx.clone(), turn.clone());
    plan_read(ctx, turn, move || open_turn(&read_ctx, &read_turn)).await
}

/// [`plan`] for the session that `open` reads, on the branch the turn goes on from.
pub(crate) async fn plan_read(
    ctx: &ChatContext,
    turn: &Turn,
    open: impl FnOnce() -> Result<(Database, Session), ChatError> + Send + 'static,
) -> Result<Option<CondensePlan>, CondenseError> {
    if !ctx.summarization.enabled {
        return Ok(None);
    }
    let (read_ctx, read_turn) = (ctx.clone(), turn.clone());
    let read = tokio::task::spawn_blocking(move || {
        let (db, session) = open().map_err(CondenseError::Read)?;
        read_branch(&read_ctx, &db, session, &read_turn)
    })
    .await
    .map_err(CondenseError::Interrupted)??;
    let Some((prompt, plan)) = read else {
        return Ok(None);
    };
    let tokens = ctx
        .token_counter
        .count_authoritative(&prompt.render(0).text)
        .await
        .map_err(CondenseError::Count)?;
    let trigger = ctx.summarization.effective_trigger_percent();
    let over_trigger = tokens * 100 > ctx.context_limit * usize::from(trigger);
    tracing::info!(
        session_id = turn.session_id,
        tokens,
        context_limit = ctx.context_limit,
        trigger_percent = trigger,
        over_trigger,
        condensable = plan.condensed,
        "condensing.plan"
    );
    Ok(over_trigger.then_some(plan))
}

/// Plans a new summary over the same range as Summary `node_id` in `session_id`.
/// Its ancestors determine the range regardless of the active Branch or automatic trigger.
/// Errors when the Summary or its range cannot be read, or no earlier messages exist.
async fn plan_regeneration(
    ctx: &ChatContext,
    session_id: &str,
    node_id: NodeId,
) -> Result<CondensePlan, CondenseError> {
    let (ctx, session_id) = (ctx.clone(), session_id.to_owned());
    tokio::task::spawn_blocking(move || {
        let (db, mut session) = open_session(&ctx, &session_id).map_err(CondenseError::Read)?;
        let summary = summary_node(&session, &session_id, node_id)?.clone();
        session.tree.set_head(summary.parent);
        let branch = session.tree.branch_path();
        if branch.is_empty() {
            return Err(CondenseError::NoSummaryRange {
                session_id,
                node_id,
            });
        }
        let span = after_last_summary(&branch)..branch.len();
        let names = RoleNames::of(&session, &db)?;
        Ok(CondensePlan {
            session_id,
            destination: SummaryDestination::Replace(summary),
            scenario: session.scenario.clone(),
            request: summary_request(&branch, span.clone(), names.as_ref()),
            condensed: span.len(),
        })
    })
    .await
    .map_err(CondenseError::Interrupted)?
}

/// The prompt [`plan`] counts and the plan for condensing the branch it is written after, or
/// `None` when none of that branch can be condensed.
fn read_branch(
    ctx: &ChatContext,
    db: &Database,
    session: Session,
    turn: &Turn,
) -> Result<Option<(TurnPrompt, CondensePlan)>, CondenseError> {
    let asked = asked(session, &turn.ask).map_err(CondenseError::Read)?;
    let session = &asked.session;
    let branch = session.tree.branch_path();
    let span = condensed_span(&branch, ctx.summarization.keep_last);
    let last = session.tree.current_branch_ids()[..span.end]
        .last()
        .copied();
    let Some(parent) = last.filter(|_| !span.is_empty()) else {
        return Ok(None);
    };
    let parent = session
        .tree
        .node(parent)
        .ok_or(CondenseError::Read(ChatError::NodeNotFound { id: parent }))?;
    let names = RoleNames::of(session, db)?;
    let plan = CondensePlan {
        session_id: turn.session_id.clone(),
        destination: SummaryDestination::SpliceAfter(parent.clone()),
        scenario: session.scenario.clone(),
        request: summary_request(&branch, span.clone(), names.as_ref()),
        condensed: span.len(),
    };
    let prompt = asked.prompt(ctx, db, turn).map_err(CondenseError::Read)?;
    Ok(Some((prompt, plan)))
}

fn summary_request(
    branch: &[&Message],
    span: Range<usize>,
    names: Option<&RoleNames>,
) -> Vec<Message> {
    branch[span.start.saturating_sub(1)..span.end]
        .iter()
        .map(|&message| {
            // A file snapshot keeps its file's text as stored, which its summary is keyed by.
            let content = match names {
                Some(names) if !is_file_snapshot(message) => names.fill(&message.content),
                _ => message.content.clone(),
            };
            Message {
                content,
                ..message.clone()
            }
        })
        .collect()
}

fn after_last_summary(branch: &[&Message]) -> usize {
    branch
        .iter()
        .rposition(|message| message.role == Role::Summary)
        .map_or(0, |summary| summary + 1)
}

/// The part of `branch` a Summary would stand in for: from just after its last Summary up to the
/// first message of its last `keep_last` units (at least one), empty when nothing is older. A user
/// message at the end, which no reply answers yet, is kept besides those units, so the range is the
/// same whether the branch is read before or after that message is stored.
fn condensed_span(branch: &[&Message], keep_last: usize) -> Range<usize> {
    let start = after_last_summary(branch);
    let unanswered = branch
        .last()
        .is_some_and(|message| message.role == Role::User);
    let mut kept_from = branch.len();
    for _ in 0..keep_last.max(1) + usize::from(unanswered) {
        if kept_from <= start {
            break;
        }
        kept_from -= 1;
        if branch[kept_from].role == Role::User {
            while kept_from > start && is_file_snapshot(branch[kept_from - 1]) {
                kept_from -= 1;
            }
        }
    }
    start..kept_from
}

/// Whether `message` is a file snapshot, as the core recogniser accepts one.
pub(crate) fn is_file_snapshot(message: &Message) -> bool {
    message.role == Role::System && is_snapshot(&message.content)
}

impl CondensePlan {
    /// Asks for the Summary and stores it above the oldest kept message for a new Summary
    /// or replaces the existing node's text for a regeneration.
    /// The request goes to `[summarization] api_url`, or the main URL when it
    /// is unset, with the main authentication and `[summarization] prompt`. The previous Summary
    /// is sent as "Previous summary", and each file snapshot as its file summary, made first
    /// where it is missing (see [`FileSummarizer::ensure_ready`]), or as a note that its summary
    /// is unavailable when that failed. Messages are left out oldest first until the request
    /// fits the context.
    ///
    /// Returns [`Condensed::Cancelled`] when `stop` cancels the Summary before it arrives, and
    /// then nothing is stored. Whenever it does not store the Summary, the file summaries it
    /// started and left `pending` are deleted, not failed, so they are made again next time. Errors
    /// with [`CondenseError::Request`] when the request fails, [`CondenseError::EmptySummary`]
    /// when it returns only whitespace, [`CondenseError::BranchChanged`] when the node being
    /// spliced after or updated changed, [`CondenseError::FileSummaries`] when file summaries
    /// cannot be read or stored, [`CondenseError::Read`] or [`CondenseError::Storage`] when the
    /// session cannot be read or written, and [`CondenseError::Interrupted`] when opening the
    /// database or the write, which run on a blocking thread, does not finish.
    pub async fn run(
        self,
        ctx: &ChatContext,
        stop: &StopHandle,
    ) -> Result<Condensed, CondenseError> {
        let files = files_to_summarize_from_messages(&self.request);
        if files.is_empty() {
            return self.summarize_and_store(ctx, stop, None).await;
        }
        let open_ctx = ctx.clone();
        let mut file_summarizer =
            tokio::task::spawn_blocking(move || FileSummarizer::open(&open_ctx))
                .await
                .map_err(CondenseError::Interrupted)?
                .map_err(CondenseError::FileSummaries)?;
        let outcome = self
            .summarize_and_store(ctx, stop, Some((&mut file_summarizer, files)))
            .await;
        if matches!(outcome, Ok(Condensed::Stored { .. })) {
            return outcome;
        }
        if let Err(discard) = file_summarizer.discard_started().await {
            match outcome {
                Ok(_) => return Err(CondenseError::FileSummaries(discard)),
                // The condensing's own error is what the caller is told; the rows left pending
                // become abandoned after the per-file limit and are summarized again then.
                Err(_) => tracing::error!(error = %error_chain(&discard), "condensing.discard"),
            }
        }
        outcome
    }

    /// [`Self::run`] with the file summarizer open on the request's `files`, when it has any,
    /// without deleting the file summaries it started when it does not store the Summary.
    async fn summarize_and_store(
        self,
        ctx: &ChatContext,
        stop: &StopHandle,
        files: Option<(&mut FileSummarizer, Vec<FileToSummarize>)>,
    ) -> Result<Condensed, CondenseError> {
        let client = ctx.summarization_client();
        let url = client.shown_completions_url();
        let summarizer = Summarizer::new(client, ctx.summarization.prompt.clone());
        let request: Vec<&Message> = self.request.iter().collect();
        let budget = ctx
            .context_limit
            .saturating_sub(MAX_CONVERSATION_SUMMARY_TOKENS + SAFETY_PAD);
        let summarized = tokio::select! {
            biased;
            () = stop.summary_cancelled() => None,
            summarized = async {
                let file_summaries = match files {
                    Some((file_summarizer, files)) => {
                        file_summarizer.ensure_ready(&self.session_id, &files).await?
                    }
                    None => HashMap::new(),
                };
                Ok::<_, FileSummaryError>(
                    summarizer
                        .summarize(
                            self.scenario.as_deref(),
                            &request,
                            budget,
                            &ctx.token_counter,
                            &file_summaries,
                        )
                        .await,
                )
            } => Some(summarized),
        };
        let Some(summarized) = summarized else {
            return Ok(Condensed::Cancelled);
        };
        let text = summarized
            .map_err(CondenseError::FileSummaries)?
            .map_err(|source| CondenseError::Request {
                url: url.clone(),
                source,
            })?;
        let text = text.trim();
        if text.is_empty() {
            return Err(CondenseError::EmptySummary { url });
        }
        let summary = Message::new(Role::Summary, text.to_owned());
        let condensed = self.condensed;
        let store_ctx = ctx.clone();
        let summary = tokio::task::spawn_blocking(move || self.store(&store_ctx, &summary))
            .await
            .map_err(CondenseError::Interrupted)??;
        tracing::info!(summary, condensed, "condensing.stored");
        Ok(Condensed::Stored { summary, condensed })
    }

    fn store(self, ctx: &ChatContext, summary: &Message) -> Result<NodeId, CondenseError> {
        let (mut db, session) = open_session(ctx, &self.session_id).map_err(CondenseError::Read)?;
        let original = match &self.destination {
            SummaryDestination::SpliceAfter(node) | SummaryDestination::Replace(node) => node,
        };
        let current = session
            .tree
            .node(original.id)
            .filter(|node| node.parent == original.parent && node.message == original.message);
        let Some(current) = current else {
            return Err(CondenseError::BranchChanged {
                session_id: self.session_id,
                node_id: original.id,
            });
        };
        match self.destination {
            SummaryDestination::SpliceAfter(_) => db
                .splice_message(&self.session_id, current.id, summary)
                .map_err(CondenseError::Storage),
            SummaryDestination::Replace(_) => {
                store_summary_text(&mut db, &self.session_id, current, &summary.content)?;
                Ok(current.id)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use adamantine_core::files::{build_snapshot_body, content_hash_hex};

    use adamantine_storage::db::{SessionChanges, Under};

    use super::*;
    use crate::chat::SessionLane;
    use crate::chat::tests::{
        ANSWER, Store, all_events, api_url, context, next_event, request_received, say, sse_body,
        stalled_stream, start, store, stored, turn,
    };
    use crate::chat::turn::{TurnEnd, TurnEvent, run_turn};

    /// Condenses the branch the next reply of `store`'s session is written after, if that is due.
    async fn condense_if_due(
        store: &Store,
        ctx: &ChatContext,
        stop: &StopHandle,
    ) -> Result<Condensed, CondenseError> {
        let (ctx, session_id) = (ctx.clone(), store.session_id.clone());
        let (events, _) = mpsc::channel(1);
        condense(move || Ok(ctx), session_id, Wanted::IfDue, stop, &events).await
    }

    /// A message long enough that a handful of them cross the trigger of [`condensing_context`].
    fn long(role: Role, word: &str) -> Message {
        Message::new(role, format!("{word} ").repeat(60))
    }

    /// Stores `messages` as one branch, oldest first, and returns their ids.
    fn store_branch(store: &mut Store, messages: Vec<Message>) -> Vec<NodeId> {
        let (reader, session_id) = (&mut store.reader, &store.session_id);
        let stored = messages.iter().map(|message| {
            reader
                .append_message(
                    session_id,
                    Under::Head,
                    &[],
                    message,
                    &SessionChanges::default(),
                )
                .expect("the message is stored")
        });
        stored.collect()
    }

    async fn summarizing_server(summary: &str) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "choices": [{ "text": summary }] })),
            )
            .mount(&server)
            .await;
        server
    }

    /// The prompts the server was asked to complete.
    async fn prompts(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .expect("requests are recorded")
            .iter()
            .map(|request| {
                let body: Value = request.body_json().expect("the request is JSON");
                body["prompt"].as_str().expect("a prompt").to_owned()
            })
            .collect()
    }

    /// A context whose prompt of six [`long`] messages is over its trigger, keeping two units.
    fn condensing_context(store: &Store, server: &MockServer) -> ChatContext {
        let mut ctx = context(store, &api_url(server));
        ctx.context_limit = 2048;
        ctx.summarization.trigger_percent = 10;
        ctx.summarization.keep_last = 2;
        ctx
    }

    #[tokio::test]
    async fn crossing_the_trigger_splices_a_summary_above_the_kept_units_for_every_branch_below() {
        let mut store = store();
        let ids = store_branch(
            &mut store,
            vec![
                long(Role::User, "apple"),
                long(Role::Assistant, "banana"),
                long(Role::User, "cherry"),
                long(Role::Assistant, "date"),
                long(Role::User, "elder"),
                long(Role::Assistant, "fig"),
            ],
        );
        let grape = Message::new(Role::User, "grape".to_owned());
        let under = Under::Message(Some(ids[3]));
        let other_branch = store
            .reader
            .append_message(
                &store.session_id,
                under,
                &[],
                &grape,
                &SessionChanges::default(),
            )
            .expect("second branch is stored");
        store
            .reader
            .select_branch(&store.session_id, &[(ids[3], ids[4])], ids[5])
            .expect("the first branch is shown");
        let server = summarizing_server(" They traded fruit. ").await;
        let ctx = condensing_context(&store, &server);

        let condensed = condense_if_due(&store, &ctx, &StopHandle::default())
            .await
            .expect("condensing succeeds");

        let session = stored(&store);
        let Condensed::Stored { summary, condensed } = condensed else {
            panic!("a summary is stored, got {condensed:?}");
        };
        assert_eq!(condensed, 4);
        let node = session.tree.node(summary).expect("the summary is stored");
        assert_eq!(node.message.role, Role::Summary);
        assert_eq!(node.message.content, "They traded fruit.");
        assert_eq!(node.parent, Some(ids[3]));
        assert_eq!(node.children, [ids[4], other_branch]);
        assert_eq!(session.tree.head(), Some(ids[5]));
        assert_eq!(
            session.tree.current_branch_ids(),
            [ids[0], ids[1], ids[2], ids[3], summary, ids[4], ids[5]]
        );
        let prompts = prompts(&server).await;
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("User: apple") && prompts[0].contains("Assistant: date"));
        assert!(!prompts[0].contains("elder") && !prompts[0].contains("grape"));
    }

    async fn condensed(store: &Store, ctx: &ChatContext) -> Condensed {
        condense_if_due(store, ctx, &StopHandle::default())
            .await
            .expect("condensing succeeds")
    }

    fn six_turns() -> Vec<Message> {
        ["apple", "banana", "cherry", "date", "elder", "fig"]
            .iter()
            .enumerate()
            .map(|(index, word)| {
                let role = if index % 2 == 0 {
                    Role::User
                } else {
                    Role::Assistant
                };
                long(role, word)
            })
            .collect()
    }

    #[tokio::test]
    async fn a_user_message_and_the_file_snapshots_above_it_are_kept_or_condensed_together() {
        let mut store = store();
        let ids = store_branch(
            &mut store,
            vec![
                Message::new(
                    Role::System,
                    build_snapshot_body("old.txt", "OLD FILE TEXT"),
                ),
                long(Role::User, "apple"),
                long(Role::Assistant, "banana"),
                Message::new(Role::System, build_snapshot_body("a.txt", "first file")),
                Message::new(Role::System, build_snapshot_body("b.txt", "second file")),
                long(Role::User, "cherry"),
                long(Role::Assistant, "date"),
            ],
        );
        let server = summarizing_server("Files were shared.").await;
        let ctx = condensing_context(&store, &server);

        let Condensed::Stored { summary, condensed } = condensed(&store, &ctx).await else {
            panic!("a summary is stored");
        };

        assert_eq!(condensed, 3);
        let session = stored(&store);
        let node = session.tree.node(summary).expect("the summary is stored");
        assert_eq!(node.parent, Some(ids[2]));
        assert_eq!(node.children, [ids[3]]);
        let prompts = prompts(&server).await;
        assert_eq!(
            prompts.len(),
            2,
            "one file summary, then the summary: {prompts:?}"
        );
        assert!(prompts[0].starts_with("--- FILE ---\nOLD FILE TEXT\n"));
        let prompt = &prompts[1];
        assert!(prompt.contains(
            "The user attached a file \"old.txt\". Summary of its contents:\nFiles were shared."
        ));
        assert!(!prompt.contains("OLD FILE TEXT"));
        assert!(!prompt.contains("first file") && !prompt.contains("cherry"));
    }

    #[tokio::test]
    async fn a_second_condensing_builds_on_the_previous_summary() {
        let mut store = store();
        let mut messages = vec![
            long(Role::User, "ancient"),
            Message::new(Role::Summary, "They met at the market.".to_owned()),
        ];
        messages.extend(six_turns());
        let ids = store_branch(&mut store, messages);
        let server = summarizing_server("They met, then traded fruit.").await;
        let ctx = condensing_context(&store, &server);

        let Condensed::Stored { summary, condensed } = condensed(&store, &ctx).await else {
            panic!("a summary is stored");
        };

        assert_eq!(condensed, 4);
        let session = stored(&store);
        assert_eq!(
            session.tree.node(summary).expect("stored").parent,
            Some(ids[5])
        );
        let prompt = &prompts(&server).await[0];
        assert!(prompt.contains("Previous summary: They met at the market.\nUser: apple"));
        assert!(!prompt.contains("ancient") && !prompt.contains("elder"));
    }

    #[tokio::test]
    async fn nothing_is_condensed_within_the_trigger_or_with_condensing_off() {
        let mut store = store();
        store_branch(&mut store, six_turns());
        let server = summarizing_server("unused").await;
        let mut within = condensing_context(&store, &server);
        within.summarization.trigger_percent = 100;
        let mut off = condensing_context(&store, &server);
        off.summarization.enabled = false;

        assert_eq!(condensed(&store, &within).await, Condensed::NotNeeded);
        assert_eq!(condensed(&store, &off).await, Condensed::NotNeeded);

        assert_eq!(stored(&store).tree.node_count(), 6);
        assert!(prompts(&server).await.is_empty());
    }

    #[tokio::test]
    async fn a_message_posted_before_the_branch_is_read_leaves_what_is_condensed_the_same() {
        let mut store = store();
        store_branch(&mut store, six_turns());
        let server = summarizing_server("unused").await;
        let ctx = condensing_context(&store, &server);
        let mut condensed = Vec::new();

        for _ in 0..2 {
            let plan = plan(&ctx, &turn(&store.session_id, ANSWER)).await;
            condensed.push(plan.expect("planned").expect("due").condensed);
            store_branch(
                &mut store,
                vec![
                    Message::new(Role::System, build_snapshot_body("a.txt", "a file")),
                    Message::new(Role::User, "Another".to_owned()),
                ],
            );
        }

        assert_eq!(condensed, [4, 4]);
    }

    /// The tokens of the prompt that [`plan`] counts for `ask`.
    fn counted(ctx: &ChatContext, store: &Store, ask: Ask) -> usize {
        let (db, session) = open_session(ctx, &store.session_id).expect("the session is read");
        let (prompt, _) = read_branch(ctx, &db, session, &turn(&store.session_id, ask))
            .expect("the branch is read")
            .expect("part of the branch can be condensed");
        ctx.token_counter.heuristic_count(&prompt.render(0).text, 1)
    }

    #[tokio::test]
    async fn the_message_about_to_be_sent_counts_toward_the_trigger_and_is_not_condensed() {
        let mut store = store();
        store_branch(&mut store, six_turns());
        let server = summarizing_server("unused").await;
        let mut ctx = condensing_context(&store, &server);
        ctx.context_limit = counted(&ctx, &store, ANSWER) * 10;
        let planned = async |ask| {
            let planned = plan(&ctx, &turn(&store.session_id, ask)).await;
            planned
                .expect("the branch is planned")
                .map(|plan| plan.condensed)
        };

        assert_eq!(planned(ANSWER).await, None);
        assert_eq!(planned(say(&"grape ".repeat(200))).await, Some(4));
    }

    #[tokio::test]
    async fn an_edit_that_changes_the_files_plans_above_the_first_snapshot_with_its_fresh_ones_sent()
     {
        let mut store = store();
        let mut branch = six_turns();
        branch.insert(
            4,
            Message::new(Role::System, build_snapshot_body("notes.md", "NOTES")),
        );
        let ids = store_branch(&mut store, branch);
        let server = summarizing_server("unused").await;
        let mut ctx = condensing_context(&store, &server);
        let edit = |attachments| Ask::Edit {
            node_id: ids[5],
            text: "elder, briefly".to_owned(),
            attachments,
        };
        // Over the trigger only with the fresh file snapshot in the prompt.
        ctx.context_limit = (counted(&ctx, &store, edit(Vec::new())) + 50) * 10;
        let fresh = crate::attachments::stored_attachment(
            "other.md".to_owned(),
            "grape ".repeat(200),
            Some(200),
            usize::MAX,
            &ctx.token_counter,
        )
        .await
        .expect("the attachment is made");
        let planned = async |attachments| {
            plan(&ctx, &turn(&store.session_id, edit(attachments)))
                .await
                .expect("the edit is planned")
        };

        let without_files = planned(Vec::new()).await;
        let with_a_new_file = planned(vec![fresh]).await;

        assert!(without_files.is_none(), "{without_files:?}");
        let plan = with_a_new_file.expect("the fresh file snapshot crosses the trigger");
        assert_eq!(
            plan.condensed, 2,
            "the four messages above the snapshot keep two"
        );
        let SummaryDestination::SpliceAfter(parent) = plan.destination else {
            panic!("a summary is spliced in, got {:?}", plan.destination);
        };
        assert_eq!(parent.id, ids[1]);
    }

    /// A turn that says "And then?" in a chat over its trigger. The Summary it asks for never
    /// arrives, and its reply stalls after its first word.
    struct Running {
        store: Store,
        stop: StopHandle,
        events: tokio::sync::mpsc::Receiver<TurnEvent>,
        _silent: tokio::net::TcpListener,
    }

    impl Running {
        async fn start(lane: &SessionLane) -> Self {
            let mut store = store();
            store_branch(&mut store, six_turns());
            let silent = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("port is bound");
            let address = silent.local_addr().expect("local address");
            let (replying, _) = stalled_stream(&["Half"]).await;
            let mut ctx = context(&store, &replying);
            ctx.context_limit = 2048;
            ctx.summarization.trigger_percent = 10;
            ctx.summarization.keep_last = 2;
            ctx.summarization.api_url = Some(format!("http://{address}/v1"));
            let stop = StopHandle::default();
            let asked = turn(&store.session_id, say("And then?"));
            let (work, events) = run_turn(ctx, asked, lane.clone(), stop.clone());
            tokio::spawn(work);
            let running = Self {
                store,
                stop,
                events,
                _silent: silent,
            };
            while running.stored().len() < 7 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            running
        }

        fn stored(&self) -> Vec<String> {
            let session = stored(&self.store);
            let nodes = session.tree.nodes().iter();
            nodes.map(|node| node.message.content.clone()).collect()
        }

        async fn next(&mut self) -> TurnEvent {
            next_event(&mut self.events).await.expect("the turn runs")
        }

        /// Stops the reply once its first word has arrived, and checks that both are stored.
        async fn stop_the_reply(mut self) {
            let word = self.next().await;
            assert!(
                matches!(&word, TurnEvent::Token(text) if text == "Half"),
                "{word:?}"
            );
            self.stop.stop();
            let end = self.next().await;
            assert!(
                matches!(end, TurnEvent::Ended(TurnEnd::Stopped { node_id: Some(7) })),
                "{end:?}"
            );
            assert_eq!(self.stored()[6..], ["And then?", "Half"]);
        }

        /// Checks that the turn ends at once with only its message stored.
        async fn assert_ends_unanswered(mut self) {
            let end = self.next().await;
            assert!(
                matches!(end, TurnEvent::Ended(TurnEnd::Stopped { node_id: None })),
                "{end:?}"
            );
            assert_eq!(self.stored()[6..], ["And then?"]);
        }
    }

    #[tokio::test]
    async fn a_turn_whose_summary_is_cancelled_replies_without_one_and_a_stop_then_ends_the_reply()
    {
        let lane = SessionLane::default();
        let held = lane.lock().await;
        let waiting = Running::start(&lane).await;
        let mut condensing = Running::start(&SessionLane::default()).await;
        assert!(matches!(condensing.next().await, TurnEvent::Condensing));

        waiting.stop.cancel_summary();
        condensing.stop.cancel_summary();
        drop(held);

        waiting.stop_the_reply().await;
        let condensed = condensing.next().await;
        assert!(
            matches!(condensed, TurnEvent::Condensed(Ok(Condensed::Cancelled))),
            "{condensed:?}"
        );
        condensing.stop_the_reply().await;
    }

    #[tokio::test]
    async fn a_stopped_turn_waits_for_neither_the_lane_nor_its_summary_nor_goes_on_to_reply() {
        let lane = SessionLane::default();
        let held = lane.lock().await;
        let waiting = Running::start(&lane).await;
        let mut condensing = Running::start(&SessionLane::default()).await;
        assert!(matches!(condensing.next().await, TurnEvent::Condensing));

        waiting.stop.stop();
        condensing.stop.stop();

        waiting.assert_ends_unanswered().await;
        let condensed = condensing.next().await;
        assert!(
            matches!(condensed, TurnEvent::Condensed(Ok(Condensed::Cancelled))),
            "{condensed:?}"
        );
        condensing.assert_ends_unanswered().await;
        drop(held);
    }

    #[tokio::test]
    async fn a_stop_between_the_stages_ends_the_turn() {
        let lane = SessionLane::default();
        let held = lane.lock().await;
        let running = Running::start(&lane).await;

        // Nothing runs between the two, so the turn finds the lane free and the stop asked for.
        drop(held);
        running.stop.stop();

        running.assert_ends_unanswered().await;
    }

    #[tokio::test]
    async fn stopping_before_the_summary_arrives_stores_nothing() {
        let mut store = store();
        store_branch(&mut store, six_turns());
        let server = summarizing_server("They traded fruit.").await;
        let ctx = condensing_context(&store, &server);
        let stop = StopHandle::default();
        stop.stop();

        let outcome = condense_if_due(&store, &ctx, &stop).await;

        assert_eq!(
            outcome.expect("cancelling is no error"),
            Condensed::Cancelled
        );
        assert_eq!(stored(&store).tree.node_count(), 6);
    }

    #[tokio::test]
    async fn a_failed_or_empty_summary_is_an_error_and_stores_nothing() {
        let mut store = store();
        store_branch(&mut store, six_turns());
        let failing = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("model crashed"))
            .mount(&failing)
            .await;
        let empty = summarizing_server(" \n ").await;

        let failed = condense_if_due(
            &store,
            &condensing_context(&store, &failing),
            &StopHandle::default(),
        )
        .await;
        let blank = condense_if_due(
            &store,
            &condensing_context(&store, &empty),
            &StopHandle::default(),
        )
        .await;

        assert!(
            matches!(failed, Err(CondenseError::Request { .. })),
            "{failed:?}"
        );
        assert!(
            matches!(blank, Err(CondenseError::EmptySummary { .. })),
            "{blank:?}"
        );
        assert_eq!(stored(&store).tree.node_count(), 6);
    }

    #[tokio::test]
    async fn a_condensing_that_fails_deletes_the_file_summaries_it_left_pending() {
        let mut store = store();
        let mut messages = vec![Message::new(
            Role::System,
            build_snapshot_body("old.txt", "OLD FILE TEXT"),
        )];
        messages.extend(six_turns());
        store_branch(&mut store, messages);
        let server = summarizing_server("Files were shared.").await;
        let ctx = condensing_context(&store, &server);
        store
            .reader
            .execute_batch(
                "CREATE TRIGGER no_settling BEFORE UPDATE ON file_summaries \
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;",
            )
            .expect("the trigger is stored");

        let failed = condense_if_due(&store, &ctx, &StopHandle::default()).await;

        assert!(
            matches!(failed, Err(CondenseError::FileSummaries(_))),
            "{failed:?}"
        );
        let hash = content_hash_hex(b"OLD FILE TEXT");
        let left = store
            .reader
            .file_summary(&store.session_id, &hash)
            .expect("the row is read");
        assert!(
            left.is_none(),
            "the summary it started is retried next time, not left pending: {:?}",
            left.map(|row| row.status)
        );
    }

    /// A context for the edits and plans that ask no server anything.
    fn offline_context(store: &Store) -> ChatContext {
        context(store, "http://127.0.0.1:9/v1")
    }

    #[test]
    fn an_edit_of_a_summary_is_refused_when_blank_not_a_summary_or_changed_meanwhile() {
        let mut store = store();
        let ids = store_branch(
            &mut store,
            vec![
                long(Role::User, "apple"),
                Message::new(Role::Summary, "They met.".to_owned()),
            ],
        );
        let mut edit = |node_id, original: &str, text: &str| {
            edit_summary(
                &mut store.reader,
                &store.session_id,
                node_id,
                original,
                text,
            )
        };

        let blank = edit(ids[1], "They met.", " \n ");
        let not_summary = edit(ids[0], &"apple ".repeat(60), "They met.");
        let changed = edit(ids[1], "They parted.", "They met twice.");

        assert!(matches!(blank, Err(CondenseError::BlankEdit)), "{blank:?}");
        assert!(
            matches!(not_summary, Err(CondenseError::NotSummary { node_id, .. }) if node_id == ids[0]),
            "{not_summary:?}"
        );
        assert!(
            matches!(changed, Err(CondenseError::BranchChanged { node_id, .. }) if node_id == ids[1]),
            "{changed:?}"
        );
        let session = stored(&store);
        assert_eq!(
            session
                .tree
                .node(ids[1])
                .map(|node| node.message.content.as_str()),
            Some("They met.")
        );
    }

    #[tokio::test]
    async fn regenerating_is_refused_for_a_message_not_a_summary_or_a_summary_with_nothing_above() {
        let mut store = store();
        let ids = store_branch(
            &mut store,
            vec![
                Message::new(Role::Summary, "Nothing came before.".to_owned()),
                long(Role::User, "apple"),
            ],
        );
        let ctx = offline_context(&store);

        let not_summary = plan_regeneration(&ctx, &store.session_id, ids[1]).await;
        let no_range = plan_regeneration(&ctx, &store.session_id, ids[0]).await;

        assert!(
            matches!(not_summary, Err(CondenseError::NotSummary { node_id, .. }) if node_id == ids[1]),
            "{not_summary:?}"
        );
        assert!(
            matches!(no_range, Err(CondenseError::NoSummaryRange { node_id, .. }) if node_id == ids[0]),
            "{no_range:?}"
        );
    }

    #[tokio::test]
    async fn the_summary_is_asked_of_the_summarization_url_when_one_is_set() {
        let mut store = store();
        store_branch(&mut store, six_turns());
        let main = MockServer::start().await;
        let summarizing = summarizing_server("They traded fruit.").await;
        let mut ctx = condensing_context(&store, &main);
        ctx.summarization.api_url = Some(api_url(&summarizing));

        assert!(matches!(
            condensed(&store, &ctx).await,
            Condensed::Stored { .. }
        ));
        assert!(prompts(&main).await.is_empty());
        assert_eq!(prompts(&summarizing).await.len(), 1);
    }

    #[tokio::test]
    async fn a_failed_summary_request_names_its_url_without_the_login() {
        let mut store = store();
        store_branch(&mut store, six_turns());
        let main = MockServer::start().await;
        let silent = summarizing_server(" ").await;
        let with_login = api_url(&silent).replace("http://", "http://ann:hunter2@");
        for url in [
            "http://ann:hunter2@127.0.0.1:1/v1",
            "ann:hunter2@127.0.0.1:1/v1",
            &with_login,
        ] {
            let mut ctx = condensing_context(&store, &main);
            ctx.summarization.api_url = Some(url.to_owned());

            let error = condense_if_due(&store, &ctx, &StopHandle::default())
                .await
                .expect_err("no summary is made");

            let shown = format!("{} {error:?}", error_chain(&error));
            assert!(shown.contains("the summary request to "), "{shown}");
            assert!(!shown.contains("hunter2"), "{shown}");
        }
    }

    #[tokio::test]
    async fn a_request_that_replaces_a_message_condenses_the_branch_above_it() {
        let mut store = store();
        let ids = store_branch(&mut store, six_turns());
        let server = summarizing_server("They traded fruit.").await;
        let ctx = condensing_context(&store, &server);

        let retry = turn(&store.session_id, Ask::RetryReply(ids[5]));
        let plan = plan(&ctx, &retry).await.expect("the branch is planned");
        let outcome = plan
            .expect("condensing is due")
            .run(&ctx, &StopHandle::default())
            .await;

        let Condensed::Stored { summary, condensed } = outcome.expect("condensing succeeds") else {
            panic!("a summary is stored");
        };
        assert_eq!(
            condensed, 2,
            "the message the reply answers is kept besides two units"
        );
        let session = stored(&store);
        let node = session.tree.node(summary).expect("the summary is stored");
        assert_eq!(node.parent, Some(ids[1]));
        assert_eq!(node.children, [ids[2]]);
        assert_eq!(session.tree.head(), Some(ids[5]));
        let prompt = &prompts(&server).await[0];
        assert!(prompt.contains("User: apple") && prompt.contains("Assistant: banana"));
        assert!(!prompt.contains("cherry") && !prompt.contains("fig"));
    }

    #[tokio::test]
    async fn a_reply_that_streamed_while_condensing_stored_its_summary_is_stored_below_it() {
        let mut store = store();
        store_branch(&mut store, six_turns());
        let chat_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(sse_body(&["The end."]))
                    .set_delay(std::time::Duration::from_millis(500)),
            )
            .mount(&chat_server)
            .await;
        let summarizing = summarizing_server("They traded fruit.").await;
        let mut ctx = condensing_context(&store, &chat_server);
        ctx.summarization.api_url = Some(api_url(&summarizing));
        let mut replying = ctx.clone();
        replying.summarization.enabled = false;
        let mut running = start(
            &replying,
            &store.session_id,
            say("And then?"),
            StopHandle::default(),
        );
        request_received(&chat_server).await;

        let condensed = condensed(&store, &ctx).await;
        let events = all_events(&mut running).await;

        let Condensed::Stored { summary, .. } = condensed else {
            panic!("a summary is stored, got {condensed:?}");
        };
        let [
            ..,
            TurnEvent::ReplyStored { node_id: reply },
            TurnEvent::Ended(_),
        ] = events.as_slice()
        else {
            panic!("the reply is stored, got {events:?}");
        };
        let reply = *reply;
        let session = stored(&store);
        let mut ancestors = Vec::new();
        let mut current = Some(reply);
        while let Some(id) = current {
            assert!(
                !ancestors.contains(&id),
                "the tree has a cycle: {ancestors:?}"
            );
            ancestors.push(id);
            current = session
                .tree
                .node(id)
                .expect("every ancestor is stored")
                .parent;
        }
        let summary_node = session.tree.node(summary).expect("the summary is kept");
        assert_eq!(summary_node.message.content, "They traded fruit.");
        assert!(ancestors.contains(&summary), "{ancestors:?}");
        let reply_node = session.tree.node(reply).expect("the reply is stored");
        assert_eq!(reply_node.message.content, "The end.");
        assert_eq!(
            session
                .tree
                .node(reply_node.parent.expect("a parent"))
                .map(|node| node.message.content.as_str()),
            Some("And then?")
        );
    }
}
