//! A single turn whose messages are saved together after a successful reply.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use adamantine_core::author_note::{AuthorNote, DEFAULT_DEPTH};
use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::config::{CliOverrides, Config};
use adamantine_core::context::ContextManager;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::files::{STDIN_NAME, check_message_total, expand_path, file_reference_ranges};
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::persona::PersonaId;
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::sampling::SamplingParams;
use adamantine_core::session::{Message, Role, Session, generate_session_id};
use adamantine_core::system_prompt::built_in_for;
use adamantine_core::text::folded_name;
use adamantine_protocol::ApiError;
use adamantine_protocol::error::user_text;
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, SessionChanges};
use adamantine_storage::error::optional;
use thiserror::Error;

use crate::attachments::{
    Attachment, AttachmentError, AttachmentLimits, read_attachment, read_stdin_attachment,
};
use crate::characters::{
    CharacterImportError, DeletedCast, deleted_cast, import_character, read_character_card,
    start_with_greetings,
};
use crate::chat::group_turn::cast_member;
use crate::chat::turn_chain::{ChainEnd, ChainEvent, ChainStart, UserMessage, start_chain};
use crate::chat::{
    ChatContext, ChatError, StopHandle, TurnOverrides, estimating_token_counter, system_clock,
};
use crate::condensing::{self, CONDENSING_STATUS, Condensed};
use crate::group_cast::{CastError, validate_cast};
use crate::presets::{PresetLibrary, UnknownInstructPreset};
use crate::prompt::{TurnPresets, TurnPrompt, global_worldbook_ids, session_card};
use crate::sessions_store::ChatRole;
use crate::settings::Connection;
use crate::{regex_rules, sampling_presets};
use adamantine_core::system_block::SystemBlockInputs;

/// Whether a turn is stored, and as which session.
pub enum SaveMode {
    /// The run has no database of its own, so the turn is not stored.
    None,
    /// The turn is stored in the session with this id.
    Database { id: String },
    /// The turn is not stored, because the database is encrypted and no passkey was given.
    PendingPasskey { id: String },
}

impl SaveMode {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Database { id } | Self::PendingPasskey { id } => Some(id),
        }
    }

    fn set_id(&mut self, new_id: String) {
        match self {
            Self::None => {}
            Self::Database { id } | Self::PendingPasskey { id } => *id = new_id,
        }
    }
}

pub struct OneShotRequest<'a> {
    pub text: String,
    /// Bytes piped to stdin. While attachments are enabled they are attached as `stdin`, ahead
    /// of the files the message names, and the message gains a trailing `@stdin`.
    pub stdin: Option<Vec<u8>>,
    pub working_dir: &'a Path,
    pub config: &'a Config,
    pub connection: &'a Connection,
    pub overrides: CliOverrides,
    pub presets: &'a PresetLibrary,
    /// The sampling defaults read without opening a writable session database.
    pub sessionless_sampling: Option<SamplingParams>,
    /// The regex rules read without opening a writable session database, applied when the turn
    /// has no database of its own. Empty when none could be read: the config's rules never
    /// apply.
    pub sessionless_rules: Vec<RegexRule>,
    pub continue_session: Option<&'a str>,
    /// The cast member, by name in any case, who gives the reply: a forced turn, which only a
    /// group has. `None` runs a group's turn chain, or sends a solo turn.
    pub speaker: Option<&'a str>,
    pub save_mode: SaveMode,
    /// The key `db` was opened with, which condensing opens its own connection with.
    pub database_key: Option<&'a DerivedKey>,
}

#[derive(Debug, Error)]
pub enum OneShotError {
    #[error("a message cannot be empty")]
    EmptyMessage,
    #[error("The model returned an empty reply")]
    EmptyReply,
    #[error("The prompt receive rules removed the whole reply")]
    ReplyRemovedByRules,
    /// The reply is already written out, but storing it with its question failed, such as when
    /// the chat gained a message or was deleted while the reply arrived.
    #[error("the reply above and its question were not saved in session {id}")]
    ReplyNotSaved {
        id: String,
        #[source]
        source: DbError,
    },
    #[error(
        "cannot continue session {id} without opening its database; supply a passkey or use \
         --no-encrypt for a plaintext directory"
    )]
    ContinueWithoutDatabase { id: String },
    #[error("character not found: {name}")]
    CharacterNotFound { name: String },
    /// The continued session's every character is a deleted character, and the run names no
    /// other.
    #[error(
        "{}; pass another card with -c/--character and -p/--persona to continue it as a new \
         session",
        .0.deletion()
    )]
    CharacterDeleted(DeletedCast),
    /// The run's `-c` or `-p` names a role other than the one the continued session has.
    #[error(
        "session {id} keeps its {role}, {kept}: a chat's character and persona are chosen when it \
         is created, so {requested} cannot replace it; leave out -c/--character and \
         -p/--persona, name the same one, or start a new session"
    )]
    RoleLocked {
        id: String,
        role: ChatRole,
        kept: String,
        requested: String,
    },
    #[error("persona not found: {name}")]
    PersonaNotFound { name: String },
    /// A speaker was named for a chat that is not a group.
    #[error(
        "only a group chat has a cast to choose a speaker from, so {name:?} cannot be asked to \
         reply in a chat with one character or none"
    )]
    SpeakerOutsideGroup { name: String },
    /// A speaker was named whom the group's cast does not hold.
    #[error("{name:?} is not in this group's cast: {cast}")]
    SpeakerNotInCast { name: String, cast: String },
    #[error(
        "cannot use persona {name:?} without opening its database; supply a passkey or use \
         --no-encrypt for a plaintext directory"
    )]
    PersonaWithoutDatabase { name: String },
    #[error(
        "the config's default_persona {id} names no stored persona; choose another in the config"
    )]
    MissingDefaultPersona { id: PersonaId },
    #[error("could not inspect character path {path}")]
    CharacterPath {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Import(#[from] CharacterImportError),
    /// The run's `-c` names more than one character, and the database they would be a group in
    /// is not open.
    #[error(
        "a group chat is stored in the database; supply a passkey or use --no-encrypt for a \
         plaintext directory"
    )]
    GroupWithoutDatabase,
    #[error(transparent)]
    Cast(#[from] CastError),
    #[error(transparent)]
    Preset(#[from] UnknownInstructPreset),
    #[error(transparent)]
    Attachment(#[from] AttachmentError),
    #[error(transparent)]
    Storage(#[from] DbError),
    #[error("progress could not be written")]
    Diagnostics(#[source] std::io::Error),
    #[error("the reply could not be written")]
    Output(#[source] std::io::Error),
    #[error("completion request to {url} failed")]
    Completion {
        url: String,
        #[source]
        source: ApiError,
    },
    /// The run's `--scenario` would change a continued group's scenario, which only Edit group…
    /// changes.
    #[error(
        "session {id} is a group, whose scenario is changed only with Edit group… in the desktop \
         app; leave out --scenario"
    )]
    ScenarioLocked { id: String },
    #[error(transparent)]
    Chain(#[from] ChatError),
    /// A group reply's request did not complete. What the chain stored before it stays stored.
    #[error(
        "a reply in session {id} failed: the completion request to {url} {}",
        match status {
            Some(status) => format!("returned HTTP {status}: {body_excerpt}"),
            None => format!("failed: {body_excerpt}"),
        }
    )]
    GroupReply {
        id: String,
        url: String,
        status: Option<u16>,
        body_excerpt: String,
    },
    /// A group reply could not be stored.
    #[error("a reply in session {id} could not be stored: {message}")]
    GroupReplyNotStored { id: String, message: String },
    /// A group reply's request completed without reply text. What the chain stored before it
    /// stays stored.
    #[error("the model returned an empty reply in session {id}, so nothing of it is stored")]
    GroupReplyEmpty { id: String },
    /// The prompt receive rules removed the whole of a group reply. What the chain stored before
    /// it stays stored.
    #[error("the prompt receive rules removed the whole of a reply in session {id}")]
    GroupReplyRemovedByRules { id: String },
    /// A group's session, or the turn of the member chosen to reply, could not be read.
    #[error("session {id} could not be read for its next reply: {message}")]
    GroupTurnUnreadable { id: String, message: String },
}

/// Streams the reply into `writer`, returning the session ID if a save mode assigned one.
/// The turn is saved in one transaction. A continued session whose every character is a deleted
/// character is refused with [`OneShotError::CharacterDeleted`] unless the run attaches
/// characters of its own, which then start a new session.
///
/// A continued session keeps the character and persona it was created with. `-c` and `-p` are
/// accepted when they name those (by name, in any case, and they change nothing), and refused
/// with [`OneShotError::RoleLocked`] when they name anything else, or a session that has none.
/// The one exception is the characters of a session whose characters were all deleted. In a solo
/// turn, invalid inputs, a refused attachment, request and writer failures, empty replies, and
/// database errors store none of the turn's messages; a Summary that condensing stored before
/// such a failure stays stored. A group keeps what it stored, as below.
///
/// A continued solo turn adds its messages, its `--scenario` and a first persona to the session as
/// it is stored by then, and writes nothing else of it. When another writer added a message or
/// deleted the session while the reply arrived, the turn fails with [`DbError::MessageIdTaken`]
/// or [`DbError::SessionNotFound`] and that writer's change stays.
///
/// While `[files] enabled` is on, piped stdin and every `@<path>` token in the message are read
/// as attachments, in that order, and stored as file snapshots above the message; the first
/// refusal fails the turn with [`OneShotError::Attachment`].
///
/// In a group the message is posted and the turn chain runs once (see [`start_chain`]), and
/// each finished reply is written as a line of the speaker's name, `: ` and the stored reply. A
/// new group is stored before the chain starts, and what the chain stores stays stored when a
/// later reply fails; the error of a failed reply names the session. In Directed mode no member
/// replies, and a hint goes to `diagnostics`, as it does when no member is eligible. A continued
/// group's scenario is not changed: `--scenario` is refused with
/// [`OneShotError::ScenarioLocked`]. A solo reply is streamed into `writer` as it arrives, then a
/// line break.
///
/// With `request.speaker` the turn is a forced group turn: that cast member replies once, with
/// no action value changed. It is refused with [`OneShotError::SpeakerOutsideGroup`] when the
/// chat is not a group and [`OneShotError::SpeakerNotInCast`] when no member has that name,
/// before anything is stored or sent.
///
/// A continued session is condensed first, as the desktop app does (see [`condensing::plan`]),
/// counting the file snapshots and text this turn adds. Its progress and outcome are written to
/// `diagnostics`, and a condensing that fails is a warning there, after which the turn is sent
/// with the oldest messages left out. Condensing is skipped when `[summarization] enabled` is
/// off, when `overrides.no_summarize` is set, and when the run attaches characters, which saves
/// the turn as a new session.
/// Errors with [`OneShotError::Diagnostics`] when `diagnostics` cannot be written.
pub async fn send_one_shot(
    request: OneShotRequest<'_>,
    db: Option<&mut Database>,
    writer: &mut impl Write,
    diagnostics: &mut impl Write,
) -> Result<SaveMode, OneShotError> {
    let OneShotRequest {
        text,
        stdin,
        working_dir,
        config,
        connection,
        overrides,
        presets,
        sessionless_sampling,
        sessionless_rules,
        continue_session,
        speaker,
        mut save_mode,
        database_key,
    } = request;
    let mut overrides = overrides;
    let stdin = stdin.filter(|_| config.files.enabled);
    let text = match stdin {
        Some(_) => format!("{text} @{STDIN_NAME}"),
        None => text,
    };
    if text.trim().is_empty() {
        return Err(OneShotError::EmptyMessage);
    }
    let mut session = match continue_session {
        Some(id) => db
            .as_deref()
            .ok_or_else(|| OneShotError::ContinueWithoutDatabase { id: id.to_owned() })?
            .load_session(id)?,
        None => Session::default(),
    };
    if overrides.characters.is_empty()
        && let Some(db) = db.as_deref()
        && let Some(cast) = deleted_cast(&session, db)?
    {
        return Err(OneShotError::CharacterDeleted(cast));
    }
    if let (Some(id), Some(db)) = (continue_session, db.as_deref()) {
        keep_continued_roles(id, &session, db, &mut overrides)?;
        if session.is_group() && overrides.scenario.is_some() {
            return Err(OneShotError::ScenarioLocked { id: id.to_owned() });
        }
    }
    let instruct = match overrides.template.as_deref() {
        Some(name) => presets.instruct_named(name)?,
        None => presets.instruct(config),
    };
    let instruct = &instruct.preset;
    let reasoning = &presets.reasoning(config).preset;
    let changes = session_changes(&session, db.as_deref(), config, &overrides)?;
    if let Some(persona) = &changes.persona {
        session.persona = Some(persona.clone());
    }
    if let Some(scenario) = &changes.scenario {
        session.scenario = Some(scenario.clone());
    }
    let mut file_card = None;
    if !overrides.characters.is_empty() {
        file_card = apply_characters(&mut session, db.as_deref(), &overrides)?;
        save_mode.set_id(generate_session_id());
    }
    let speaker = match speaker {
        Some(name) => Some(resolve_speaker(&session, db.as_deref(), name)?),
        None => None,
    };
    let stored_id = continue_session.filter(|id| save_mode.id() == Some(*id));

    let client = connection.build_client();
    let context_limit = config.summarization.context_size;
    let paths = if config.files.enabled {
        named_paths(&text, working_dir)
    } else {
        Vec::new()
    };
    let condensable = continue_session
        .filter(|_| {
            config.summarization.enabled
                && !overrides.no_summarize
                && overrides.characters.is_empty()
        })
        .zip(db.as_deref());
    let counter = if stdin.is_some() || !paths.is_empty() || condensable.is_some() {
        TokenCounter::new(client.clone()).await
    } else {
        estimating_token_counter()
    };
    let limits = AttachmentLimits {
        per_file_bytes: config.files.per_file_bytes,
        context_tokens: context_limit,
    };
    let attachments = read_attachments(
        stdin,
        &paths,
        limits,
        config.files.per_message_bytes,
        &counter,
    )
    .await?;
    let sent = super::sent_messages(&text, &attachments);
    let rules = match db.as_deref() {
        Some(db) => regex_rules::rules(db)?,
        None => sessionless_rules,
    };
    let ctx = db.as_deref().map(|db| ChatContext {
        database_path: db.path().to_owned(),
        database_key: database_key.cloned(),
        client: client.clone(),
        instruct_preset: instruct.clone(),
        reasoning_preset: Some(reasoning.clone()),
        context_preset: presets.context(config).preset.clone(),
        sampling_overrides: overrides.sampling.clone(),
        worldbooks: config.worldbooks.clone(),
        regex: rules.clone(),
        files: config.files.clone(),
        context_limit,
        token_counter: counter.clone(),
        clock: system_clock(),
        summarization: config.summarization.clone(),
        group_chat: config.group_chat.clone(),
    });
    // Deliberately simplified: the trigger counts the session as stored, so this run's in-memory
    // overrides (persona, author's note, scenario, system prompt) are not in the count, and a run
    // that grows the prompt with them can send without condensing first. The upgrade path is to
    // give `condensing::plan` this run's overrides instead of having it read the stored session alone.
    if let (Some((id, db)), Some(ctx)) = (condensable, &ctx)
        && condense_before_send(ctx, id, sent.clone(), speaker.clone(), diagnostics).await?
    {
        session.tree = db.load_session(id)?.tree;
    }
    if session.is_group() {
        let (Some(db), Some(ctx), SaveMode::Database { id }) = (db, ctx, &save_mode) else {
            return Err(OneShotError::GroupWithoutDatabase);
        };
        if stored_id.is_none() {
            db.insert_session(id, &session, None)?;
        }
        let note = overrides.author_note.map(|note| {
            AuthorNote::from_row_parts(
                Some(note),
                overrides.author_note_depth.unwrap_or(DEFAULT_DEPTH),
                overrides.author_note_at_top.unwrap_or_default(),
            )
        });
        let run = GroupRun {
            ctx: &ctx,
            id,
            message: UserMessage {
                text: &text,
                attachments: &attachments,
            },
            speaker,
            overrides: TurnOverrides {
                system_prompt: overrides.system_prompt,
                author_note: note,
            },
        };
        run_group_turns(run, db, writer, diagnostics).await?;
        return Ok(save_mode);
    }
    let sampling = match db.as_deref() {
        Some(db) => sampling_presets::resolve(db, stored_id, &overrides.sampling)?,
        None => sessionless_sampling
            .unwrap_or_default()
            .with_overrides(&overrides.sampling),
    };
    let stored_messages = session.tree.node_count();
    for message in sent {
        session.tree.push(session.tree.head(), message);
    }

    let linked_prompt = match db.as_deref() {
        Some(db) => match stored_id {
            Some(id) => db.session_system_prompt(id)?.content,
            None => {
                db.load_system_prompt(built_in_for(session.character_presence()))?
                    .content
            }
        },
        None => String::new(),
    };
    let global_worldbooks = match db.as_deref() {
        Some(db) => global_worldbook_ids(&config.worldbooks, db)?,
        None => Vec::new(),
    };
    let context = ContextManager::new(context_limit);
    let turn_presets = TurnPresets {
        instruct,
        reasoning: Some(reasoning),
        context: &presets.context(config).preset,
    };
    let card = match db.as_deref() {
        Some(db) => session_card(&session, Some(db))?,
        None => file_card,
    };
    let prompt = TurnPrompt::load(
        &session,
        db.as_deref(),
        &context,
        &global_worldbooks,
        &rules,
        &turn_presets,
        &SystemBlockInputs {
            linked_prompt: &linked_prompt,
            card: card.as_ref(),
            group: None,
            persona: None,
            run_override: overrides.system_prompt.as_deref(),
        },
    )?;
    let mut prompt = prompt.with_files(&config.files);
    if let Some(note) = overrides.author_note {
        prompt = prompt.with_session_note(AuthorNote::from_row_parts(
            Some(note),
            overrides.author_note_depth.unwrap_or(DEFAULT_DEPTH),
            overrides.author_note_at_top.unwrap_or_default(),
        ));
    }

    let fitted = prompt.fitted(&counter, context_limit).await;
    let stops = prompt.stop_sequences();
    let stops: Vec<_> = stops.iter().map(String::as_str).collect();
    let reply = client
        .stream_completion(&fitted.text, &stops, &sampling, writer)
        .await
        .map_err(|source| OneShotError::Completion {
            url: client.shown_completions_url(),
            source,
        })?;
    let received = prompt.received_reply(&reply);
    if reply.trim().is_empty() {
        return Err(OneShotError::EmptyReply);
    }
    if received.trim().is_empty() {
        return Err(OneShotError::ReplyRemovedByRules);
    }
    let reply = Message::new(Role::Assistant, received.into_owned());
    session.tree.push(session.tree.head(), reply);
    if let SaveMode::Database { id } = &save_mode {
        let db = db.ok_or(DbError::DatabaseNotAvailable {
            operation: "saving a session",
        })?;
        let saved = match stored_id {
            Some(id) => db.append_turn(id, &changes, &session.tree.nodes()[stored_messages..]),
            None => db.insert_session(id, &session, None),
        };
        if let Err(source) = saved {
            writeln!(writer).map_err(OneShotError::Output)?;
            return Err(OneShotError::ReplyNotSaved {
                id: id.clone(),
                source,
            });
        }
    }
    writeln!(writer).map_err(OneShotError::Output)?;
    Ok(save_mode)
}

/// A group turn as `admc -m` runs it in the stored group `id`.
struct GroupRun<'a> {
    ctx: &'a ChatContext,
    id: &'a str,
    message: UserMessage<'a>,
    /// The member a forced turn asks for; `None` runs the turn chain.
    speaker: Option<CharacterId>,
    overrides: TurnOverrides,
}

/// Posts `run`'s message and runs its chain or forced turn to its end, writing each finished
/// reply to `writer` as `Name: text` on a line of its own, read from `db`. In Directed mode, and
/// when no member is eligible, a hint goes to `diagnostics`. Errors when the chain cannot start,
/// a reply fails, or `writer` or `diagnostics` cannot be written.
async fn run_group_turns(
    run: GroupRun<'_>,
    db: &Database,
    writer: &mut impl Write,
    diagnostics: &mut impl Write,
) -> Result<(), OneShotError> {
    let start = match run.speaker {
        Some(speaker) => ChainStart::Forced {
            speaker,
            message: Some(run.message),
        },
        None => ChainStart::AfterMessage(run.message),
    };
    let mut chain = start_chain(run.ctx, run.id, start, run.overrides, StopHandle::default())?;
    let mut speaking = String::new();
    let mut replies = 0;
    while let Some(event) = chain.events.recv().await {
        match event {
            ChainEvent::SpeakerStarted { name, .. } => speaking = name,
            ChainEvent::ReplyFinished { node_id } => {
                let session = db.load_session(run.id)?;
                let reply = session
                    .tree
                    .node(node_id)
                    .ok_or_else(|| DbError::MessageNotFound {
                        session_id: run.id.to_owned(),
                        node_id,
                    })?;
                writeln!(writer, "{speaking}: {}", reply.message.content)
                    .map_err(OneShotError::Output)?;
                replies += 1;
            }
            ChainEvent::Reply(_) => {}
            ChainEvent::Ended(end) => return chain_ended(run.id, end, replies, diagnostics),
        }
    }
    Ok(())
}

/// What `admc` makes of a chain in session `id` that ended with `end` after `replies` replies.
fn chain_ended(
    id: &str,
    end: ChainEnd,
    replies: usize,
    diagnostics: &mut impl Write,
) -> Result<(), OneShotError> {
    let hint = match end {
        ChainEnd::HandedBack if replies == 0 => Some(
            "This group is in Directed mode, so no member replies on their own; name one with \
             --speaker.",
        ),
        ChainEnd::NoMemberEligible => Some(
            "No member of this group can reply on their own, since every member is muted; name \
             one with --speaker.",
        ),
        ChainEnd::HandedBack
        | ChainEnd::TurnCap
        | ChainEnd::TimeBudgetSpent
        | ChainEnd::Stopped { .. } => None,
        ChainEnd::StreamError {
            url,
            status,
            body_excerpt,
        } => {
            return Err(OneShotError::GroupReply {
                id: id.to_owned(),
                url,
                status,
                body_excerpt,
            });
        }
        ChainEnd::EmptyReply => return Err(OneShotError::GroupReplyEmpty { id: id.to_owned() }),
        ChainEnd::ReplyRemovedByRules => {
            return Err(OneShotError::GroupReplyRemovedByRules { id: id.to_owned() });
        }
        ChainEnd::Unreadable { message } => {
            return Err(OneShotError::GroupTurnUnreadable {
                id: id.to_owned(),
                message,
            });
        }
        ChainEnd::StorageFailed { message, .. } => {
            return Err(OneShotError::GroupReplyNotStored {
                id: id.to_owned(),
                message,
            });
        }
    };
    if let Some(hint) = hint {
        writeln!(diagnostics, "{hint}").map_err(OneShotError::Diagnostics)?;
    }
    Ok(())
}

/// Condenses stored session `session_id` if sending `sent` after it would cross the trigger,
/// measured as the turn prompt of `speaker` when a group member is asked for,
/// telling `diagnostics` what happens. Whether a Summary was stored. A failure is a warning, not
/// an error, so the send goes on with the oldest messages left out. Errors only when
/// `diagnostics` cannot be written.
async fn condense_before_send(
    ctx: &ChatContext,
    session_id: &str,
    sent: Vec<Message>,
    speaker: Option<CharacterId>,
    diagnostics: &mut impl Write,
) -> Result<bool, OneShotError> {
    let outcome = match condensing::plan(ctx, session_id, None, sent, speaker).await {
        Ok(None) => return Ok(false),
        Ok(Some(plan)) => {
            writeln!(diagnostics, "{CONDENSING_STATUS}").map_err(OneShotError::Diagnostics)?;
            plan.run(ctx, &StopHandle::default()).await
        }
        Err(error) => Err(error),
    };
    match outcome {
        Ok(Condensed::Stored { condensed, .. }) => {
            writeln!(
                diagnostics,
                "Condensed {condensed} messages into a summary."
            )
            .map_err(OneShotError::Diagnostics)?;
            Ok(true)
        }
        Ok(Condensed::NotNeeded | Condensed::Cancelled) => Ok(false),
        Err(error) => {
            writeln!(
                diagnostics,
                "Warning: could not condense the conversation; sending with the oldest messages left out: {}",
                user_text(&error)
            )
            .map_err(OneShotError::Diagnostics)?;
            Ok(false)
        }
    }
}

/// The files the `@<path>` tokens in `text` name, resolved against `working_dir`, in order.
/// `@stdin` names piped stdin rather than a file.
fn named_paths(text: &str, working_dir: &Path) -> Vec<PathBuf> {
    file_reference_ranges(text)
        .into_iter()
        .filter(|reference| reference.path() != STDIN_NAME)
        .map(|reference| expand_path(reference.path(), working_dir))
        .collect()
}

/// `stdin` and the files at `paths` read as attachments, in that order, counted with the server
/// tokenizer of `counter`. Fails at the first file refused, or at the first that takes the
/// attachments' extracted text over `per_message_bytes`.
async fn read_attachments(
    stdin: Option<Vec<u8>>,
    paths: &[PathBuf],
    limits: AttachmentLimits,
    per_message_bytes: usize,
    counter: &TokenCounter,
) -> Result<Vec<Attachment>, AttachmentError> {
    let mut attachments = Vec::new();
    if let Some(bytes) = stdin {
        attachments.push(read_stdin_attachment(bytes, limits, counter).await?);
        check_message_total(total_bytes(&attachments), per_message_bytes)?;
    }
    for path in paths {
        attachments.push(read_attachment(path, limits, counter).await?);
        check_message_total(total_bytes(&attachments), per_message_bytes)?;
    }
    Ok(attachments)
}

fn total_bytes(attachments: &[Attachment]) -> usize {
    attachments.iter().map(Attachment::byte_size).sum()
}

/// Checks the run's `-c` and `-p` against the roles of the continued session `id`. A flag that
/// names the session's own role is dropped from `overrides`, since there is nothing to change,
/// and one that names another is refused. The characters of a session whose characters were all
/// deleted are the exception: new ones start a new session, and so does a persona given with
/// them. Errors with [`OneShotError::PersonaNotFound`] when the persona is not stored.
fn keep_continued_roles(
    id: &str,
    session: &Session,
    db: &Database,
    overrides: &mut CliOverrides,
) -> Result<(), OneShotError> {
    if !overrides.characters.is_empty() && deleted_cast(session, db)?.is_some() {
        return Ok(());
    }
    if !overrides.characters.is_empty() {
        let kept = cast_names(session, db)?;
        let requested = folded_names(&overrides.characters);
        if folded_names(&kept) != requested {
            return Err(OneShotError::RoleLocked {
                id: id.to_owned(),
                role: ChatRole::Character,
                kept: quoted_or_none(&kept),
                requested: quoted_or_none(&overrides.characters),
            });
        }
        overrides.characters.clear();
    }
    if let Some(name) = &overrides.persona {
        let (requested, _) = db
            .find_persona(name)?
            .ok_or_else(|| OneShotError::PersonaNotFound { name: name.clone() })?;
        if session.persona.as_ref() != Some(&requested) {
            let kept = match &session.persona {
                Some(kept) => vec![db.load_persona(kept)?.name],
                None => Vec::new(),
            };
            return Err(OneShotError::RoleLocked {
                id: id.to_owned(),
                role: ChatRole::Persona,
                kept: quoted_or_none(&kept),
                requested: quoted_or_none(std::slice::from_ref(name)),
            });
        }
        overrides.persona = None;
    }
    Ok(())
}

/// The member of the group `session`'s cast named `name`. Errors with
/// [`OneShotError::SpeakerOutsideGroup`] when `session` is not a group, which it never is without
/// a database, and [`OneShotError::SpeakerNotInCast`] when no member is named `name`.
fn resolve_speaker(
    session: &Session,
    db: Option<&Database>,
    name: &str,
) -> Result<CharacterId, OneShotError> {
    let outside = || OneShotError::SpeakerOutsideGroup {
        name: name.to_owned(),
    };
    let db = db.filter(|_| session.is_group()).ok_or_else(outside)?;
    match cast_member(session, db, name)? {
        Some(member) => Ok(member),
        None => Err(OneShotError::SpeakerNotInCast {
            name: name.to_owned(),
            cast: quoted_or_none(&cast_names(session, db)?),
        }),
    }
}

/// The names of the characters of `session`, in attaching order, as stored.
fn cast_names(session: &Session, db: &Database) -> Result<Vec<String>, DbError> {
    let mut attached: Vec<&CharacterId> = session.characters.iter().map(|c| &c.id).collect();
    if attached.is_empty() {
        attached.extend(session.character.as_ref());
    }
    attached
        .into_iter()
        .map(|id| Ok(db.resolve_character(id)?.name))
        .collect()
}

/// `names` compared the way a name flag matches a stored one: ignoring case, and neither order
/// nor repeats.
fn folded_names(names: &[String]) -> BTreeSet<String> {
    names.iter().map(|name| folded_name(name)).collect()
}

fn quoted_or_none(names: &[String]) -> String {
    if names.is_empty() {
        return "none".to_owned();
    }
    let quoted: Vec<String> = names.iter().map(|name| format!("{name:?}")).collect();
    quoted.join(", ")
}

/// What the run changes on `session`: the scenario `overrides` gives, and the persona they name,
/// matched by name in any case, or else the config's default persona when the session has no
/// persona and no messages yet. Without a database no default persona applies, since none could
/// be read. Errors when the named persona is not stored or there is no database to look it up in,
/// and when the default persona is not stored.
fn session_changes(
    session: &Session,
    db: Option<&Database>,
    config: &Config,
    overrides: &CliOverrides,
) -> Result<SessionChanges, OneShotError> {
    let persona = if let Some(name) = &overrides.persona {
        let db = db.ok_or_else(|| OneShotError::PersonaWithoutDatabase { name: name.clone() })?;
        let (id, _) = db
            .find_persona(name)?
            .ok_or_else(|| OneShotError::PersonaNotFound { name: name.clone() })?;
        Some(id)
    } else if let (Some(db), Some(default)) = (db, &config.default_persona)
        && session.persona.is_none()
        && session.tree.head().is_none()
    {
        if optional(db.load_persona(default))?.is_none() {
            return Err(OneShotError::MissingDefaultPersona {
                id: default.clone(),
            });
        }
        Some(default.clone())
    } else {
        None
    };
    Ok(SessionChanges {
        persona,
        scenario: overrides.scenario.clone(),
    })
}

/// Attaches the characters `overrides` names to `session` and returns the card of a single
/// character, whose greetings start the session when it has no messages yet. Two or more make a
/// group, in the speaker mode `overrides` gives, whose cast [`validate_cast`] checks; a group
/// starts with no greetings. Without a database a card can only come from a file, and the
/// returned card is the only place it is kept. Errors with [`OneShotError::GroupWithoutDatabase`]
/// for a group without a database.
fn apply_characters(
    session: &mut Session,
    db: Option<&Database>,
    overrides: &CliOverrides,
) -> Result<Option<CharacterCard>, OneShotError> {
    let mut cards = overrides
        .characters
        .iter()
        .map(|name| resolve_character(name, db))
        .collect::<Result<Vec<_>, _>>()?;
    if cards.len() > 1 {
        let db = db.ok_or(OneShotError::GroupWithoutDatabase)?;
        let members: Vec<CharacterId> = cards.into_iter().map(|(id, _)| id).collect();
        session.characters = validate_cast(db, &members, &overrides.talkativeness)?;
        session.chat_mode = overrides.chat_mode.unwrap_or_default();
        return Ok(None);
    }
    let Some((id, card)) = cards.pop() else {
        return Ok(None);
    };
    session.characters = vec![CharacterAttachment::new(id.clone())];
    session.character = Some(id);
    if session.tree.head().is_none() {
        start_with_greetings(&mut session.tree, &card);
    }
    Ok(Some(card))
}

/// The card `name` gives: the card file at that path, imported when there is a database, or else
/// the live card whose name matches it in any case. Errors with
/// [`OneShotError::CharacterNotFound`] when neither exists.
fn resolve_character(
    name: &str,
    db: Option<&Database>,
) -> Result<(CharacterId, CharacterCard), OneShotError> {
    let path = Path::new(name);
    if path
        .try_exists()
        .map_err(|source| OneShotError::CharacterPath {
            path: name.to_owned(),
            source,
        })?
    {
        return match db {
            Some(db) => Ok(import_character(db, path)?),
            None => {
                let (card, _) = read_character_card(path).map_err(CharacterImportError::from)?;
                // Without a database the card is stored nowhere, so this run alone refers to it,
                // by an id of its own; the chat names it by the card.
                Ok((CharacterId::generate(), card))
            }
        };
    }
    if let Some(db) = db
        && let Some((id, _)) = db.find_character(name)?
    {
        let card = db.load_character(&id)?;
        return Ok((id, card));
    }
    Err(OneShotError::CharacterNotFound {
        name: name.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use adamantine_core::regex_rules::{Scope, Target};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::chat::tests::{api_url, sse_body};
    use crate::settings::{ConnectionFlags, Environment, resolve_connection};

    fn rule(pattern: &str, replacement: &str, scope: Scope, target: Target) -> RegexRule {
        RegexRule {
            name: pattern.to_owned(),
            pattern: pattern.to_owned(),
            replacement: replacement.to_owned(),
            scopes: BTreeSet::from([scope]),
            targets: BTreeSet::from([target]),
            enabled: true,
        }
    }

    async fn replying(tokens: &[&str]) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(tokens)))
            .mount(&server)
            .await;
        server
    }

    async fn prompt_sent(server: &MockServer) -> String {
        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        body["prompt"].as_str().unwrap().to_owned()
    }

    async fn run(
        config: &Config,
        save_mode: SaveMode,
        db: Option<&mut Database>,
        sessionless_rules: Vec<RegexRule>,
    ) -> Result<SaveMode, OneShotError> {
        run_with(
            config,
            save_mode,
            db,
            sessionless_rules,
            CliOverrides::default(),
            None,
        )
        .await
    }

    async fn run_with(
        config: &Config,
        save_mode: SaveMode,
        db: Option<&mut Database>,
        sessionless_rules: Vec<RegexRule>,
        overrides: CliOverrides,
        continue_session: Option<&str>,
    ) -> Result<SaveMode, OneShotError> {
        let working_dir = tempfile::tempdir().unwrap();
        let request = OneShotRequest {
            text: "the secret colour".to_owned(),
            stdin: None,
            working_dir: working_dir.path(),
            config,
            connection: &resolve_connection(
                config,
                &Environment::default(),
                &ConnectionFlags::default(),
            ),
            overrides,
            presets: &PresetLibrary::builtin(),
            sessionless_sampling: None,
            sessionless_rules,
            continue_session,
            speaker: None,
            save_mode,
            database_key: None,
        };
        send_one_shot(request, db, &mut Vec::new(), &mut Vec::new()).await
    }

    #[tokio::test]
    async fn a_one_shot_turn_applies_the_stored_rules_to_the_prompt_and_the_stored_reply() {
        let server = replying(&["the colour", " red"]).await;
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        regex_rules::create(
            &db,
            &rule("secret", "[redacted]", Scope::PromptSend, Target::User),
        )
        .unwrap();
        regex_rules::create(
            &db,
            &rule("colour", "color", Scope::PromptRecv, Target::Assistant),
        )
        .unwrap();
        let config = Config {
            api_url: Some(api_url(&server)),
            ..Config::default()
        };

        let saved = run(
            &config,
            SaveMode::Database {
                id: generate_session_id(),
            },
            Some(&mut db),
            Vec::new(),
        )
        .await
        .unwrap();

        assert!(
            prompt_sent(&server).await.contains("the [redacted] colour"),
            "{}",
            prompt_sent(&server).await
        );
        let session = db.load_session(saved.id().unwrap()).unwrap();
        let reply = session.tree.node(session.tree.head().unwrap()).unwrap();
        assert_eq!(reply.message.content, "the color red");
    }

    #[tokio::test]
    async fn without_a_database_a_one_shot_turn_applies_the_sessionless_rules_and_never_the_configs()
     {
        let server = replying(&["ok"]).await;
        let config = Config {
            api_url: Some(api_url(&server)),
            regex: vec![rule("colour", "color", Scope::PromptSend, Target::User)],
            ..Config::default()
        };

        run(
            &config,
            SaveMode::None,
            None,
            vec![rule(
                "secret",
                "[redacted]",
                Scope::PromptSend,
                Target::User,
            )],
        )
        .await
        .unwrap();

        assert!(
            prompt_sent(&server).await.contains("the [redacted] colour"),
            "{}",
            prompt_sent(&server).await
        );
    }

    /// Runs a one-shot turn that starts a stored chat with the characters named `names`, and
    /// returns the stored session.
    async fn chat_started_with(db: &mut Database, names: &[&str]) -> Session {
        let server = replying(&["ok"]).await;
        let config = Config {
            api_url: Some(api_url(&server)),
            ..Config::default()
        };
        let overrides = CliOverrides {
            characters: names.iter().map(|name| (*name).to_owned()).collect(),
            ..CliOverrides::default()
        };
        let saved = run_with(
            &config,
            SaveMode::Database {
                id: generate_session_id(),
            },
            Some(&mut *db),
            Vec::new(),
            overrides,
            None,
        )
        .await
        .unwrap();
        db.load_session(saved.id().unwrap()).unwrap()
    }

    fn store_card(db: &Database, name: &str, first_message: &str, alternates: &[&str]) {
        db.insert_character(&CharacterCard {
            name: name.to_owned(),
            first_mes: first_message.to_owned(),
            alternate_greetings: alternates.iter().map(|text| (*text).to_owned()).collect(),
            ..CharacterCard::default()
        })
        .unwrap();
    }

    fn contents(session: &Session, ids: &[usize]) -> Vec<String> {
        ids.iter()
            .map(|id| session.tree.node(*id).unwrap().message.content.clone())
            .collect()
    }

    #[tokio::test]
    async fn a_one_shot_chat_with_one_character_starts_from_every_greeting_as_a_first_reply() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        store_card(&db, "Ada", "", &["Hello, {{user}}.", " ", "Welcome back."]);

        let session = chat_started_with(&mut db, &["ada"]).await;

        let path = session.tree.current_branch_ids().to_vec();
        assert_eq!(
            contents(&session, &path),
            ["Hello, {{user}}.", "the secret colour", "ok"]
        );
        assert_eq!(
            contents(&session, &session.tree.siblings_of(path[0])),
            ["Hello, {{user}}.", "Welcome back."]
        );
    }

    #[tokio::test]
    async fn a_one_shot_group_chat_starts_without_greetings() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        store_card(&db, "Ada", "Good day.", &["Hello."]);
        store_card(&db, "Bob", "Hi there.", &[]);

        let session = chat_started_with(&mut db, &["Ada", "Bob"]).await;

        let path = session.tree.current_branch_ids().to_vec();
        let first = session.tree.node(path[0]).unwrap();
        assert_eq!(first.message.content, "the secret colour");
        assert_eq!(session.tree.siblings_of(path[0]), [path[0]]);
        assert!(
            path[1..]
                .iter()
                .all(|id| session.tree.node(*id).unwrap().message.speaker.is_some()),
            "every later message is a member's reply"
        );
    }

    const CONTINUED: &str = "continued";

    /// Continues the stored session [`CONTINUED`] of `db`, with `meanwhile` run on a second
    /// connection, as the desktop app's, between reading the session and storing the reply.
    async fn continue_while(
        db: &mut Database,
        overrides: CliOverrides,
        default_persona: Option<PersonaId>,
        meanwhile: impl Fn(&mut Database) + Send + Sync + 'static,
    ) -> Result<SaveMode, OneShotError> {
        let server = MockServer::start().await;
        let database_path = db.path().to_owned();
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(move |_: &wiremock::Request| {
                meanwhile(&mut Database::open(&database_path, None).unwrap());
                ResponseTemplate::new(200).set_body_string(sse_body(&["red"]))
            })
            .expect(1)
            .mount(&server)
            .await;
        let config = Config {
            api_url: Some(api_url(&server)),
            default_persona,
            ..Config::default()
        };
        let save_mode = SaveMode::Database {
            id: CONTINUED.to_owned(),
        };
        let (db, continued) = (Some(db), Some(CONTINUED));
        run_with(&config, save_mode, db, Vec::new(), overrides, continued).await
    }

    /// Stores [`CONTINUED`]: a chat with Ada whose question has two answers, the first shown.
    fn store_continued(db: &mut Database) {
        store_card(db, "Ada", "", &[]);
        let (ada, _) = db.find_character("Ada").unwrap().unwrap();
        let mut session = Session {
            character: Some(ada.clone()),
            characters: vec![CharacterAttachment::new(ada)],
            ..Session::default()
        };
        let question = session
            .tree
            .push(None, Message::new(Role::User, "Which way?".to_owned()));
        let shown = session.tree.push(
            Some(question),
            Message::new(Role::Assistant, "East.".to_owned()),
        );
        session.tree.push(
            Some(question),
            Message::new(Role::Assistant, "West.".to_owned()),
        );
        session.tree.set_head(Some(shown));
        db.insert_session(CONTINUED, &session, None).unwrap();
    }

    #[tokio::test]
    async fn a_continued_turn_keeps_what_the_app_changed_while_the_reply_arrived() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        store_continued(&mut db);
        store_card(&db, "Bob", "", &[]);
        let (bob, _) = db.find_character("Bob").unwrap().unwrap();
        let book = db
            .insert_worldbook(&adamantine_core::worldinfo::WorldBook {
                name: "Roads".to_owned(),
                entries: Vec::new(),
            })
            .unwrap();
        let note = AuthorNote {
            text: "Be terse.".to_owned(),
            depth: 2,
            at_top: true,
        };
        let (new_note, new_character) = (note.clone(), bob.clone());

        continue_while(&mut db, CliOverrides::default(), None, move |app| {
            let mut other_answer = app
                .load_session(CONTINUED)
                .unwrap()
                .tree
                .node(2)
                .unwrap()
                .clone();
            other_answer.message.content = "West, edited.".to_owned();
            app.upsert_message(CONTINUED, &other_answer).unwrap();
            app.set_session_author_note(CONTINUED, &new_note).unwrap();
            app.set_session_worldbook(CONTINUED, book, true).unwrap();
            app.set_session_character(
                CONTINUED,
                Some(&adamantine_storage::db::CharacterBinding {
                    id: new_character.clone(),
                    name: "Bob".to_owned(),
                }),
            )
            .unwrap();
        })
        .await
        .unwrap();

        let stored = db.load_session(CONTINUED).unwrap();
        assert_eq!(
            contents(&stored, &[0, 1, 2, 3, 4]),
            [
                "Which way?",
                "East.",
                "West, edited.",
                "the secret colour",
                "red"
            ]
        );
        assert_eq!(stored.tree.current_branch_ids(), [0, 1, 3, 4]);
        assert_eq!(stored.author_note, Some(note));
        assert_eq!(stored.worldbooks, [book]);
        let cast: Vec<&CharacterId> = stored.characters.iter().map(|c| &c.id).collect();
        assert_eq!(cast, [&bob]);
        assert_eq!(db.session_name(CONTINUED).unwrap(), "Bob");
    }

    #[tokio::test]
    async fn a_continued_turn_stores_nothing_when_the_app_added_a_message_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        store_continued(&mut db);
        let overrides = CliOverrides {
            scenario: Some("A cave.".to_owned()),
            ..CliOverrides::default()
        };

        let error = continue_while(&mut db, overrides, None, |app| {
            let mut session = app.load_session(CONTINUED).unwrap();
            let id = session
                .tree
                .push(Some(1), Message::new(Role::User, "From the app".to_owned()));
            let added = session.tree.node(id).unwrap().clone();
            app.append_nodes(CONTINUED, &[added]).unwrap();
        })
        .await
        .err();

        let stored = db.load_session(CONTINUED).unwrap();
        assert_eq!(stored.tree.node_count(), 4);
        assert_eq!(contents(&stored, &[3]), ["From the app"]);
        assert_eq!(stored.tree.head(), Some(3));
        assert_eq!(stored.scenario, None);
        assert!(
            matches!(
                error,
                Some(OneShotError::ReplyNotSaved {
                    source: DbError::MessageIdTaken { node_id: 3, .. },
                    ..
                })
            ),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_continued_turn_does_not_bring_back_a_chat_deleted_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        store_continued(&mut db);

        let error = continue_while(&mut db, CliOverrides::default(), None, |app| {
            app.delete_session(CONTINUED).unwrap();
        })
        .await
        .err();

        assert!(!db.session_exists(CONTINUED).unwrap());
        assert!(
            matches!(
                &error,
                Some(OneShotError::ReplyNotSaved { source: DbError::SessionNotFound { id }, .. })
                    if id == CONTINUED
            ),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_continued_turn_stores_the_scenario_and_default_persona_it_ran_with() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        let persona = db
            .insert_persona(&adamantine_core::persona::PersonaFile {
                name: "Trav".to_owned(),
                persona: "A traveler.".to_owned(),
            })
            .unwrap();
        db.insert_session(CONTINUED, &Session::default(), None)
            .unwrap();
        let overrides = CliOverrides {
            scenario: Some("A cave.".to_owned()),
            ..CliOverrides::default()
        };

        continue_while(&mut db, overrides, Some(persona.clone()), |_| ())
            .await
            .unwrap();
        continue_while(&mut db, CliOverrides::default(), None, |_| ())
            .await
            .unwrap();

        let stored = db.load_session(CONTINUED).unwrap();
        assert_eq!(stored.persona, Some(persona));
        assert_eq!(stored.scenario.as_deref(), Some("A cave."));
        assert_eq!(stored.tree.node_count(), 4);
    }
}
