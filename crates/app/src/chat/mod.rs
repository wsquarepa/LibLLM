//! Asking the model for replies: what a turn reads ([`ChatContext`]), the prompt it sends
//! ([`NextPrompt`]), and how a reply is split as it arrives and stored once it ends.
//!
//! [`turn`] runs the turns of the desktop app and of `admc`; [`one_shot`] makes one of what `admc`
//! is asked on its command line.

pub mod failure;
mod group_turn;
pub mod one_shot;
pub mod turn;

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use adamantine_config::ConfigError;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::CharacterId;
use adamantine_core::config::{Config, FilesConfig, GroupChatConfig, SummarizationConfig};
use adamantine_core::context::ContextManager;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::group_chat::{
    ActionValueChange, ActionValueSnapshot, ActionValueSnapshotError,
};
use adamantine_core::persona::PersonaId;
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::sampling::SamplingOverrides;
use adamantine_core::segmented_text::SegmentedText;
use adamantine_core::session::{Message, NodeId, Role, Session};
use adamantine_core::system_block::SystemBlockInputs;
use adamantine_core::system_prompt::built_in_for;
use adamantine_core::text::error_chain;
use adamantine_core::thought::{
    measured_thought_seconds, normalize_assistant_content, split_first_think_block,
};
use adamantine_protocol::ApiError;
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::{HeuristicTokenizer, TokenCounter, TokenizerBackend};
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, SessionChanges, Under};
use thiserror::Error;
use tokio::sync::{mpsc, watch};

use crate::attachments::Attachment;
use crate::characters::DeletedCast;
use crate::chat::failure::{FrontEnd, ReplyFailure};
use crate::chat::group_turn::{GroupTurnSettings, group_reply, load_group_turn};
use crate::chat::turn::{Turn, TurnEnd, TurnEvent};
use crate::file_summarizer::SummariesInFlight;
use crate::presets::PresetLibrary;
use crate::prompt::{TurnPresets, TurnPrompt, global_worldbook_ids, session_card};
use crate::regex_rules;
use crate::sessions::likely_next_speaker;

/// A server context size below this is taken for a misreport and ignored, as 3.x did.
const MIN_SERVER_CONTEXT_SIZE: usize = 1024;

/// Where a generation reads the time at which each fragment of a reply arrives, which is what
/// the model's thinking is measured by.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// The clock of the running process.
pub fn system_clock() -> Clock {
    Arc::new(Instant::now)
}

/// Held by work that may have a connection to the database open. Nothing is ever sent on it: the
/// receiving end hears that every clone is dropped, and with them every connection closed.
pub type ConnectionGuard = mpsc::Sender<Infallible>;

/// Everything a generation needs that outlives one message: where the data is and how to talk to
/// the model. Cloning is cheap enough to do per message.
#[derive(Clone)]
pub struct ChatContext {
    pub database_path: PathBuf,
    /// The key of an encrypted data directory. The generation opens its own connection, so the
    /// caller's database handle stays usable while a reply streams.
    pub database_key: Option<DerivedKey>,
    pub client: ApiClient,
    pub instruct_preset: InstructPreset,
    pub reasoning_preset: Option<ReasoningPreset>,
    /// The active Context preset, whose story string renders the system block.
    pub context_preset: ContextPreset,
    pub sampling_overrides: SamplingOverrides,
    /// The config's `worldbooks` entries, naming the global World books, which apply to every
    /// session ahead of a session's own. They are UUIDs once the config rewrite after the World
    /// book migration has succeeded; until then a 3.x name can only be resolved against the
    /// stored books, so they are resolved when the turn's prompt is loaded.
    pub worldbooks: Vec<String>,
    /// The regex rules stored in the database, in order, read for each turn. Those of
    /// the scope "sent to the model" rewrite the text sent.
    pub regex: Vec<RegexRule>,
    /// The config's `[files]` settings, which decide whether `@` tokens that name a message's
    /// own attachments are sent as `[basename]`.
    pub files: FilesConfig,
    /// The most tokens a prompt may take. The oldest messages are left out until it fits.
    pub context_limit: usize,
    pub token_counter: TokenCounter,
    pub clock: Clock,
    /// The config's `[summarization]` section, which says when and how the branch is condensed.
    pub summarization: SummarizationConfig,
    /// The config's `[group_chat]` section: the speaker nudge and the turn chain's cap.
    pub group_chat: GroupChatConfig,
    /// The file summaries being made in this database.
    pub file_summaries: SummariesInFlight,
    /// Kept by every blocking step that opens the database for this context, since one goes on
    /// after the work that asked for it was stopped. `None` when nobody waits for the connections.
    pub connection_guard: Option<ConnectionGuard>,
}

impl ChatContext {
    /// The client summary requests go to: the main one, at [`ChatContext::summary_url`] when
    /// that is set.
    pub(crate) fn summarization_client(&self) -> ApiClient {
        match self.summary_url() {
            Some(url) => self.client.at_base_url(url),
            None => self.client.clone(),
        }
    }

    /// The failure of a summary request of `client`, [`ChatContext::summarization_client`], that
    /// ended in `error`.
    pub(crate) fn summary_request_failure(
        &self,
        client: &ApiClient,
        error: &ApiError,
    ) -> ReplyFailure {
        match self.summary_url() {
            Some(_) => ReplyFailure::of_summary_url(client, error),
            None => ReplyFailure::new(client, error),
        }
    }

    /// `[summarization] api_url`, when it names an address.
    pub(crate) fn summary_url(&self) -> Option<&str> {
        self.summarization
            .api_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
    }
}

/// What the startup probes have learned about the server so far.
#[derive(Clone, Default)]
pub struct ServerReports {
    /// The counter the tokenizer probe chose. Until it has answered, prompts are measured with
    /// the character-based estimate.
    pub token_counter: Option<TokenCounter>,
    /// The context the server reported. The prompt is held to the smaller of it and the config's
    /// `summarization.context_size`, and a report under 1024 tokens is ignored.
    pub context_size: Option<usize>,
}

/// Everything a [`ChatContext`] is built from but `config.toml` and the stored regex rules, which
/// are read again for each turn, so a change to the presets the config chooses, its World books,
/// its context size or the rules applies from the next turn.
#[derive(Clone)]
pub struct ChatConnection {
    /// The `config.toml` to read. It is resolved by the caller, because a test process pins
    /// the data directory per thread and the read runs on another.
    pub config_path: PathBuf,
    pub presets: Arc<PresetLibrary>,
    pub client: ApiClient,
    pub sampling_overrides: SamplingOverrides,
    pub database_path: PathBuf,
    pub database_key: Option<DerivedKey>,
    pub server: ServerReports,
    pub clock: Clock,
    /// The file summaries being made in the database, by whoever uses this connection.
    pub file_summaries: SummariesInFlight,
}

impl ChatConnection {
    /// Reads `config.toml` and the stored regex rules and builds the context of a turn from them.
    /// This blocks on the file and the database, so call it off the UI thread. Errors with
    /// [`ChatError::Config`] when the file cannot be read or parsed, or [`ChatError::Storage`]
    /// when the rules cannot be read.
    pub fn read_context(&self) -> Result<ChatContext, ChatError> {
        let config = adamantine_config::load_at(&self.config_path).map_err(ChatError::Config)?;
        let db = Database::open_current(&self.database_path, self.database_key.as_ref())?;
        Ok(self.context(&config, regex_rules::rules(&db)?))
    }

    /// The context of a turn under `config` and `regex`, with the presets of the library that
    /// `config` chooses.
    fn context(&self, config: &Config, regex: Vec<RegexRule>) -> ChatContext {
        ChatContext {
            database_path: self.database_path.clone(),
            database_key: self.database_key.clone(),
            client: self.client.clone(),
            instruct_preset: self.presets.instruct(config).preset.clone(),
            reasoning_preset: Some(self.presets.reasoning(config).preset.clone()),
            context_preset: self.presets.context(config).preset.clone(),
            sampling_overrides: self.sampling_overrides.clone(),
            worldbooks: config.worldbooks.clone(),
            regex,
            files: config.files.clone(),
            context_limit: context_limit(
                config.summarization.context_size,
                self.server.context_size,
            ),
            token_counter: self
                .server
                .token_counter
                .clone()
                .unwrap_or_else(estimating_token_counter),
            clock: self.clock.clone(),
            summarization: config.summarization.clone(),
            group_chat: config.group_chat.clone(),
            file_summaries: self.file_summaries.clone(),
            connection_guard: None,
        }
    }
}

/// The configured context size, lowered to the server's when the server reports a smaller one.
fn context_limit(configured: usize, server: Option<usize>) -> usize {
    match server {
        Some(size) if size >= MIN_SERVER_CONTEXT_SIZE => size.min(configured),
        _ => configured,
    }
}

/// A counter that estimates from the character count, for use until the server's tokenizer has
/// been probed.
pub(crate) fn estimating_token_counter() -> TokenCounter {
    TokenCounter::new_with_backend(TokenizerBackend::Heuristic(HeuristicTokenizer::standard()))
}

/// A reply that arrived but could not be stored: the message as it would have been stored, and
/// where and with what.
#[derive(Debug, Clone, PartialEq)]
pub struct UnsavedReply {
    session_id: String,
    target: ReplyTarget,
    message: Message,
}

/// Which neighbour of a message to move to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Previous,
    Next,
}

#[derive(Debug, Error)]
pub enum ChatError {
    #[error("a message cannot be empty")]
    EmptyMessage,
    #[error("session not found: {id}")]
    SessionNotFound { id: String },
    #[error("nothing to retry: the session's last message is not from the user")]
    NothingToRetry,
    #[error("There is no reply to continue.")]
    NothingToContinue,
    #[error("message {id} does not exist in the session")]
    NodeNotFound { id: NodeId },
    #[error("message {node_id} is not a reply to a user message, so it cannot be regenerated")]
    NotRetryable { node_id: NodeId },
    #[error(
        "message {node_id} is a {role} message, and only user and assistant messages can be edited"
    )]
    NotEditable { node_id: NodeId, role: Role },
    #[error("message {node_id} has no sibling to go to in direction {direction:?}")]
    NoSibling {
        node_id: NodeId,
        direction: Direction,
    },
    /// Every character of the session is a deleted character, so no reply can be asked for
    /// until another character is chosen for it.
    #[error("{0}")]
    CharacterDeleted(DeletedCast),
    /// A speaker was named for a chat that is not a group.
    #[error("session {id} is not a group chat, so it has no members to choose a speaker from")]
    NotAGroup { id: String },
    /// The action values a group reply records from before its turn cannot be read.
    #[error("the action values recorded with message {node_id} cannot be read")]
    UnreadableSnapshot {
        node_id: NodeId,
        #[source]
        source: ActionValueSnapshotError,
    },
    /// The character who wrote a group reply was deleted, so the reply cannot be retried or
    /// continued by them.
    #[error("{name:?}, who wrote this reply, was deleted, so they cannot write it again")]
    SpeakerDeleted { name: String },
    /// A forced turn, or a retried or continued reply, names a speaker the group's cast does not
    /// hold.
    #[error("character {speaker} is not in this group's cast")]
    SpeakerNotInCast { speaker: CharacterId },
    #[error("the session's data could not be read or saved")]
    Storage(#[source] DbError),
    #[error("the settings could not be read")]
    Config(#[source] ConfigError),
    /// The task reading the chat panicked or was cancelled.
    #[error("reading the session did not finish")]
    Interrupted(#[source] tokio::task::JoinError),
}

impl From<DbError> for ChatError {
    fn from(error: DbError) -> Self {
        match error {
            DbError::SessionNotFound { id } => Self::SessionNotFound { id },
            DbError::MessageNotFound { node_id, .. } => Self::NodeNotFound { id: node_id },
            other => Self::Storage(other),
        }
    }
}

/// Taken by a turn, and by condensing on its own, for as long as it runs in a session: both ask the
/// server, which may answer one request at a time, and a turn that follows condensing carries its
/// Summary. One per session shown; cloning shares it.
pub type SessionLane = Arc<tokio::sync::Mutex<()>>;

/// Stops a running turn, or condensing. Cloning shares the same handle.
#[derive(Clone, Debug, Default)]
pub struct StopHandle(Arc<watch::Sender<Stopped>>);

/// What a [`StopHandle`] has stopped, each including the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Stopped {
    #[default]
    Nothing,
    Summary,
    Everything,
}

impl StopHandle {
    /// Ends the turn or the condensing whatever it is doing. From then on it waits for nothing but
    /// the database, to store what it has.
    pub fn stop(&self) {
        self.0.send_replace(Stopped::Everything);
    }

    /// Has the turn go on without a Summary: it cancels the one the turn asks for, and the turn
    /// asks for none after this. The condensing the turn waits for has a handle of its own.
    pub fn cancel_summary(&self) {
        self.0
            .send_modify(|stopped| *stopped = (*stopped).max(Stopped::Summary));
    }

    pub(crate) fn is_stopped(&self) -> bool {
        *self.0.borrow() == Stopped::Everything
    }

    /// Resolves once [`Self::stop`] is called, or at once when it already was.
    pub(crate) async fn stopped(&self) {
        self.reached(Stopped::Everything).await;
    }

    /// Resolves once [`Self::cancel_summary`] or [`Self::stop`] is called, or at once when either
    /// already was.
    pub(crate) async fn summary_cancelled(&self) {
        self.reached(Stopped::Summary).await;
    }

    async fn reached(&self, stopped: Stopped) {
        let mut changes = self.0.subscribe();
        // It fails only once no sender is left, and this handle holds one.
        changes.wait_for(|current| *current >= stopped).await.ok();
    }
}

/// The messages that posting `user_text` with `attachments` stores, in order: a file snapshot of
/// each attachment, then `user_text` as it is. Blank text, which cannot be posted, gives no
/// message.
pub fn sent_messages(user_text: &str, attachments: &[Attachment]) -> Vec<Message> {
    let mut messages = snapshot_messages(attachments);
    if !user_text.trim().is_empty() {
        messages.push(Message::new(Role::User, user_text.to_owned()));
    }
    messages
}

/// A file snapshot of each of `attachments`, in order, holding the text it was read with.
pub(crate) fn snapshot_messages(attachments: &[Attachment]) -> Vec<Message> {
    attachments
        .iter()
        .map(|attachment| {
            Message::new(
                Role::System,
                build_snapshot_body(attachment.basename(), attachment.text()),
            )
        })
        .collect()
}

/// Whether the counter's tokenizer has answered every count asked of it so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TokenizerState {
    #[default]
    Answering,
    Failed,
}

/// The size of a prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptTokens {
    pub count: usize,
    /// What to pass to the next count made with the same counter.
    pub state: TokenizerState,
    /// How many of the oldest messages were left out to count it. Passing it to the next count of
    /// the same session saves tokenize requests.
    pub dropped: usize,
}

/// The prompt a turn would send, read from the database and not yet counted.
pub struct NextPrompt {
    prompt: TurnPrompt,
    token_counter: TokenCounter,
    context_limit: usize,
}

impl NextPrompt {
    /// `prompt`, to be fitted to and counted against `ctx`'s context.
    pub(crate) fn new(ctx: &ChatContext, prompt: TurnPrompt) -> Self {
        Self {
            prompt,
            token_counter: ctx.token_counter.clone(),
            context_limit: ctx.context_limit,
        }
    }

    /// The most tokens the prompt may take, which sending it would trim it to.
    pub fn context_limit(&self) -> usize {
        self.context_limit
    }

    /// The text of the prompt with its `dropped` oldest messages left out, as
    /// [`PromptTokens::dropped`] reports them, with what the presets contribute marked as theirs.
    pub fn segments(&self, dropped: usize) -> SegmentedText {
        self.prompt.render_segments(dropped).0
    }

    /// The tokens of the prompt as sending it would fit it to the context, counted with the
    /// counter that would fit it.
    ///
    /// When the tokenizer cannot count, sending leaves nothing out, so the answer is the
    /// character estimate of the whole prompt. A [`TokenizerState::Failed`] tokenizer is not
    /// asked, because each failed request is logged as an error. `last_drop` is
    /// [`PromptTokens::dropped`] of the session's previous count, or 0; it affects only how many
    /// requests this one makes.
    pub async fn token_count(&self, state: TokenizerState, last_drop: usize) -> PromptTokens {
        if state == TokenizerState::Answering {
            match self.fitted_token_count(last_drop).await {
                Ok((count, dropped)) => {
                    return PromptTokens {
                        count,
                        state,
                        dropped,
                    };
                }
                Err(error) => {
                    tracing::warn!(result = "fallback_estimate", error = %error_chain(&error), "chat.prompt.count");
                }
            }
        }
        PromptTokens {
            count: self
                .token_counter
                .heuristic_count(&self.prompt.render(0).text, 1),
            state: TokenizerState::Failed,
            dropped: 0,
        }
    }

    /// The tokens of the fitted prompt, and how many messages fitting it leaves out.
    async fn fitted_token_count(&self, last_drop: usize) -> Result<(usize, usize), ApiError> {
        let dropped = self
            .prompt
            .drop_to_fit(&self.token_counter, self.context_limit, last_drop)
            .await?;
        let count = self
            .token_counter
            .count_authoritative(&self.prompt.render(dropped).text)
            .await?;
        Ok((count, dropped))
    }
}

/// What one run sets for its turn, as `admc`'s flags give it. The desktop app sets none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnOverrides {
    /// Replaces the system slot for the turn alone, winning over the card's own.
    pub system_prompt: Option<String>,
    /// Replaces the session's author's note for the turn alone: `Some(None)` sends none.
    pub author_note: Option<Option<AuthorNote>>,
    /// Becomes the session's persona, stored with the first message the turn stores.
    pub persona: Option<PersonaId>,
    /// Becomes the session's scenario, stored as `persona` is.
    pub scenario: Option<String>,
}

impl TurnOverrides {
    /// Gives `session` the persona and scenario.
    pub(crate) fn apply(&self, session: &mut Session) {
        if let Some(persona) = &self.persona {
            session.persona = Some(persona.clone());
        }
        if let Some(scenario) = &self.scenario {
            session.scenario = Some(scenario.clone());
        }
    }

    /// What is stored of them with a message, together with `action_values`.
    pub(crate) fn changes(&self, action_values: Option<ActionValueChange>) -> SessionChanges {
        SessionChanges {
            persona: self.persona.clone(),
            scenario: self.scenario.clone(),
            action_values,
        }
    }
}

/// The one way the prompt of `turn` is read, for sending it and for counting it. `session` is its
/// session as the turn sees it, possibly with unsent messages added or its head moved.
///
/// In a group the prompt is the turn prompt of `speaker` (see [`load_group_turn`]). Without a
/// speaker it is that of the member the speaker mode would most likely choose
/// ([`likely_next_speaker`]), or, when the mode chooses none (Directed, or no member eligible),
/// of the first member, which only counting and condensing ask for. Outside a group `speaker` is
/// not read.
pub(crate) fn load_turn_prompt(
    ctx: &ChatContext,
    db: &Database,
    turn: &Turn,
    session: &Session,
    speaker: Option<&CharacterId>,
) -> Result<TurnPrompt, DbError> {
    let overrides = &turn.overrides;
    let linked = match turn.stored_session() {
        Some(id) => db.session_system_prompt(id)?,
        None => db.load_system_prompt(built_in_for(session.character_presence()))?,
    };
    let global_worldbooks = global_worldbook_ids(&ctx.worldbooks, db)?;
    let context = ContextManager::new(ctx.context_limit);
    let presets = TurnPresets {
        instruct: &ctx.instruct_preset,
        reasoning: ctx.reasoning_preset.as_ref(),
        context: &ctx.context_preset,
    };
    let group_speaker = session.is_group().then(|| {
        speaker
            .cloned()
            .or_else(|| likely_next_speaker(session))
            .or_else(|| session.characters.first().map(|member| member.id.clone()))
    });
    let prompt = match group_speaker.flatten() {
        Some(speaker) => load_group_turn(
            session,
            db,
            &speaker,
            &GroupTurnSettings {
                context: &context,
                global_worldbooks: &global_worldbooks,
                regex: &ctx.regex,
                presets,
                linked_prompt: &linked.content,
                run_override: overrides.system_prompt.as_deref(),
                nudge: &ctx.group_chat.nudge_prompt,
            },
        )?,
        None => {
            let card = session_card(session, db)?;
            TurnPrompt::load(
                session,
                db,
                &context,
                &global_worldbooks,
                &ctx.regex,
                &presets,
                &SystemBlockInputs {
                    linked_prompt: &linked.content,
                    card: card.as_ref(),
                    group: None,
                    persona: None,
                    run_override: overrides.system_prompt.as_deref(),
                },
            )?
        }
    };
    let prompt = prompt.with_files(&ctx.files);
    Ok(match &overrides.author_note {
        Some(note) => prompt.with_session_note(note.clone()),
        None => prompt,
    })
}

pub(crate) fn open_session(
    ctx: &ChatContext,
    session_id: &str,
) -> Result<(Database, Session), ChatError> {
    let db = Database::open_current(&ctx.database_path, ctx.database_key.as_ref())?;
    let session = db.load_session(session_id)?;
    Ok((db, session))
}

/// How the request for a reply ended.
enum Outcome {
    Completed,
    Stopped,
    Failed(ReplyFailure),
}

/// Stores `reply` where it would have been stored, under the message it answers, and makes it the
/// session's head, with all that would have been stored with it. A group reply's change to the
/// action values is applied to the values as stored then. Blocks on the database, so call it off
/// the UI thread.
///
/// Errors with [`ChatError::SessionNotFound`] when its session is gone,
/// [`ChatError::NodeNotFound`] when the message it answers is gone, and [`ChatError::Storage`]
/// when the database cannot be read or written.
pub fn store_unsaved_reply(db: &mut Database, reply: &UnsavedReply) -> Result<NodeId, ChatError> {
    Ok(reply.store(db)?)
}

impl UnsavedReply {
    /// The reply as it would be stored.
    pub fn text(&self) -> &str {
        &self.message.content
    }

    /// Stores it under the message it answers, wherever the session's head is by then: condensing
    /// may have added a Summary meanwhile, and another turn a message.
    fn store(&self, db: &mut Database) -> Result<NodeId, DbError> {
        match &self.target {
            ReplyTarget::Stored {
                under,
                above,
                changes,
            } => db.append_message(&self.session_id, *under, above, &self.message, changes),
            ReplyTarget::New(session) => {
                let mut session = session.clone();
                let node_id = session.tree.push(session.tree.head(), self.message.clone());
                db.insert_session(&self.session_id, &session, None)?;
                Ok(node_id)
            }
        }
    }
}

/// What storing a reply needs. SQLite calls block, so this moves to the blocking pool to store.
pub(crate) struct ReplyStorage {
    pub(crate) db: Database,
    pub(crate) session_id: String,
    pub(crate) target: ReplyTarget,
    /// The reply that is continued, which the stored one starts with.
    pub(crate) original: Option<Message>,
    /// Who gives a group reply, which the stored reply records; `None` for a reply in a chat that
    /// is not a group.
    pub(crate) group: Option<GroupReply>,
}

/// Where a reply goes, and what is stored with it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ReplyTarget {
    /// Into its stored session, below the messages `above` it, which are what it answers when the
    /// turn has not stored that yet.
    Stored {
        under: Under,
        above: Vec<Message>,
        changes: SessionChanges,
    },
    /// At the end of the branch of this session, which is stored with it.
    New(Box<Session>),
}

/// A group reply as it is stored: by `speaker`, recording `snapshot`, the action values from
/// before its turn, or none for the retry of a reply that recorded none.
pub(crate) struct GroupReply {
    pub(crate) speaker: CharacterId,
    pub(crate) snapshot: Option<ActionValueSnapshot>,
}

impl ReplyStorage {
    /// Stores the reply to `prompt` that arrived as `reply`, however its request ended, unless
    /// nothing is left of it to store. Returns its node when the request completed, and
    /// otherwise how the turn ends.
    async fn finish(
        self,
        reply: &ReplyStream,
        prompt: &TurnPrompt,
        outcome: Outcome,
    ) -> Result<NodeId, TurnEnd> {
        let message = self.reply_message(reply, prompt);
        let nothing_arrived = reply.raw().trim().is_empty();
        let stored = if nothing_arrived || message.content.trim().is_empty() {
            Ok(None)
        } else {
            store_reply(self, message).await.map(Some)
        };
        Err(match (stored, outcome) {
            (Ok(Some(node_id)), Outcome::Completed) => return Ok(node_id),
            (Ok(None), Outcome::Completed) if nothing_arrived => TurnEnd::EmptyReply,
            (Ok(None), Outcome::Completed) => TurnEnd::ReplyRemovedByRules,
            (Ok(node_id), Outcome::Stopped) => TurnEnd::Stopped { node_id },
            (Ok(node_id), Outcome::Failed(failure)) => TurnEnd::Failed { failure, node_id },
            (Err((error, reply)), outcome) => storage_failed(error, reply, outcome),
        })
    }

    /// The message `reply` is stored as: a new reply, or the continued one with what arrived
    /// added to it, rewritten as a whole by the rules `prompt` has for replies before saving.
    fn reply_message(&self, reply: &ReplyStream, prompt: &TurnPrompt) -> Message {
        let arrived = reply.stored_content();
        match &self.original {
            Some(original) => Message {
                content: prompt
                    .received_reply(&format!("{}{arrived}", original.content))
                    .into_owned(),
                timestamp: adamantine_core::session::now_iso8601(),
                ..original.clone()
            },
            None => {
                let body = prompt.received_reply(&arrived).into_owned();
                let message = match &self.group {
                    Some(group) => group_reply(&group.speaker, group.snapshot.as_ref(), body),
                    None => Message::new(Role::Assistant, body),
                };
                message.with_thought_seconds(reply.thought_seconds())
            }
        }
    }
}

/// Why a reply could not be stored.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("the task storing the reply did not finish")]
    Interrupted(#[source] tokio::task::JoinError),
}

impl StoreError {
    /// Why the reply could not be stored, and then why its `request` failed when it did too, for
    /// the user of `front_end`.
    pub fn described(&self, request: Option<&ReplyFailure>, front_end: FrontEnd) -> String {
        let reason = error_chain(self);
        match request {
            Some(failure) => format!("{reason}. {}", failure.words(front_end)),
            None => reason,
        }
    }
}

/// Stores `message` on the blocking pool, where SQLite may wait on the disk. A reply that could
/// not be stored comes back with the error.
async fn store_reply(
    storage: ReplyStorage,
    message: Message,
) -> Result<NodeId, (StoreError, Box<UnsavedReply>)> {
    let mut db = storage.db;
    let reply = Box::new(UnsavedReply {
        session_id: storage.session_id,
        target: storage.target,
        message,
    });
    let storing = reply.clone();
    match tokio::task::spawn_blocking(move || storing.store(&mut db)).await {
        Ok(Ok(node_id)) => Ok(node_id),
        Ok(Err(error)) => Err((StoreError::Database(error), reply)),
        Err(error) => Err((StoreError::Interrupted(error), reply)),
    }
}

fn storage_failed(error: StoreError, reply: Box<UnsavedReply>, outcome: Outcome) -> TurnEnd {
    tracing::error!(error = error_chain(&error), "chat.store_reply");
    let request = match outcome {
        Outcome::Failed(failure) => Some(Box::new(failure)),
        Outcome::Completed | Outcome::Stopped => None,
    };
    TurnEnd::StorageFailed {
        error,
        request,
        reply,
    }
}

/// Accumulates the raw reply and turns each new fragment into events, splitting the model's
/// thinking from its answer with the reasoning preset.
struct ReplyStream {
    reasoning: Option<ReasoningPreset>,
    raw: String,
    emitted_thought_bytes: usize,
    emitted_reply_bytes: usize,
    first_fragment_at: Option<Instant>,
    thought_closed_at: Option<Instant>,
}

impl ReplyStream {
    fn new(reasoning: Option<ReasoningPreset>) -> Self {
        Self {
            reasoning,
            raw: String::new(),
            emitted_thought_bytes: 0,
            emitted_reply_bytes: 0,
            first_fragment_at: None,
            thought_closed_at: None,
        }
    }

    fn raw(&self) -> &str {
        &self.raw
    }

    /// The text to store: the raw reply with the preset's opener restored when the model did not
    /// echo it.
    fn stored_content(&self) -> String {
        normalize_assistant_content(&self.raw, self.reasoning.as_ref()).into_owned()
    }

    /// How long the model thought: from the first fragment of the reply to the one that closed
    /// the thinking. `None` while it is not closed, and when that took under a second.
    fn thought_seconds(&self) -> Option<u32> {
        measured_thought_seconds(self.first_fragment_at, self.thought_closed_at)
    }

    fn push(&mut self, fragment: &str, received_at: Instant) -> Vec<TurnEvent> {
        self.first_fragment_at.get_or_insert(received_at);
        self.raw.push_str(fragment);
        let Some(preset) = self.reasoning.as_ref().filter(|p| p.splits_thoughts()) else {
            return vec![TurnEvent::Token(fragment.to_owned())];
        };
        let opener = preset.prefix.trim();
        if self.raw.len() < opener.len() && opener.starts_with(self.raw.as_str()) {
            // The model may be echoing the opener the prompt already ends with; wait to see.
            return Vec::new();
        }
        let content = normalize_assistant_content(&self.raw, Some(preset));
        let split = split_first_think_block(&content, Some(preset));
        let thought = split.thought.unwrap_or_default();
        if thought == "\r" && !split.closed {
            return Vec::new();
        }
        let thought = thought
            .strip_prefix("\r\n")
            .or_else(|| thought.strip_prefix('\n'))
            .unwrap_or(thought);
        let visible_thought = if split.closed {
            thought
        } else {
            let held = partial_marker_len(thought, preset.suffix.trim());
            &thought[..thought.len() - held]
        };

        let mut events = Vec::new();
        if visible_thought.len() > self.emitted_thought_bytes {
            events.push(TurnEvent::ReasoningToken(
                visible_thought[self.emitted_thought_bytes..].to_owned(),
            ));
            self.emitted_thought_bytes = visible_thought.len();
        }
        if split.closed && self.thought_closed_at.is_none() {
            self.thought_closed_at = Some(received_at);
            events.push(TurnEvent::ReasoningFinished {
                seconds: self.thought_seconds(),
            });
        }
        if split.after.len() > self.emitted_reply_bytes {
            events.push(TurnEvent::Token(
                split.after[self.emitted_reply_bytes..].to_owned(),
            ));
            self.emitted_reply_bytes = split.after.len();
        }
        events
    }
}

/// The length of the longest tail of `text` that is the start of `marker`, which may be the
/// beginning of the closing marker still arriving.
fn partial_marker_len(text: &str, marker: &str) -> usize {
    (1..marker.len().min(text.len() + 1))
        .rev()
        .find(|&len| {
            marker.is_char_boundary(len)
                && text.is_char_boundary(text.len() - len)
                && text[text.len() - len..] == marker[..len]
        })
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;
    use std::fmt::Debug;
    use std::path::Path;
    use std::time::Duration;

    use adamantine_core::author_note::AuthorNote;
    use adamantine_core::character::CharacterCard;
    use adamantine_core::config::Auth;
    use adamantine_core::files::build_snapshot_body;
    use adamantine_core::persona::{PersonaFile, PersonaId};
    use adamantine_core::preset::builtin_context_presets;
    use adamantine_core::regex_rules::{Scope, Target};
    use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
    use adamantine_core::worldinfo::{Entry, WorldBook};
    use adamantine_protocol::tokenizer::{ServerTokenizeFlavor, ServerTokenizer};
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::{mpsc, oneshot};
    use tokio::time::timeout;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::chat::turn::{Ask, Storing, read_prompt, run_turn};
    use crate::prompt::Activation;
    use crate::sessions_store::{self, NewChat};

    const WAIT: Duration = Duration::from_secs(10);

    pub(crate) struct Store {
        _dir: TempDir,
        pub(crate) path: PathBuf,
        pub(crate) reader: Database,
        pub(crate) session_id: String,
    }

    pub(crate) fn store() -> Store {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("data.db");
        let mut reader = Database::open(&path, None).expect("database opens");
        let session_id = sessions_store::create_session(&mut reader).expect("session is stored");
        Store {
            _dir: dir,
            path,
            reader,
            session_id,
        }
    }

    pub(crate) fn context(store: &Store, api_url: &str) -> ChatContext {
        context_at(&store.path, api_url)
    }

    /// The context of turns in the plaintext database at `database_path`, against `api_url`.
    pub(crate) fn context_at(database_path: &Path, api_url: &str) -> ChatContext {
        ChatContext {
            database_path: database_path.to_owned(),
            database_key: None,
            client: ApiClient::new(api_url, false, Auth::None),
            instruct_preset: InstructPreset::default(),
            reasoning_preset: None,
            context_preset: builtin_context_presets().remove(0).preset,
            sampling_overrides: SamplingOverrides::default(),
            worldbooks: Vec::new(),
            regex: Vec::new(),
            files: FilesConfig::default(),
            context_limit: 8192,
            token_counter: estimating_token_counter(),
            clock: system_clock(),
            summarization: SummarizationConfig::default(),
            group_chat: GroupChatConfig::default(),
            file_summaries: SummariesInFlight::default(),
            connection_guard: None,
        }
    }

    fn deepseek() -> ReasoningPreset {
        ReasoningPreset {
            name: "deepseek".to_owned(),
            prefix: "<think>\n".to_owned(),
            suffix: "\n</think>".to_owned(),
        }
    }

    fn sse_line(token: &str) -> String {
        format!("data: {}\n\n", json!({ "choices": [{ "text": token }] }))
    }

    pub(crate) fn sse_body(tokens: &[&str]) -> String {
        let mut body: String = tokens.iter().map(|token| sse_line(token)).collect();
        body.push_str("data: [DONE]\n\n");
        body
    }

    async fn mock_completions(response: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(response)
            .mount(&server)
            .await;
        server
    }

    pub(crate) fn api_url(server: &MockServer) -> String {
        format!("{}/v1", server.uri())
    }

    /// Posting `text` without attachments, answered by whoever the chat has reply.
    pub(crate) fn say(text: &str) -> Ask {
        Ask::Send {
            text: text.to_owned(),
            attachments: Vec::new(),
            speaker: None,
        }
    }

    /// Answering the branch as it is.
    pub(crate) const ANSWER: Ask = Ask::Answer { speaker: None };

    /// `ask` of session `session_id`, with nothing overridden.
    pub(crate) fn turn(session_id: &str, ask: Ask) -> Turn {
        Turn {
            session_id: session_id.to_owned(),
            ask,
            overrides: TurnOverrides::default(),
            storing: Storing::MessageFirst,
        }
    }

    /// Starts the turn `ask` asks of `session_id`.
    pub(crate) fn start(
        ctx: &ChatContext,
        session_id: &str,
        ask: Ask,
        stop: StopHandle,
    ) -> mpsc::Receiver<TurnEvent> {
        let lane = SessionLane::default();
        let (work, events) = run_turn(ctx.clone(), turn(session_id, ask), lane, stop);
        tokio::spawn(work);
        events
    }

    /// The next event about the reply, past the reports that the message was posted and the prompt
    /// sent, and the fragments as they were received.
    pub(crate) async fn next_event(events: &mut mpsc::Receiver<TurnEvent>) -> Option<TurnEvent> {
        loop {
            let event = timeout(WAIT, events.recv())
                .await
                .expect("an event arrives in time");
            if !matches!(
                event,
                Some(TurnEvent::Posted | TurnEvent::PromptSent { .. } | TurnEvent::Received(_))
            ) {
                return event;
            }
        }
    }

    pub(crate) async fn all_events(events: &mut mpsc::Receiver<TurnEvent>) -> Vec<TurnEvent> {
        let mut seen = Vec::new();
        while let Some(event) = next_event(events).await {
            seen.push(event);
        }
        seen
    }

    /// Why the turn `ask` asks of `session_id` is refused.
    pub(crate) async fn refusal(ctx: &ChatContext, session_id: &str, ask: Ask) -> ChatError {
        let mut running = start(ctx, session_id, ask, StopHandle::default());
        let mut events = raw_events(&mut running).await;
        match (events.pop(), events.as_slice()) {
            (Some(TurnEvent::Ended(TurnEnd::Refused(error))), []) => error,
            other => panic!("the turn is refused, and nothing else happens: {other:?}"),
        }
    }

    /// Waits until `server` has received a request.
    pub(crate) async fn request_received(server: &MockServer) {
        timeout(WAIT, async {
            while server
                .received_requests()
                .await
                .unwrap_or_default()
                .is_empty()
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the request reaches the server");
    }

    /// Checks events by what they show, because the error of a refusal cannot be compared.
    pub(crate) fn assert_shown(got: impl Debug, expected: impl Debug) {
        assert_eq!(format!("{got:#?}"), format!("{expected:#?}"));
    }

    pub(crate) fn stored(store: &Store) -> Session {
        store
            .reader
            .load_session(&store.session_id)
            .expect("session loads")
    }

    pub(crate) fn contents(session: &Session) -> Vec<(Role, String)> {
        session
            .tree
            .nodes()
            .iter()
            .map(|node| (node.message.role, node.message.content.clone()))
            .collect()
    }

    /// Serves one streamed completion over a raw socket so a test controls when the body ends:
    /// the headers and `tokens` are sent, then the connection is held open. The receiver
    /// resolves when the client closes it.
    pub(crate) async fn stalled_stream(tokens: &[&str]) -> (String, oneshot::Receiver<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port is bound");
        let url = format!(
            "http://{}/v1",
            listener.local_addr().expect("local address")
        );
        let (closed_tx, closed_rx) = oneshot::channel();
        let chunks: Vec<String> = tokens.iter().map(|token| sse_line(token)).collect();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("client connects");
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.expect("request is read");
                request.extend_from_slice(&buffer[..read]);
            }
            let mut response = String::from(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n",
            );
            for chunk in chunks {
                response.push_str(&format!("{:x}\r\n{chunk}\r\n", chunk.len()));
            }
            socket
                .write_all(response.as_bytes())
                .await
                .expect("response is written");
            while socket.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
            closed_tx.send(()).ok();
        });
        (url, closed_rx)
    }

    #[tokio::test]
    async fn a_stopped_turns_reply_and_the_next_turns_message_are_stored_whatever_else_is() {
        let store = store();
        let (stalled, _closed) = stalled_stream(&["Half"]).await;
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["Whole"])))
                .await;
        let stop = StopHandle::default();
        let mut first = start(
            &context(&store, &stalled),
            &store.session_id,
            say("First"),
            stop.clone(),
        );
        assert!(matches!(
            next_event(&mut first).await,
            Some(TurnEvent::Token(_))
        ));

        // Another writer stores a message while both wait to store theirs.
        let other = Database::open(store.reader.path(), None).expect("another connection opens");
        other
            .execute_batch(
                "BEGIN IMMEDIATE;
                 INSERT INTO messages (id, session_id, parent_id, role, content, timestamp)
                 SELECT 1, session_id, 0, 'system', 'Elsewhere', timestamp FROM messages;",
            )
            .expect("the write lock is taken");
        stop.stop();
        let ctx = context(&store, &api_url(&server));
        let mut second = start(
            &ctx,
            &store.session_id,
            say("Second"),
            StopHandle::default(),
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        other.execute_batch("COMMIT").expect("the lock is released");
        all_events(&mut first).await;
        all_events(&mut second).await;

        let tree = stored(&store).tree;
        let under = |text: &str| {
            let node = tree
                .nodes()
                .iter()
                .find(|node| node.message.content == text);
            let parent = node.unwrap_or_else(|| panic!("{text} is stored")).parent;
            parent
                .and_then(|id| tree.node(id))
                .map(|node| node.message.content.as_str())
        };
        assert_eq!(under("Elsewhere"), Some("First"));
        assert_eq!(under("Half"), Some("First"));
        assert_eq!(under("Whole"), Some("Second"));
    }

    #[tokio::test]
    async fn a_streamed_reply_is_stored_before_it_is_announced() {
        let store = store();
        let server = mock_completions(
            ResponseTemplate::new(200).set_body_string(sse_body(&["Hello", " world"])),
        )
        .await;
        let mut running = start(
            &context(&store, &api_url(&server)),
            &store.session_id,
            say("Hi there"),
            StopHandle::default(),
        );

        let streamed = [
            next_event(&mut running).await.unwrap(),
            next_event(&mut running).await.unwrap(),
        ];
        assert_shown(
            &streamed,
            &[
                TurnEvent::Token("Hello".to_owned()),
                TurnEvent::Token(" world".to_owned()),
            ],
        );
        let Some(TurnEvent::ReplyStored { node_id }) = next_event(&mut running).await else {
            panic!("the stored reply is announced");
        };

        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Hi there".to_owned()),
                (Role::Assistant, "Hello world".to_owned())
            ],
            "the reply is stored by the time it is announced"
        );
        assert_eq!(session.tree.head(), Some(node_id));
        assert_eq!(session.tree.node(node_id).and_then(|n| n.parent), Some(0));
        assert_shown(
            &all_events(&mut running).await,
            &[TurnEvent::Ended(TurnEnd::HandedBack)],
        );
    }

    #[tokio::test]
    async fn the_prompt_carries_the_branch_and_the_new_message() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut first = start(
            &ctx,
            &store.session_id,
            say("first question"),
            StopHandle::default(),
        );
        all_events(&mut first).await;
        let mut second = start(
            &ctx,
            &store.session_id,
            say("second question"),
            StopHandle::default(),
        );
        all_events(&mut second).await;

        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[1].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(prompt.contains("first question"), "prompt: {prompt}");
        assert!(prompt.contains("second question"), "prompt: {prompt}");
        assert_eq!(body["stream"], json!(true));
        let session = stored(&store);
        assert_eq!(session.tree.node_count(), 4);
        assert_eq!(session.tree.branch_path().len(), 4);
    }

    #[tokio::test]
    async fn the_prompt_of_a_character_session_carries_the_card_the_greeting_and_the_persona() {
        let mut store = store();
        let card = CharacterCard {
            name: "Ada Lovelace".to_owned(),
            description: "{{char}} is a mathematician who writes to {{user}}.".to_owned(),
            first_mes: "Good day, {{user}}.".to_owned(),
            ..CharacterCard::default()
        };
        let ada = store
            .reader
            .insert_character(&card)
            .expect("card is stored");
        let charles = store
            .reader
            .insert_persona(&PersonaFile {
                name: "Charles".to_owned(),
                persona: "An inventor of engines.".to_owned(),
            })
            .expect("persona is stored");
        let session_id = sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &ada,
                persona: Some(&charles),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut running = start(
            &ctx,
            &session_id,
            say("How are you?"),
            StopHandle::default(),
        );
        all_events(&mut running).await;

        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(
            prompt.contains("Ada Lovelace is a mathematician who writes to Charles."),
            "prompt: {prompt}"
        );
        assert!(
            prompt.contains("\nAn inventor of engines.") && !prompt.contains("The user's name is"),
            "prompt: {prompt}"
        );
        assert!(prompt.contains("Good day, Charles."), "prompt: {prompt}");
        assert!(prompt.contains("How are you?"), "prompt: {prompt}");
    }

    /// The prompt the server receives for one message sent in `session_id` under `ctx`, whose
    /// API URL is replaced by a fresh mock server's.
    async fn sent_prompt(ctx: ChatContext, session_id: &str) -> String {
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = ChatContext {
            client: ApiClient::new(&api_url(&server), false, Auth::None),
            ..ctx
        };
        let mut running = start(&ctx, session_id, say("Hello."), StopHandle::default());
        all_events(&mut running).await;
        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        body["prompt"].as_str().expect("prompt is text").to_owned()
    }

    fn insert_persona(store: &Store, name: &str, description: &str) -> PersonaId {
        store
            .reader
            .insert_persona(&PersonaFile {
                name: name.to_owned(),
                persona: description.to_owned(),
            })
            .expect("persona is stored")
    }

    #[tokio::test]
    async fn the_persona_reaches_the_prompt_exactly_once_with_and_without_a_character() {
        let mut store = store();
        let charles = insert_persona(&store, "Charles", "An inventor of engines.");
        let ada = store
            .reader
            .insert_character(&ada())
            .expect("card is stored");
        let with_character = sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &ada,
                persona: Some(&charles),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("character session is created");
        let without_character =
            sessions_store::create_session_with(&mut store.reader, Some(&charles))
                .expect("plain session is created");

        for session_id in [with_character, without_character] {
            let prompt = sent_prompt(context(&store, "http://unused"), &session_id).await;
            assert_eq!(
                prompt.matches("An inventor of engines.").count(),
                1,
                "prompt: {prompt}"
            );
            assert!(!prompt.contains("Charles"), "prompt: {prompt}");
        }
    }

    #[tokio::test]
    async fn a_persona_with_an_empty_description_adds_nothing_to_the_prompt() {
        let mut store = store();
        let charles = insert_persona(&store, "Charles", "");
        let with_persona = sessions_store::create_session_with(&mut store.reader, Some(&charles))
            .expect("session with a persona is created");
        let without_persona = sessions_store::create_session_with(&mut store.reader, None)
            .expect("session without a persona is created");

        let ctx = context(&store, "http://unused");
        assert_eq!(
            sent_prompt(ctx.clone(), &with_persona).await,
            sent_prompt(ctx, &without_persona).await
        );
    }

    #[tokio::test]
    async fn the_story_string_accepts_the_snake_case_variable_spellings() {
        let mut store = store();
        let card = CharacterCard {
            mes_example: "<START>\n{{char}}: Good day.".to_owned(),
            ..ada()
        };
        let session_id = character_session(&mut store, &card);
        let ctx = ChatContext {
            context_preset: ContextPreset {
                story_string:
                    "[{{wi_before}}][{{wi_after}}][{{mes_examples}}][{{wiBefore}}][{{wiAfter}}]"
                        .to_owned(),
                ..ContextPreset::default()
            },
            ..context(&store, "http://unused")
        };

        let prompt = sent_prompt(ctx, &session_id).await;

        assert!(
            prompt.contains("[][][<START>\nAda Lovelace: Good day.][][]"),
            "prompt: {prompt}"
        );
    }

    #[tokio::test]
    async fn the_prompt_greeting_names_the_chats_persona() {
        let mut store = store();
        let card = CharacterCard {
            name: "Ada Lovelace".to_owned(),
            first_mes: "Good day, {{user}}.".to_owned(),
            ..CharacterCard::default()
        };
        let ada = store
            .reader
            .insert_character(&card)
            .expect("card is stored");
        let babbage = store
            .reader
            .insert_persona(&PersonaFile {
                name: "Babbage".to_owned(),
                persona: String::new(),
            })
            .expect("persona is stored");
        let session_id = sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &ada,
                persona: Some(&babbage),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut running = start(&ctx, &session_id, say("Hi"), StopHandle::default());
        all_events(&mut running).await;

        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(prompt.contains("Good day, Babbage."), "prompt: {prompt}");
        assert!(!prompt.contains("{{user}}"), "prompt: {prompt}");
    }

    #[tokio::test]
    async fn a_chat_whose_character_was_deleted_refuses_to_send_until_another_card_is_chosen() {
        let mut store = store();
        let [ada, bob] = ["Ada Lovelace", "Bob"].map(|name| {
            store
                .reader
                .insert_character(&CharacterCard {
                    name: name.to_owned(),
                    description: format!("{name} is here."),
                    ..CharacterCard::default()
                })
                .expect("card is stored")
        });
        let session_id = sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &ada,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let ctx = context(&store, &api_url(&server));
        crate::characters::delete_character(&mut store.reader, &ada).expect("card is deleted");

        let refused = refusal(&ctx, &session_id, say("Hello?")).await;

        assert!(
            matches!(&refused, ChatError::CharacterDeleted(cast) if cast.names == ["Ada Lovelace"]),
            "{refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            "this session's character \"Ada Lovelace\" was deleted; choose another character to \
             continue it"
        );
        assert!(
            store
                .reader
                .load_session(&session_id)
                .expect("session loads")
                .tree
                .nodes()
                .is_empty(),
            "nothing is stored"
        );
        let mut without_character = start(
            &ctx,
            &store.session_id,
            say("Anyone?"),
            StopHandle::default(),
        );
        all_events(&mut without_character).await;

        crate::characters::replace_deleted_character(&mut store.reader, &session_id, &bob)
            .expect("the chat is relinked");
        let mut running = start(&ctx, &session_id, say("Hello?"), StopHandle::default());
        all_events(&mut running).await;

        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        assert_eq!(requests.len(), 2);
        let body: serde_json::Value =
            serde_json::from_slice(&requests[1].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(prompt.contains("Bob is here."), "prompt: {prompt}");
        assert!(!prompt.contains("Ada"), "prompt: {prompt}");
    }

    /// Sends `text` in `session_id` with a context `configure` adjusts and returns the prompt the
    /// server received.
    async fn prompt_sent(
        store: &Store,
        session_id: &str,
        text: &str,
        configure: impl FnOnce(&mut ChatContext),
    ) -> String {
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let mut ctx = context(store, &api_url(&server));
        configure(&mut ctx);
        let mut running = start(&ctx, session_id, say(text), StopHandle::default());
        all_events(&mut running).await;
        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        body["prompt"].as_str().expect("prompt is text").to_owned()
    }

    /// Stores `card` and a session with it, and returns the session's id.
    fn character_session(store: &mut Store, card: &CharacterCard) -> String {
        let character = store.reader.insert_character(card).expect("card is stored");
        sessions_store::create_chat(
            &mut store.reader,
            &NewChat {
                character: &character,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created")
    }

    fn ada() -> CharacterCard {
        CharacterCard {
            name: "Ada Lovelace".to_owned(),
            first_mes: "Good day.".to_owned(),
            ..CharacterCard::default()
        }
    }

    /// Stores `messages` in order at the end of the session's visible branch.
    fn seed(store: &mut Store, messages: Vec<Message>) {
        for message in &messages {
            store
                .reader
                .append_message(
                    &store.session_id,
                    Under::Head,
                    &[],
                    message,
                    &SessionChanges::default(),
                )
                .expect("message is stored");
        }
    }

    #[tokio::test]
    async fn the_prompt_carries_the_world_book_entry_a_keyword_triggers() {
        let mut store = store();
        let session_id = character_session(&mut store, &ada());
        let lore = store
            .reader
            .insert_worldbook(&WorldBook {
                name: "Lore".to_owned(),
                entries: vec![Entry {
                    title: String::new(),
                    keys: vec!["dragon".to_owned()],
                    secondary_keys: Vec::new(),
                    selective: false,
                    content: "Dragons hoard {{char}}'s gold.".to_owned(),
                    constant: false,
                    enabled: true,
                    order: 0,
                    depth: 4,
                    case_sensitive: false,
                }],
            })
            .expect("World book is stored");

        let prompt = prompt_sent(&store, &session_id, "Tell me about the dragon", |ctx| {
            ctx.worldbooks = vec![lore.to_string()];
        })
        .await;

        assert!(
            prompt.contains("Dragons hoard Ada Lovelace's gold."),
            "prompt: {prompt}"
        );
    }

    #[tokio::test]
    async fn a_world_book_key_matches_the_characters_name_a_message_writes_as_char() {
        let mut store = store();
        let session_id = character_session(&mut store, &ada());
        let lore = store
            .reader
            .insert_worldbook(&WorldBook {
                name: "Names".to_owned(),
                entries: vec![
                    keyed_entry("Ada", "Lovelace", "LOVELACE-LORE"),
                    keyed_entry("Char", "{{char}}", "MACRO-LORE"),
                ],
            })
            .expect("World book is stored");

        let prompt = prompt_sent(&store, &session_id, "Good morning, {{char}}", |ctx| {
            ctx.worldbooks = vec![lore.to_string()];
        })
        .await;

        assert!(prompt.contains("LOVELACE-LORE"), "prompt: {prompt}");
        assert!(!prompt.contains("MACRO-LORE"), "prompt: {prompt}");
    }

    #[tokio::test]
    async fn the_prompt_carries_the_card_author_note_at_its_depth() {
        let mut store = store();
        let card = CharacterCard {
            author_note: Some(AuthorNote {
                text: "[Answer in one line.]".to_owned(),
                depth: 1,
            }),
            ..ada()
        };
        let session_id = character_session(&mut store, &card);

        let prompt = prompt_sent(&store, &session_id, "How are you?", |_| {}).await;

        let position = |text: &str| {
            prompt
                .find(text)
                .unwrap_or_else(|| panic!("{text:?} is missing from the prompt: {prompt}"))
        };
        assert!(
            position("Good day.") < position("[Answer in one line.]")
                && position("[Answer in one line.]") < position("How are you?"),
            "a note at depth 1 goes before the last message: {prompt}"
        );
    }

    #[test]
    fn a_turn_context_holds_the_rules_stored_in_the_database_and_none_from_the_config() {
        let store = store();
        let stored_rule = RegexRule {
            name: "stored".to_owned(),
            pattern: "a".to_owned(),
            replacement: "b".to_owned(),
            scopes: BTreeSet::from([Scope::Display]),
            targets: BTreeSet::from([Target::Assistant]),
            enabled: false,
        };
        crate::regex_rules::create(&store.reader, &stored_rule).expect("rule is stored");
        let config_path = store.path.with_file_name("config.toml");
        std::fs::write(
            &config_path,
            "[[regex]]\nname = \"config\"\npattern = \"c\"\nreplacement = \"d\"\n",
        )
        .expect("config is written");
        let connection = ChatConnection {
            config_path,
            presets: Arc::new(PresetLibrary::builtin()),
            client: ApiClient::new("http://127.0.0.1:9/v1", false, Auth::None),
            sampling_overrides: SamplingOverrides::default(),
            database_path: store.path.clone(),
            database_key: None,
            server: ServerReports::default(),
            clock: system_clock(),
            file_summaries: SummariesInFlight::default(),
        };

        let context = connection.read_context().expect("the context is read");

        assert_eq!(context.regex, [stored_rule]);
    }

    #[tokio::test]
    async fn a_prompt_send_rule_rewrites_the_text_sent_and_not_the_text_stored() {
        let store = store();

        let prompt = prompt_sent(&store, &store.session_id, "the secret word", |ctx| {
            ctx.regex = vec![RegexRule {
                name: "redact".to_owned(),
                pattern: "secret".to_owned(),
                replacement: "[redacted]".to_owned(),
                scopes: BTreeSet::from([Scope::PromptSend]),
                targets: BTreeSet::from([Target::from_role(Role::User)]),
                enabled: true,
            }];
        })
        .await;

        assert!(prompt.contains("the [redacted] word"), "prompt: {prompt}");
        assert!(!prompt.contains("secret"), "prompt: {prompt}");
        assert_eq!(
            contents(&stored(&store))[0],
            (Role::User, "the secret word".to_owned())
        );
    }

    fn rule(pattern: &str, replacement: &str, scopes: &[Scope], targets: &[Target]) -> RegexRule {
        RegexRule {
            name: pattern.to_owned(),
            pattern: pattern.to_owned(),
            replacement: replacement.to_owned(),
            scopes: scopes.iter().copied().collect(),
            targets: targets.iter().copied().collect(),
            enabled: true,
        }
    }

    fn american_spelling() -> RegexRule {
        rule(
            "colour",
            "color",
            &[Scope::PromptRecv],
            &[Target::Assistant],
        )
    }

    #[tokio::test]
    async fn a_receive_rule_rewrites_the_new_reply_as_it_is_stored_and_never_an_earlier_one() {
        let mut store = store();
        seed(
            &mut store,
            vec![
                Message::new(Role::User, "hi".to_owned()),
                Message::new(Role::Assistant, "an old colour".to_owned()),
            ],
        );
        let server = mock_completions(
            ResponseTemplate::new(200).set_body_string(sse_body(&["the col", "our red"])),
        )
        .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![american_spelling()];

        let mut running = start(
            &ctx,
            &store.session_id,
            say("which colour?"),
            StopHandle::default(),
        );
        let events = all_events(&mut running).await;

        assert!(
            matches!(events.last(), Some(TurnEvent::Ended(TurnEnd::HandedBack))),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "hi".to_owned()),
                (Role::Assistant, "an old colour".to_owned()),
                (Role::User, "which colour?".to_owned()),
                (Role::Assistant, "the color red".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_receive_rule_rewrites_a_retried_reply() {
        let mut store = store();
        seed(
            &mut store,
            vec![Message::new(Role::User, "which colour?".to_owned())],
        );
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["colour"])))
                .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![american_spelling()];

        let mut running = start(&ctx, &store.session_id, ANSWER, StopHandle::default());
        all_events(&mut running).await;

        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "which colour?".to_owned()),
                (Role::Assistant, "color".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_receive_rule_rewrites_the_partial_reply_a_stop_keeps() {
        let store = store();
        let (url, _closed) = stalled_stream(&["the col", "our"]).await;
        let stop = StopHandle::default();
        let mut ctx = context(&store, &url);
        ctx.regex = vec![american_spelling()];
        let mut running = start(&ctx, &store.session_id, say("which colour?"), stop.clone());
        next_event(&mut running).await;
        next_event(&mut running).await;

        stop.stop();
        let events = all_events(&mut running).await;

        assert!(
            matches!(
                events.as_slice(),
                [TurnEvent::Ended(TurnEnd::Stopped { node_id: Some(_) })]
            ),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "which colour?".to_owned()),
                (Role::Assistant, "the color".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_receive_rule_rewrites_a_continued_reply_across_the_old_and_new_text() {
        let mut store = store();
        seed(
            &mut store,
            vec![Message::new(Role::Assistant, "It is col".to_owned())],
        );
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["our red."])))
                .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![american_spelling()];

        let mut running = start(
            &ctx,
            &store.session_id,
            Ask::Continue,
            StopHandle::default(),
        );
        all_events(&mut running).await;

        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::Assistant, "It is col".to_owned()),
                (Role::Assistant, "It is color red.".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn a_reply_the_receive_rules_empty_is_not_stored() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["<junk>"])))
                .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![rule(
            "<junk>",
            "",
            &[Scope::PromptRecv],
            &[Target::Assistant],
        )];

        let mut running = start(&ctx, &store.session_id, say("Hello"), StopHandle::default());

        assert_shown(
            all_events(&mut running).await.last(),
            Some(&TurnEvent::Ended(TurnEnd::ReplyRemovedByRules)),
        );
        assert_eq!(
            contents(&stored(&store)),
            [(Role::User, "Hello".to_owned())]
        );
    }

    #[tokio::test]
    async fn a_stopped_reply_the_receive_rules_empty_is_not_stored() {
        let store = store();
        let (url, _closed) = stalled_stream(&["<junk>"]).await;
        let stop = StopHandle::default();
        let mut ctx = context(&store, &url);
        ctx.regex = vec![rule(
            "<junk>",
            "",
            &[Scope::PromptRecv],
            &[Target::Assistant],
        )];
        let mut running = start(&ctx, &store.session_id, say("Hello"), stop.clone());
        next_event(&mut running).await;

        stop.stop();

        assert_shown(
            &all_events(&mut running).await,
            &[TurnEvent::Ended(TurnEnd::Stopped { node_id: None })],
        );
        assert_eq!(
            contents(&stored(&store)),
            [(Role::User, "Hello".to_owned())]
        );
    }

    /// A continuation is not split into thinking and answer, so a draft built from the original
    /// text followed by what streams in holds the thinking markers where storing puts them.
    #[tokio::test]
    async fn a_continuation_streams_thinking_markers_as_reply_text_after_the_original() {
        let mut store = store();
        seed(
            &mut store,
            vec![Message::new(Role::Assistant, "Once upon".to_owned())],
        );
        let server = mock_completions(
            ResponseTemplate::new(200)
                .set_body_string(sse_body(&["<think>\nplan\n</think>", " a time"])),
        )
        .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.reasoning_preset = Some(deepseek());

        let mut running = start(
            &ctx,
            &store.session_id,
            Ask::Continue,
            StopHandle::default(),
        );
        let events = all_events(&mut running).await;

        let streamed: String = events
            .iter()
            .filter_map(|event| match event {
                TurnEvent::Token(token) => Some(token.as_str()),
                TurnEvent::ReasoningToken(_) => panic!("a continuation streams no thinking"),
                _ => None,
            })
            .collect();
        assert_eq!(
            contents(&stored(&store))[1],
            (Role::Assistant, format!("Once upon{streamed}"))
        );
    }

    #[tokio::test]
    async fn a_file_snapshot_is_sent_untouched_by_send_rules() {
        let mut store = store();
        let snapshot = build_snapshot_body("notes.txt", "the colour chart");
        seed(
            &mut store,
            vec![Message::new(Role::System, snapshot.clone())],
        );
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.regex = vec![rule(
            "colour",
            "color",
            &[Scope::PromptSend],
            &[Target::System, Target::User],
        )];

        let mut running = start(
            &ctx,
            &store.session_id,
            say("read the colour chart"),
            StopHandle::default(),
        );
        all_events(&mut running).await;

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        let prompt = body["prompt"].as_str().unwrap();
        assert!(prompt.contains(&snapshot), "{prompt}");
        assert!(prompt.contains("read the color chart"), "{prompt}");
    }

    #[tokio::test]
    async fn history_before_the_last_summary_is_sent_as_the_summary() {
        let mut store = store();
        seed(
            &mut store,
            vec![
                Message::new(Role::User, "ancient history".to_owned()),
                Message::new(Role::Assistant, "an old reply".to_owned()),
                Message::new(Role::Summary, "The story so far.".to_owned()),
            ],
        );

        let prompt = prompt_sent(&store, &store.session_id, "a new question", |_| {}).await;

        assert!(prompt.contains("The story so far."), "prompt: {prompt}");
        assert!(prompt.contains("a new question"), "prompt: {prompt}");
        assert!(!prompt.contains("ancient history"), "prompt: {prompt}");
        assert!(!prompt.contains("an old reply"), "prompt: {prompt}");
    }

    fn keyed_entry(title: &str, key: &str, content: &str) -> Entry {
        Entry {
            title: title.to_owned(),
            keys: vec![key.to_owned()],
            content: content.to_owned(),
            depth: 20,
            ..Entry::blank()
        }
    }

    #[tokio::test]
    async fn the_active_entries_reported_are_those_of_the_prompt_sent_after_fitting() {
        let mut store = store();
        let mut history = padded_history();
        history[0].content.push_str(" the lighthouse");
        seed(&mut store, history);
        let lore = store
            .reader
            .insert_worldbook(&WorldBook {
                name: "Lore".to_owned(),
                entries: vec![
                    keyed_entry("Lighthouse", "lighthouse", "LIGHTHOUSE-LORE"),
                    keyed_entry("", "harbour", "HARBOUR-LORE"),
                ],
            })
            .expect("World book is stored");
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["ok"]))).await;
        let mut ctx = context(&store, &api_url(&server));
        // Only the newest padded message fits beside the question, so the oldest, which names
        // the lighthouse, is left out; a trial render that kept it activated that entry.
        ctx.context_limit = 300;
        ctx.summarization.enabled = false;
        ctx.worldbooks = vec![lore.to_string()];

        let mut running = start(
            &ctx,
            &store.session_id,
            say("the harbour"),
            StopHandle::default(),
        );
        let events = raw_events(&mut running).await;

        assert_shown(
            events.get(1),
            Some(TurnEvent::PromptSent {
                activations: vec![Activation {
                    book: lore,
                    book_name: "Lore".to_owned(),
                    entry: 1,
                    title: String::new(),
                    keys: vec!["harbour".to_owned()],
                }],
            }),
        );
        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        let body: serde_json::Value =
            serde_json::from_slice(&requests[0].body).expect("request body is JSON");
        let prompt = body["prompt"].as_str().expect("prompt is text");
        assert!(prompt.contains("HARBOUR-LORE"), "prompt: {prompt}");
        assert!(!prompt.contains("LIGHTHOUSE-LORE"), "prompt: {prompt}");
    }

    #[tokio::test]
    async fn a_history_too_long_for_the_context_loses_its_oldest_messages_first() {
        let mut store = store();
        let padding = "x".repeat(600);
        seed(
            &mut store,
            (0..6)
                .map(|i| {
                    let role = if i % 2 == 0 {
                        Role::User
                    } else {
                        Role::Assistant
                    };
                    Message::new(role, format!("message {i} {padding}"))
                })
                .collect(),
        );

        // The character estimate puts each padded message near 180 tokens, so only the newest
        // one fits beside the new question.
        let prompt = prompt_sent(&store, &store.session_id, "the newest question", |ctx| {
            ctx.context_limit = 300;
            ctx.summarization.enabled = false;
        })
        .await;

        assert!(prompt.contains("the newest question"), "prompt: {prompt}");
        assert!(prompt.contains("message 5 "), "prompt: {prompt}");
        for dropped in 0..5 {
            assert!(
                !prompt.contains(&format!("message {dropped} ")),
                "message {dropped} should be left out: {prompt}"
            );
        }
    }

    #[tokio::test]
    async fn stopping_keeps_the_partial_reply_as_a_branch_before_announcing_it() {
        let store = store();
        let (url, closed) = stalled_stream(&["partial", " text"]).await;
        let stop = StopHandle::default();
        let mut running = start(
            &context(&store, &url),
            &store.session_id,
            say("Tell me more"),
            stop.clone(),
        );

        assert_shown(
            next_event(&mut running).await,
            Some(TurnEvent::Token("partial".to_owned())),
        );
        assert_shown(
            next_event(&mut running).await,
            Some(TurnEvent::Token(" text".to_owned())),
        );
        stop.stop();
        let Some(TurnEvent::Ended(TurnEnd::Stopped {
            node_id: Some(node_id),
        })) = next_event(&mut running).await
        else {
            panic!("stopping reports the stored partial reply");
        };

        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Tell me more".to_owned()),
                (Role::Assistant, "partial text".to_owned())
            ]
        );
        assert_eq!(session.tree.node(node_id).and_then(|n| n.parent), Some(0));
        assert_eq!(session.tree.head(), Some(node_id));
        assert!(next_event(&mut running).await.is_none());
        timeout(WAIT, closed)
            .await
            .expect("the request is abandoned")
            .expect("the server saw the connection close");
    }

    #[tokio::test]
    async fn a_stop_requested_before_the_message_is_sent_ends_the_generation_at_once() {
        let store = store();
        let (url, _closed) = stalled_stream(&["never read"]).await;
        let stop = StopHandle::default();
        stop.stop();

        let mut running = start(
            &context(&store, &url),
            &store.session_id,
            say("Hello"),
            stop,
        );

        // Nothing is sent, so no prompt is reported.
        assert_shown(
            raw_events(&mut running).await,
            [
                TurnEvent::Posted,
                TurnEvent::Ended(TurnEnd::Stopped { node_id: None }),
            ],
        );
        assert_eq!(
            contents(&stored(&store)),
            [(Role::User, "Hello".to_owned())]
        );
        assert!(next_event(&mut running).await.is_none());
    }

    /// Every event of `generation`, the prompt report included, until its channel closes.
    async fn raw_events(running: &mut mpsc::Receiver<TurnEvent>) -> Vec<TurnEvent> {
        let mut events = Vec::new();
        while let Some(event) = timeout(WAIT, running.recv())
            .await
            .expect("an event arrives in time")
        {
            events.push(event);
        }
        events
    }

    #[tokio::test]
    async fn the_prompt_is_reported_sent_once_before_the_first_fragment_of_the_reply() {
        let store = store();
        let server = mock_completions(
            ResponseTemplate::new(200).set_body_string(sse_body(&["Hi", " there"])),
        )
        .await;

        let mut running = start(
            &context(&store, &api_url(&server)),
            &store.session_id,
            say("Hello"),
            StopHandle::default(),
        );
        let events = raw_events(&mut running).await;

        let reports: Vec<usize> = events
            .iter()
            .enumerate()
            .filter(|(_, event)| matches!(event, TurnEvent::PromptSent { .. }))
            .map(|(position, _)| position)
            .collect();
        assert_eq!(reports, [1], "{events:?}");
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TurnEvent::Token(_))),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn a_stop_before_the_server_accepts_the_prompt_reports_no_prompt_sent() {
        let store = store();
        let server = mock_completions(
            ResponseTemplate::new(200)
                .set_body_string(sse_body(&["late"]))
                .set_delay(Duration::from_secs(60)),
        )
        .await;
        let stop = StopHandle::default();
        let mut running = start(
            &context(&store, &api_url(&server)),
            &store.session_id,
            say("Hello"),
            stop.clone(),
        );
        request_received(&server).await;

        stop.stop();

        assert_shown(
            &raw_events(&mut running).await,
            &[
                TurnEvent::Posted,
                TurnEvent::Ended(TurnEnd::Stopped { node_id: None }),
            ],
        );
    }

    #[tokio::test]
    async fn a_stop_while_the_prompt_is_counted_ends_the_turn_at_once() {
        let store = store();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
            .mount(&server)
            .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.token_counter = TokenCounter::new_with_backend(TokenizerBackend::Server(
            ServerTokenizer::new(ctx.client.clone(), ServerTokenizeFlavor::LlamaCpp),
        ));
        let stop = StopHandle::default();
        let mut running = start(&ctx, &store.session_id, say("Hello"), stop.clone());
        request_received(&server).await;

        stop.stop();

        let stopped = tokio::time::timeout(Duration::from_secs(1), raw_events(&mut running)).await;
        assert_shown(
            stopped.expect("the turn does not wait for the tokenizer"),
            [
                TurnEvent::Posted,
                TurnEvent::Ended(TurnEnd::Stopped { node_id: None }),
            ],
        );
    }

    #[tokio::test]
    async fn a_request_the_server_refuses_reports_no_prompt_sent() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(503).set_body_string("loading model")).await;

        let mut running = start(
            &context(&store, &api_url(&server)),
            &store.session_id,
            say("Hello"),
            StopHandle::default(),
        );
        let events = raw_events(&mut running).await;

        assert!(
            matches!(
                events.as_slice(),
                [
                    TurnEvent::Posted,
                    TurnEvent::Ended(TurnEnd::Failed { node_id: None, .. })
                ]
            ),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn stopping_before_any_text_stores_no_reply() {
        let store = store();
        let (url, _closed) = stalled_stream(&[]).await;
        let stop = StopHandle::default();
        let mut running = start(
            &context(&store, &url),
            &store.session_id,
            say("Anyone there?"),
            stop.clone(),
        );

        stop.stop();

        assert_shown(
            next_event(&mut running).await,
            Some(TurnEvent::Ended(TurnEnd::Stopped { node_id: None })),
        );
        assert_eq!(
            contents(&stored(&store)),
            [(Role::User, "Anyone there?".to_owned())]
        );
    }

    #[tokio::test]
    async fn a_reply_that_breaks_off_is_stored_unless_nothing_readable_arrived() {
        for (reasoning, arrived, kept) in [
            (None, "partial", Some("partial")),
            (Some(deepseek()), "plan", Some("<think>\nplan")),
            (None, " \n", None),
        ] {
            let store = store();
            let body = format!(
                "{}data: {{\"error\":{{\"message\":\"model failed\"}}}}\n\n",
                sse_line(arrived)
            );
            let server = mock_completions(ResponseTemplate::new(200).set_body_string(body)).await;
            let mut ctx = context(&store, &api_url(&server));
            ctx.reasoning_preset = reasoning;
            let mut running = start(&ctx, &store.session_id, say("Hello"), StopHandle::default());

            let events = all_events(&mut running).await;

            let Some(TurnEvent::Ended(TurnEnd::Failed { failure, node_id })) = events.last() else {
                panic!("the failure is reported: {events:?}");
            };
            let words = failure.words(FrontEnd::Admc);
            assert!(words.contains("model failed"), "{words}");
            let session = stored(&store);
            let mut expected = vec![(Role::User, "Hello".to_owned())];
            expected.extend(kept.map(|text| (Role::Assistant, text.to_owned())));
            assert_eq!(contents(&session), expected);
            assert_eq!(node_id.is_some(), kept.is_some());
            assert_eq!(session.tree.head(), node_id.or(Some(0)));
        }
    }

    #[tokio::test]
    async fn a_reply_that_breaks_off_and_cannot_be_stored_comes_back_with_both_reasons() {
        let mut store = store();
        let server = mock_completions(ResponseTemplate::new(200).set_body_string(concat!(
            "data: {\"choices\":[{\"text\":\"partial\"}]}\n\n",
            "data: {\"error\":{\"message\":\"model failed\"}}\n\n",
        )))
        .await;
        store
            .reader
            .execute_batch(FAIL_REPLIES)
            .expect("the failure is injected");
        let ctx = context(&store, &api_url(&server));
        let mut running = start(&ctx, &store.session_id, say("Hello"), StopHandle::default());

        let mut events = all_events(&mut running).await;

        let Some(TurnEvent::Ended(TurnEnd::StorageFailed {
            error,
            request,
            reply,
        })) = events.pop()
        else {
            panic!("the reply is not stored: {events:?}");
        };
        let message = error.described(request.as_deref(), FrontEnd::Admc);
        assert!(message.contains("injected reply failure"), "{message}");
        assert!(message.contains("model failed"), "{message}");
        store
            .reader
            .execute_batch("DROP TRIGGER fail_replies;")
            .expect("the failure is removed");
        store_unsaved_reply(&mut store.reader, &reply).expect("the reply is stored");
        assert_eq!(
            contents(&stored(&store))[1],
            (Role::Assistant, "partial".to_owned())
        );
    }

    #[tokio::test]
    async fn a_request_the_server_refuses_keeps_the_message_and_stores_no_reply() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(500).set_body_string("model exploded")).await;
        let mut running = start(
            &context(&store, &api_url(&server)),
            &store.session_id,
            say("Hello"),
            StopHandle::default(),
        );

        let events = all_events(&mut running).await;

        let [
            TurnEvent::Ended(TurnEnd::Failed {
                failure,
                node_id: None,
            }),
        ] = events.as_slice()
        else {
            panic!("unexpected events: {events:?}");
        };
        let words = failure.words(FrontEnd::Admc);
        assert!(words.contains("model exploded"), "{words}");
        let session = stored(&store);
        assert_eq!(contents(&session), [(Role::User, "Hello".to_owned())]);
        assert_eq!(session.tree.head(), Some(0));
    }

    #[tokio::test]
    async fn retrying_a_failed_reply_adds_one_reply_and_no_second_user_message() {
        let store = store();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("not ready"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(&["Now", " ready"])))
            .mount(&server)
            .await;
        let ctx = context(&store, &api_url(&server));
        let mut failed = start(
            &ctx,
            &store.session_id,
            say("Are you there?"),
            StopHandle::default(),
        );
        assert!(matches!(
            all_events(&mut failed).await.as_slice(),
            [TurnEvent::Ended(TurnEnd::Failed { node_id: None, .. })]
        ));

        let mut retried = start(&ctx, &store.session_id, ANSWER, StopHandle::default());
        let events = all_events(&mut retried).await;

        assert!(
            matches!(events.last(), Some(TurnEvent::Ended(TurnEnd::HandedBack))),
            "{events:?}"
        );
        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Are you there?".to_owned()),
                (Role::Assistant, "Now ready".to_owned())
            ]
        );
        assert_eq!(session.tree.head(), Some(1));
    }

    #[tokio::test]
    async fn an_empty_completion_leaves_the_user_message_available_to_retry() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&[]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut running = start(&ctx, &store.session_id, say("Hello"), StopHandle::default());

        assert_shown(
            &all_events(&mut running).await,
            &[TurnEvent::Ended(TurnEnd::EmptyReply)],
        );
        let session = stored(&store);
        assert_eq!(session.tree.head(), Some(0));
        assert_eq!(contents(&session), [(Role::User, "Hello".to_owned())]);
    }

    #[tokio::test]
    async fn an_empty_continuation_leaves_the_original_reply_at_the_head() {
        let mut store = store();
        seed(
            &mut store,
            vec![Message::new(Role::Assistant, "Welcome.".to_owned())],
        );
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&[]))).await;
        let ctx = context(&store, &api_url(&server));

        let mut running = start(
            &ctx,
            &store.session_id,
            Ask::Continue,
            StopHandle::default(),
        );

        assert_shown(
            &all_events(&mut running).await,
            &[TurnEvent::Ended(TurnEnd::EmptyReply)],
        );
        let session = stored(&store);
        assert_eq!(session.tree.head(), Some(0));
        assert_eq!(
            contents(&session),
            [(Role::Assistant, "Welcome.".to_owned())]
        );
    }

    #[tokio::test]
    async fn continuing_a_reply_sends_an_open_assistant_turn_and_stores_a_sibling() {
        let mut store = store();
        seed(
            &mut store,
            vec![
                Message::new(Role::User, "Tell a story".to_owned()),
                Message::new(Role::Assistant, "Once upon".to_owned()),
            ],
        );
        let before = stored(&store);
        let original = before.tree.node(before.tree.head().unwrap()).unwrap();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&[" a time"])))
                .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.instruct_preset.output_suffix = "</reply>".to_owned();
        ctx.reasoning_preset = Some(deepseek());

        let mut running = start(
            &ctx,
            &store.session_id,
            Ask::Continue,
            StopHandle::default(),
        );
        let events = all_events(&mut running).await;

        let [
            TurnEvent::Token(fragment),
            TurnEvent::ReplyStored { node_id },
            TurnEvent::Ended(TurnEnd::HandedBack),
        ] = events.as_slice()
        else {
            panic!("unexpected continuation events: {events:?}");
        };
        assert_eq!(fragment, " a time");
        let after = stored(&store);
        assert_eq!(
            after.tree.node(original.id).unwrap().message,
            original.message
        );
        let extended = after.tree.node(*node_id).unwrap();
        assert_eq!(extended.parent, original.parent);
        assert_eq!(extended.message.content, "Once upon a time");
        assert_eq!(after.tree.siblings_of(*node_id), [original.id, *node_id]);
        assert_eq!(after.tree.head(), Some(*node_id));

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        let prompt = body["prompt"].as_str().unwrap();
        assert!(prompt.ends_with("Once upon"), "{prompt}");
        assert!(!prompt.ends_with("</reply>"), "{prompt}");
    }

    #[tokio::test]
    async fn retry_needs_a_branch_that_ends_with_a_user_message() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["Hi"]))).await;
        let ctx = context(&store, &api_url(&server));
        assert!(matches!(
            refusal(&ctx, &store.session_id, ANSWER).await,
            ChatError::NothingToRetry
        ));
        let mut answered = start(&ctx, &store.session_id, say("Hello"), StopHandle::default());
        all_events(&mut answered).await;

        assert!(matches!(
            refusal(&ctx, &store.session_id, ANSWER).await,
            ChatError::NothingToRetry
        ));
        assert!(matches!(
            refusal(&ctx, "no-such-session", ANSWER).await,
            ChatError::SessionNotFound { .. }
        ));
        assert_eq!(stored(&store).tree.node_count(), 2);
    }

    const LOCK_HOLD: Duration = Duration::from_millis(1500);

    /// Takes the write lock of the database at `path` from another connection, as a second
    /// window or an `admc` writing at the same time would, and holds it for [`LOCK_HOLD`].
    /// Returns once the lock is held.
    fn hold_write_lock(path: &Path) -> std::thread::JoinHandle<()> {
        let path = path.to_owned();
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let other = Database::open(&path, None).expect("second connection opens");
            other
                .execute_batch("BEGIN IMMEDIATE")
                .expect("the write lock is taken");
            held_tx.send(()).expect("the test waits for the lock");
            std::thread::sleep(LOCK_HOLD);
            other
                .execute_batch("COMMIT")
                .expect("the write lock is released");
        });
        held_rx.recv().expect("the lock holder starts");
        holder
    }

    #[tokio::test]
    async fn a_message_sent_while_another_connection_writes_waits_for_it_and_is_stored_once() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["Hi"]))).await;
        let holder = hold_write_lock(&store.path);

        let mut running = start(
            &context(&store, &api_url(&server)),
            &store.session_id,
            say("Hello"),
            StopHandle::default(),
        );
        all_events(&mut running).await;
        holder.join().expect("the lock holder ends");

        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "Hi".to_owned())
            ]
        );
    }

    #[tokio::test]
    async fn a_retried_reply_stored_while_another_connection_writes_waits_for_it() {
        let store = store();
        let failing =
            mock_completions(ResponseTemplate::new(500).set_body_string("not ready")).await;
        let mut failed = start(
            &context(&store, &api_url(&failing)),
            &store.session_id,
            say("Hello"),
            StopHandle::default(),
        );
        all_events(&mut failed).await;
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["Done"]))).await;
        let holder = hold_write_lock(&store.path);

        let mut retried = start(
            &context(&store, &api_url(&server)),
            &store.session_id,
            ANSWER,
            StopHandle::default(),
        );
        let events = all_events(&mut retried).await;
        holder.join().expect("the lock holder ends");

        assert!(
            matches!(events.last(), Some(TurnEvent::Ended(TurnEnd::HandedBack))),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "Done".to_owned())
            ]
        );
    }

    /// Refuses to store a reply, and nothing else.
    pub(crate) const FAIL_REPLIES: &str = "CREATE TRIGGER fail_replies BEFORE INSERT ON messages WHEN NEW.role = 'assistant' \
         BEGIN SELECT RAISE(ABORT, 'injected reply failure'); END;";

    pub(crate) const FAIL_HEAD_UPDATES: &str = "CREATE TRIGGER fail_head_updates BEFORE UPDATE OF head_id ON sessions \
         BEGIN SELECT RAISE(ABORT, 'injected head failure'); END;";

    #[tokio::test]
    async fn a_reply_that_cannot_be_stored_leaves_the_session_untouched_so_retry_adds_one_reply() {
        let store = store();
        let (stalled_url, _closed) = stalled_stream(&["partial"]).await;
        let stop = StopHandle::default();
        let mut running = start(
            &context(&store, &stalled_url),
            &store.session_id,
            say("Hello"),
            stop.clone(),
        );
        assert_shown(
            next_event(&mut running).await,
            Some(TurnEvent::Token("partial".to_owned())),
        );
        store
            .reader
            .execute_batch(FAIL_HEAD_UPDATES)
            .expect("the failure is injected");

        stop.stop();
        let terminal = next_event(&mut running).await;

        assert!(
            matches!(
                terminal,
                Some(TurnEvent::Ended(TurnEnd::StorageFailed { .. }))
            ),
            "{terminal:?}"
        );
        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [(Role::User, "Hello".to_owned())],
            "no node is left behind by the failed write"
        );
        assert_eq!(session.tree.head(), Some(0));
        store
            .reader
            .execute_batch("DROP TRIGGER fail_head_updates;")
            .expect("the failure is removed");

        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["Done"]))).await;
        let mut retried = start(
            &context(&store, &api_url(&server)),
            &store.session_id,
            ANSWER,
            StopHandle::default(),
        );
        let events = all_events(&mut retried).await;

        assert!(
            matches!(events.last(), Some(TurnEvent::Ended(TurnEnd::HandedBack))),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store)),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "Done".to_owned())
            ]
        );
    }

    #[tokio::test]
    async fn a_reply_that_could_not_be_stored_is_stored_as_it_arrived_once_storage_works() {
        let mut store = store();
        let (stalled_url, _closed) = stalled_stream(&["partial"]).await;
        let stop = StopHandle::default();
        let ctx = context(&store, &stalled_url);
        let mut running = start(&ctx, &store.session_id, say("Hello"), stop.clone());
        assert_shown(
            next_event(&mut running).await,
            Some(TurnEvent::Token("partial".to_owned())),
        );
        store
            .reader
            .execute_batch(FAIL_HEAD_UPDATES)
            .expect("the failure is injected");
        stop.stop();
        let Some(TurnEvent::Ended(TurnEnd::StorageFailed { reply, .. })) =
            next_event(&mut running).await
        else {
            panic!("the reply is not stored");
        };
        store
            .reader
            .execute_batch("DROP TRIGGER fail_head_updates;")
            .expect("the failure is removed");

        let node_id = store_unsaved_reply(&mut store.reader, &reply).expect("the reply is stored");

        let session = stored(&store);
        assert_eq!(
            contents(&session),
            [
                (Role::User, "Hello".to_owned()),
                (Role::Assistant, "partial".to_owned())
            ]
        );
        assert_eq!(session.tree.head(), Some(node_id));
        assert_eq!(
            session.tree.node(node_id).and_then(|node| node.parent),
            Some(0)
        );
    }

    #[tokio::test]
    async fn a_reply_is_split_into_reasoning_and_answer() {
        let store = store();
        let server = mock_completions(
            ResponseTemplate::new(200)
                .set_body_string(sse_body(&["plan A", "\n</thi", "nk>", "Answer"])),
        )
        .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.reasoning_preset = Some(deepseek());
        let mut running = start(&ctx, &store.session_id, say("Why?"), StopHandle::default());

        let events = all_events(&mut running).await;

        assert!(
            matches!(
                events.as_slice(),
                [
                    TurnEvent::ReasoningToken(plan),
                    TurnEvent::ReasoningToken(newline),
                    TurnEvent::ReasoningFinished { .. },
                    TurnEvent::Token(answer),
                    TurnEvent::ReplyStored { .. },
                    TurnEvent::Ended(TurnEnd::HandedBack),
                ] if plan == "plan A" && newline == "\n" && answer == "Answer"
            ),
            "{events:?}"
        );
        assert_eq!(
            contents(&stored(&store))[1],
            (
                Role::Assistant,
                "<think>\nplan A\n</think>Answer".to_owned()
            )
        );
    }

    #[tokio::test]
    async fn a_stream_drops_only_one_line_break_after_an_echoed_reasoning_prefix() {
        let store = store();
        let server = mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&[
            "<thi",
            "nk>\r",
            "\n\n  plan",
            "</think>",
            "Answer",
        ])))
        .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.reasoning_preset = Some(deepseek());
        let mut running = start(&ctx, &store.session_id, say("Why?"), StopHandle::default());

        let events = all_events(&mut running).await;

        assert!(
            matches!(
                events.as_slice(),
                [
                    TurnEvent::ReasoningToken(plan),
                    TurnEvent::ReasoningFinished { .. },
                    TurnEvent::Token(answer),
                    TurnEvent::ReplyStored { .. },
                    TurnEvent::Ended(TurnEnd::HandedBack),
                ] if plan == "\n  plan" && answer == "Answer"
            ),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn blank_messages_and_unknown_sessions_are_refused_before_any_request() {
        let store = store();
        let server =
            mock_completions(ResponseTemplate::new(200).set_body_string(sse_body(&["x"]))).await;
        let ctx = context(&store, &api_url(&server));

        let blank = refusal(&ctx, &store.session_id, say("  \n ")).await;
        let unknown = refusal(&ctx, "no-such-session", say("Hello")).await;

        assert!(matches!(blank, ChatError::EmptyMessage));
        assert!(matches!(
            unknown,
            ChatError::SessionNotFound { id } if id == "no-such-session"
        ));
        assert!(
            server
                .received_requests()
                .await
                .expect("requests are recorded")
                .is_empty()
        );
        assert_eq!(stored(&store).tree.node_count(), 0);
    }

    async fn tokens_of_next_prompt(ctx: &ChatContext, session_id: &str, draft: &str) -> usize {
        read_prompt(ctx, &turn(session_id, say(draft)))
            .expect("the next prompt is read")
            .token_count(TokenizerState::Answering, 0)
            .await
            .count
    }

    fn estimate(prompt: &str) -> usize {
        HeuristicTokenizer::standard().count(prompt, 1)
    }

    /// Six messages the character estimate puts near 180 tokens each.
    fn padded_history() -> Vec<Message> {
        let padding = "x".repeat(600);
        (0..6)
            .map(|i| {
                let role = if i % 2 == 0 {
                    Role::User
                } else {
                    Role::Assistant
                };
                Message::new(role, format!("message {i} {padding}"))
            })
            .collect()
    }

    #[tokio::test]
    async fn the_next_prompt_shows_and_counts_exactly_what_sending_the_draft_sends() {
        for context_limit in [8192, 500] {
            let mut store = store();
            seed(&mut store, padded_history());
            let mut ctx = context(&store, "http://127.0.0.1:9/v1");
            ctx.context_limit = context_limit;

            let preview =
                read_prompt(&ctx, &turn(&store.session_id, say("the newest question"))).unwrap();
            let counted = preview.token_count(TokenizerState::Answering, 0).await;
            let nodes_after_counting = stored(&store).tree.node_count();
            let sent = prompt_sent(&store, &store.session_id, "the newest question", |ctx| {
                ctx.context_limit = context_limit;
                ctx.summarization.enabled = false;
            })
            .await;

            assert_eq!(preview.segments(counted.dropped).to_string(), sent);
            assert_eq!(
                counted.count,
                estimate(&sent),
                "limit {context_limit}: {sent}"
            );
            assert_eq!(nodes_after_counting, 6, "counting stores nothing");
        }
    }

    #[tokio::test]
    async fn without_a_draft_the_next_prompt_is_the_stored_history() {
        let mut store = store();
        let ctx = context(&store, "http://127.0.0.1:9/v1");
        let empty = tokens_of_next_prompt(&ctx, &store.session_id, "").await;
        seed(&mut store, padded_history());
        let history = tokens_of_next_prompt(&ctx, &store.session_id, "").await;
        let blank = tokens_of_next_prompt(&ctx, &store.session_id, " \n ").await;
        let drafted = tokens_of_next_prompt(&ctx, &store.session_id, "and more").await;

        assert!(history > empty + 6 * 180, "{history} against {empty}");
        assert!(drafted > history, "{drafted} against {history}");
        assert_eq!(blank, history, "a blank draft cannot be sent");
    }

    #[tokio::test]
    async fn a_tokenizer_that_stops_answering_is_replaced_by_the_estimate_and_not_asked_again() {
        let mut store = store();
        seed(&mut store, padded_history());
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let mut ctx = context(&store, &api_url(&server));
        ctx.token_counter = TokenCounter::new_with_backend(TokenizerBackend::Server(
            ServerTokenizer::new(ctx.client.clone(), ServerTokenizeFlavor::LlamaCpp),
        ));
        // Sending trims nothing when the prompt cannot be counted.
        ctx.context_limit = 300;
        let whole = load_turn_prompt(
            &ctx,
            &store.reader,
            &turn(&store.session_id, ANSWER),
            &stored(&store),
            None,
        )
        .expect("the prompt loads")
        .render(0)
        .text;

        let prompt =
            read_prompt(&ctx, &turn(&store.session_id, say(""))).expect("the next prompt is read");
        let first = prompt.token_count(TokenizerState::Answering, 0).await;
        let second = prompt.token_count(first.state, first.dropped).await;

        let expected = PromptTokens {
            count: estimate(&whole),
            state: TokenizerState::Failed,
            dropped: 0,
        };
        assert_eq!(first, expected);
        assert_eq!(second, expected);
        let requests = server
            .received_requests()
            .await
            .expect("requests are recorded");
        assert_eq!(requests.len(), 1, "the failed tokenizer is left alone");
    }

    #[test]
    fn the_desktop_sends_a_token_naming_an_attachment_as_its_basename_only_while_enabled() {
        let mut store = store();
        seed(
            &mut store,
            vec![
                Message::new(
                    Role::System,
                    adamantine_core::files::build_snapshot_body("notes.md", "the notes"),
                ),
                Message::new(Role::User, "read @notes.md".to_owned()),
            ],
        );
        let enabled = context(&store, "http://127.0.0.1:9/v1");
        let disabled = ChatContext {
            files: FilesConfig {
                enabled: false,
                ..FilesConfig::default()
            },
            ..enabled.clone()
        };
        let sent = |ctx: &ChatContext| {
            read_prompt(ctx, &turn(&store.session_id, say("")))
                .expect("the next prompt is read")
                .prompt
                .render(0)
                .text
        };

        assert!(sent(&enabled).contains("read [notes.md]"));
        assert!(sent(&disabled).contains("read @notes.md"));
    }

    #[tokio::test]
    async fn the_next_prompt_of_an_unknown_session_is_refused() {
        let store = store();
        let ctx = context(&store, "http://127.0.0.1:9/v1");

        let refused = read_prompt(&ctx, &turn("no-such-session", say("")));

        assert!(matches!(
            refused,
            Err(ChatError::SessionNotFound { id }) if id == "no-such-session"
        ));
    }

    fn push_all(stream: &mut ReplyStream, fragments: &[&str]) -> Vec<TurnEvent> {
        let now = Instant::now();
        fragments.iter().flat_map(|f| stream.push(f, now)).collect()
    }

    #[test]
    fn a_server_context_report_under_1024_tokens_is_ignored() {
        assert_eq!(context_limit(8192, Some(1023)), 8192);
        assert_eq!(context_limit(8192, Some(1024)), 1024);
        assert_eq!(context_limit(8192, Some(16_384)), 8192);
        assert_eq!(context_limit(8192, None), 8192);
    }

    #[test]
    fn the_thinking_is_timed_from_the_first_fragment_to_the_closing_marker() {
        let mut stream = ReplyStream::new(Some(deepseek()));
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);

        stream.push("idea", start);
        stream.push(" more", after(5));
        assert_eq!(stream.thought_seconds(), None, "still thinking");
        stream.push("\n</think>reply", after(12));
        stream.push(" and more", after(30));

        assert_eq!(stream.thought_seconds(), Some(12));
    }

    #[test]
    fn a_reply_without_a_reasoning_preset_has_no_thinking_time() {
        let mut stream = ReplyStream::new(None);
        let start = Instant::now();

        stream.push("<think>a", start);
        stream.push("</think>b", start + Duration::from_secs(3));

        assert_eq!(stream.thought_seconds(), None);
    }

    #[test]
    fn without_a_reasoning_preset_every_fragment_is_reply_text() {
        let mut stream = ReplyStream::new(None);

        let events = push_all(&mut stream, &["<think>", "a"]);

        assert_shown(
            &events,
            &[
                TurnEvent::Token("<think>".to_owned()),
                TurnEvent::Token("a".to_owned()),
            ],
        );
        assert_eq!(stream.stored_content(), "<think>a");
    }

    #[test]
    fn a_closing_marker_split_across_fragments_is_never_shown_as_reasoning() {
        let mut stream = ReplyStream::new(Some(deepseek()));

        let events = push_all(&mut stream, &["idea\n</th", "ink>reply"]);

        assert_shown(
            &events,
            &[
                TurnEvent::ReasoningToken("idea\n".to_owned()),
                TurnEvent::ReasoningFinished { seconds: None },
                TurnEvent::Token("reply".to_owned()),
            ],
        );
    }

    #[test]
    fn a_model_that_echoes_the_opener_is_not_shown_it_twice() {
        let mut stream = ReplyStream::new(Some(deepseek()));

        let events = push_all(&mut stream, &["<thi", "nk>\nidea"]);

        assert_shown(&events, &[TurnEvent::ReasoningToken("idea".to_owned())]);
        assert_eq!(stream.stored_content(), "<think>\nidea");
    }
}
