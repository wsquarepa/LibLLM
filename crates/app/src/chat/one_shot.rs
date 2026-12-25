//! One `admc -m`: the session its flags name or start, and the turn it runs there.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use adamantine_core::author_note::{AuthorNote, DEFAULT_DEPTH};
use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::config::{CliOverrides, Config, SummarizationConfig};
use adamantine_core::crypto::DerivedKey;
use adamantine_core::files::{STDIN_NAME, check_message_total, expand_path, file_reference_ranges};
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::persona::PersonaId;
use adamantine_core::session::{NodeId, Session, generate_session_id};
use adamantine_core::text::folded_name;
use adamantine_protocol::error::user_text;
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::optional;
use thiserror::Error;

use crate::attachments::{
    Attachment, AttachmentError, AttachmentLimits, read_attachment, read_stdin_attachment,
};
use crate::characters::{
    CharacterImportError, DeletedCast, deleted_cast, import_character, start_with_greetings,
};
use crate::chat::failure::{FrontEnd, ReplyFailure};
use crate::chat::group_turn::cast_member;
use crate::chat::turn::{Ask, Storing, Turn, TurnEnd, TurnEvent, run_turn};
use crate::chat::{
    ChatContext, ChatError, SessionLane, StopHandle, StoreError, TurnOverrides, context_limit,
    system_clock,
};
use crate::condensing::{CONDENSING_STATUS, CondenseError, Condensed};
use crate::file_summarizer::SummariesInFlight;
use crate::group_cast::{CastError, validate_cast};
use crate::presets::{PresetLibrary, UnknownInstructPreset};
use crate::regex_rules;
use crate::sessions_store::ChatRole;
use crate::settings::Connection;

/// Whether a turn is stored, and as which session.
pub enum SaveMode {
    /// The run has no database of its own, so the turn is not stored.
    None,
    /// The turn is stored in the session with this id.
    Database { id: String },
    /// The turn is not stored, because the database is encrypted and no passkey was given.
    PendingPasskey,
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
    pub continue_session: Option<&'a str>,
    /// The cast member, by name in any case, who gives the reply: a forced turn, which only a
    /// group has. `None` runs a group's turn chain, or sends a solo turn.
    pub speaker: Option<&'a str>,
    pub save_mode: SaveMode,
    /// The key `db` was opened with, which the turn opens its own connections with.
    pub database_key: Option<&'a DerivedKey>,
}

#[derive(Debug, Error)]
pub enum OneShotError {
    #[error("a message cannot be empty")]
    EmptyMessage,
    #[error("The model returned an empty reply")]
    EmptyReply,
    #[error("Your regex rules removed the whole reply")]
    ReplyRemovedByRules,
    /// The reply is already written out, but storing it with its question failed, such as when
    /// the chat was deleted while the reply arrived.
    #[error("the reply above and its question were not saved in session {id}")]
    ReplyNotSaved {
        id: String,
        #[source]
        source: StoreError,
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
        "session {id} keeps its {role}, {kept}: its character and persona are chosen when it is \
         created, so {requested} cannot replace it; leave out -c/--character and \
         -p/--persona, name the same one, or start a new session"
    )]
    RoleLocked {
        id: String,
        role: ChatRole,
        kept: String,
        requested: String,
    },
    #[error(
        "omit -p for session {id}, which keeps deleted persona {name:?} on messages and drops its description from prompts"
    )]
    DeletedPersonaLocked { id: String, name: String },
    #[error("persona not found: {name}")]
    PersonaNotFound { name: String },
    /// A speaker was named for a chat that is not a group.
    #[error(
        "only a group chat has a cast to choose a speaker from, so {name:?} cannot be asked to \
         reply in a session with one character or none"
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
    /// A one-character chat's request did not complete, so none of the turn is stored.
    #[error("{}", .0.described(FrontEnd::Admc))]
    Completion(ReplyFailure),
    /// `flag` would change a `setting` of a continued group, which is fixed at creation.
    #[error(
        "session {id} is a group and keeps the {setting} it was created with. Leave out {flag}"
    )]
    GroupSettingLocked {
        id: String,
        setting: &'static str,
        flag: &'static str,
    },
    #[error(transparent)]
    Chain(#[from] ChatError),
    /// A group reply's request did not complete. What the chain stored before it stays stored,
    /// and so does what arrived of the reply, as node `stored`.
    #[error(
        "a reply in session {id} failed{}: {}",
        if stored.is_some() { ", and what arrived of it is stored" } else { "" },
        failure.described(FrontEnd::Admc)
    )]
    GroupReply {
        id: String,
        /// Boxed to keep the error small.
        failure: Box<ReplyFailure>,
        stored: Option<NodeId>,
    },
    /// A group reply could not be stored.
    #[error("a reply in session {id} could not be stored: {message}")]
    GroupReplyNotStored { id: String, message: String },
    /// A group reply's request completed without reply text. What the chain stored before it
    /// stays stored.
    #[error("the model returned an empty reply in session {id}, so nothing of it is stored")]
    GroupReplyEmpty { id: String },
    /// The rules for replies before saving removed the whole of a group reply. What the chain
    /// stored before it stays stored.
    #[error("your regex rules removed the whole of a reply in session {id}")]
    GroupReplyRemovedByRules { id: String },
    /// A group's session, or the turn of the member chosen to reply, could not be read.
    #[error("session {id} could not be read for its next reply")]
    GroupTurnUnreadable {
        id: String,
        #[source]
        source: ChatError,
    },
}

/// Runs the turn `request` asks for (see [`run_turn`]) and writes its replies to `writer`. Returns
/// the save mode, with the id of the session the turn is stored in. `db` is the open database, or
/// with a save mode that stores nothing, one in memory that holds the sampling preset and regex
/// rules to use.
///
/// A continued session whose every character is a deleted character is refused with
/// [`OneShotError::CharacterDeleted`] unless the run attaches characters of its own, which then
/// start a new session. It keeps the character and persona it was created with: `-c` and `-p` are
/// accepted when they name those (by name, in any case, and they change nothing), and refused with
/// [`OneShotError::RoleLocked`] when they name anything else, or a session that has none. The one
/// exception is the characters of a session whose characters were all deleted. A session that is
/// empty and has no persona takes the config's default one.
///
/// While `[files] enabled` is on, piped stdin and every `@<path>` token in the message are read
/// as attachments, in that order, and stored as file snapshots above the message; the first
/// refusal fails the turn with [`OneShotError::Attachment`].
///
/// The turn of a one-character chat is stored with its reply, all or nothing
/// ([`Storing::WithReply`]): invalid inputs, request and writer failures, empty replies and
/// database errors store none of it, not even the session it starts. Only a Summary that
/// condensing stored before such a failure stays. The reply is written as it arrives, thinking
/// included, then a line break.
///
/// In a group the message is stored first and the turn chain runs once, and each finished reply is
/// written as a line of the speaker's name, `: ` and the stored reply. A new group is stored before
/// the chain starts, and what the chain stores stays stored when a later reply fails; the error of
/// a failed reply names the session. In Directed mode no member replies, and a hint goes to
/// `diagnostics`, as it does when no member is eligible. A continued group keeps its
/// scenario, speaker mode and talkativeness: a flag for one is refused with
/// [`OneShotError::GroupSettingLocked`].
///
/// With `request.speaker` the turn is a forced group turn: that cast member replies once, with
/// no action value changed. It is refused with [`OneShotError::SpeakerOutsideGroup`] when the
/// chat is not a group and [`OneShotError::SpeakerNotInCast`] when no member has that name,
/// before anything is stored or sent.
///
/// What condensing does before the turn is written to `diagnostics`, and one that fails is a
/// warning there. It is skipped when `[summarization] enabled` is off, when
/// `overrides.no_summarize` is set, and when the run attaches characters, which saves the turn as a
/// new session. Errors with [`OneShotError::Diagnostics`] when `diagnostics` cannot be written.
pub async fn send_one_shot(
    request: OneShotRequest<'_>,
    db: &mut Database,
    writer: &mut impl Write,
    diagnostics: &mut impl Write,
) -> Result<SaveMode, OneShotError> {
    let OneShotRequest {
        text,
        stdin,
        working_dir,
        config,
        connection,
        mut overrides,
        presets,
        continue_session,
        speaker,
        mut save_mode,
        database_key,
    } = request;
    let stdin = stdin.filter(|_| config.files.enabled);
    let text = match stdin {
        Some(_) => format!("{text} @{STDIN_NAME}"),
        None => text,
    };
    if text.trim().is_empty() {
        return Err(OneShotError::EmptyMessage);
    }
    let mut session = match (continue_session, &save_mode) {
        (Some(id), SaveMode::Database { .. }) => db.load_session(id)?,
        (Some(id), SaveMode::None | SaveMode::PendingPasskey) => {
            return Err(OneShotError::ContinueWithoutDatabase { id: id.to_owned() });
        }
        (None, _) => Session::default(),
    };
    if overrides.characters.is_empty()
        && let Some(cast) = deleted_cast(&session, db)?
    {
        return Err(OneShotError::CharacterDeleted(cast));
    }
    if let Some(id) = continue_session {
        keep_continued_roles(id, &session, db, &mut overrides)?;
        if session.is_group()
            && overrides.characters.is_empty()
            && let Some((setting, flag)) = group_setting_flag(&overrides)
        {
            return Err(OneShotError::GroupSettingLocked {
                id: id.to_owned(),
                setting,
                flag,
            });
        }
    }
    let instruct = match overrides.template.as_deref() {
        Some(name) => presets.instruct_named(name)?,
        None => presets.instruct(config),
    };
    let persona = new_persona(&session, db, &save_mode, config, &overrides)?;
    let is_new = continue_session.is_none() || !overrides.characters.is_empty();
    if !overrides.characters.is_empty() {
        apply_characters(&mut session, db, &overrides)?;
        if let SaveMode::Database { id } = &mut save_mode {
            *id = generate_session_id();
        }
    }
    let speaker = match speaker {
        Some(name) => Some(resolve_speaker(&session, db, name)?),
        None => None,
    };

    let client = connection.build_client();
    let (token_counter, server_context_size) = tokio::join!(
        TokenCounter::new(client.clone()),
        client.fetch_server_context_size()
    );
    let context_limit = context_limit(config.summarization.context_size, server_context_size);
    let paths = if config.files.enabled {
        named_paths(&text, working_dir)
    } else {
        Vec::new()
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
        &token_counter,
    )
    .await?;
    let condenses =
        config.summarization.enabled && !overrides.no_summarize && overrides.characters.is_empty();
    let ctx = ChatContext {
        database_path: db.path().to_owned(),
        database_key: database_key.cloned(),
        client,
        instruct_preset: instruct.preset.clone(),
        reasoning_preset: Some(presets.reasoning(config).preset.clone()),
        context_preset: presets.context(config).preset.clone(),
        sampling_overrides: overrides.sampling,
        worldbooks: config.worldbooks.clone(),
        regex: regex_rules::rules(db)?,
        files: config.files.clone(),
        context_limit,
        token_counter,
        clock: system_clock(),
        summarization: SummarizationConfig {
            enabled: condenses,
            ..config.summarization.clone()
        },
        group_chat: config.group_chat.clone(),
        file_summaries: SummariesInFlight::default(),
        connection_guard: None,
    };
    let overrides = TurnOverrides {
        system_prompt: overrides.system_prompt,
        author_note: overrides.author_note.map(|note| {
            AuthorNote::from_row_parts(
                Some(note),
                overrides.author_note_depth.unwrap_or(DEFAULT_DEPTH),
            )
        }),
        persona,
        scenario: overrides.scenario,
    };
    let session_id = match &save_mode {
        SaveMode::Database { id } => id.clone(),
        SaveMode::None | SaveMode::PendingPasskey => generate_session_id(),
    };
    let storing = if session.is_group() {
        if is_new {
            overrides.apply(&mut session);
            db.insert_session(&session_id, &session, None)?;
        }
        Storing::MessageFirst
    } else {
        Storing::WithReply {
            new_session: is_new.then(|| Box::new(session)),
        }
    };
    let turn = Turn {
        session_id,
        ask: Ask::Send {
            text,
            attachments,
            speaker,
        },
        overrides,
        storing,
    };
    run_and_write(ctx, turn, db, writer, diagnostics).await?;
    Ok(save_mode)
}

/// Runs `turn` to its end. In a one-character chat what the server sends goes to `writer` as it
/// arrives, then a line break. In a group each reply goes there once it is stored, read from `db`,
/// as `Name: text` on a line of its own. What condensing did goes to `diagnostics`, and so does a
/// hint when a group gives no reply because it is in Directed mode or no member is eligible.
/// Errors when the turn is refused, a reply fails or cannot be stored, or `writer` or
/// `diagnostics` cannot be written.
async fn run_and_write(
    ctx: ChatContext,
    turn: Turn,
    db: &Database,
    writer: &mut impl Write,
    diagnostics: &mut impl Write,
) -> Result<(), OneShotError> {
    let id = turn.session_id.clone();
    let is_group = matches!(turn.storing, Storing::MessageFirst);
    let (work, mut events) = run_turn(ctx, turn, SessionLane::default(), StopHandle::default());
    let work = tokio::spawn(work);
    let mut speaking = String::new();
    let mut replies = 0;
    while let Some(event) = events.recv().await {
        match event {
            TurnEvent::Condensing => report_condensing(diagnostics)?,
            TurnEvent::Condensed(outcome) => report_condensed(&outcome, diagnostics)?,
            TurnEvent::SpeakerStarted { name, .. } => speaking = name,
            TurnEvent::Received(text) if !is_group => writer
                .write_all(text.as_bytes())
                .and_then(|()| writer.flush())
                .map_err(OneShotError::Output)?,
            TurnEvent::ReplyStored { node_id } if is_group => {
                let session = db.load_session(&id)?;
                let reply = session
                    .tree
                    .node(node_id)
                    .ok_or_else(|| DbError::MessageNotFound {
                        session_id: id.clone(),
                        node_id,
                    })?;
                writeln!(writer, "{speaking}: {}", reply.message.content)
                    .map_err(OneShotError::Output)?;
                replies += 1;
            }
            TurnEvent::Posted
            | TurnEvent::PromptSent { .. }
            | TurnEvent::Received(_)
            | TurnEvent::Token(_)
            | TurnEvent::ReasoningToken(_)
            | TurnEvent::ReasoningFinished { .. }
            | TurnEvent::ReplyWhole
            | TurnEvent::ReplyStored { .. } => {}
            TurnEvent::Ended(end) if is_group => {
                return group_turn_ended(id, end, replies, diagnostics);
            }
            TurnEvent::Ended(end) => {
                let ended = solo_turn_ended(id, end);
                if let Ok(()) | Err(OneShotError::ReplyNotSaved { .. }) = ended {
                    writeln!(writer).map_err(OneShotError::Output)?;
                }
                return ended;
            }
        }
    }
    work.await
        .map_err(|error| OneShotError::Chain(ChatError::Interrupted(error)))
}

/// What `admc` makes of the turn of a one-character chat, in session `id`, that ended with `end`.
fn solo_turn_ended(id: String, end: TurnEnd) -> Result<(), OneShotError> {
    match end {
        TurnEnd::HandedBack => Ok(()),
        TurnEnd::NoMemberEligible
        | TurnEnd::TurnCap
        | TurnEnd::TimeBudgetSpent
        | TurnEnd::Stopped { .. } => {
            unreachable!("one character's turn is no chain, and `admc` stops none")
        }
        TurnEnd::Failed { failure, .. } => Err(OneShotError::Completion(failure)),
        TurnEnd::EmptyReply => Err(OneShotError::EmptyReply),
        TurnEnd::ReplyRemovedByRules => Err(OneShotError::ReplyRemovedByRules),
        TurnEnd::Refused(ChatError::Storage(error))
        | TurnEnd::Unreadable(ChatError::Storage(error)) => Err(OneShotError::Storage(error)),
        TurnEnd::Refused(error) | TurnEnd::Unreadable(error) => Err(OneShotError::Chain(error)),
        TurnEnd::StorageFailed { error, .. } => {
            Err(OneShotError::ReplyNotSaved { id, source: error })
        }
    }
}

/// What `admc` makes of a turn of group `id` that ended with `end` after `replies` replies.
fn group_turn_ended(
    id: String,
    end: TurnEnd,
    replies: usize,
    diagnostics: &mut impl Write,
) -> Result<(), OneShotError> {
    let hint = match end {
        TurnEnd::HandedBack if replies == 0 => {
            "This group is in Directed mode, so no member replies on their own; name one with \
             --speaker."
        }
        TurnEnd::NoMemberEligible => {
            "No member of this group can reply on their own, since every member is muted; name \
             one with --speaker."
        }
        TurnEnd::HandedBack
        | TurnEnd::TurnCap
        | TurnEnd::TimeBudgetSpent
        | TurnEnd::Stopped { .. } => return Ok(()),
        TurnEnd::Failed { failure, node_id } => {
            return Err(OneShotError::GroupReply {
                id,
                failure: Box::new(failure),
                stored: node_id,
            });
        }
        TurnEnd::EmptyReply => return Err(OneShotError::GroupReplyEmpty { id }),
        TurnEnd::ReplyRemovedByRules => {
            return Err(OneShotError::GroupReplyRemovedByRules { id });
        }
        TurnEnd::Refused(error) => return Err(OneShotError::Chain(error)),
        TurnEnd::Unreadable(source) => {
            return Err(OneShotError::GroupTurnUnreadable { id, source });
        }
        TurnEnd::StorageFailed { error, request, .. } => {
            let message = error.described(request.as_deref(), FrontEnd::Admc);
            return Err(OneShotError::GroupReplyNotStored { id, message });
        }
    };
    writeln!(diagnostics, "{hint}").map_err(OneShotError::Diagnostics)
}

fn report_condensing(diagnostics: &mut impl Write) -> Result<(), OneShotError> {
    writeln!(diagnostics, "{CONDENSING_STATUS}").map_err(OneShotError::Diagnostics)
}

fn report_condensed(
    outcome: &Result<Condensed, CondenseError>,
    diagnostics: &mut impl Write,
) -> Result<(), OneShotError> {
    match outcome {
        Ok(Condensed::Stored { condensed, .. }) => writeln!(
            diagnostics,
            "Condensed {condensed} messages into a summary."
        ),
        Ok(Condensed::NotNeeded | Condensed::Cancelled) => Ok(()),
        Err(error) => writeln!(
            diagnostics,
            "Warning: could not condense the session; sending with the oldest messages left out: {}",
            match error {
                CondenseError::Request { failure, .. } => failure.described(FrontEnd::Admc),
                other => user_text(other),
            }
        ),
    }
    .map_err(OneShotError::Diagnostics)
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
        let kept = session
            .persona
            .as_ref()
            .map(|id| db.resolve_persona(id))
            .transpose()?;
        if let Some((persona, true)) = &kept {
            return Err(OneShotError::DeletedPersonaLocked {
                id: id.to_owned(),
                name: persona.name.clone(),
            });
        }
        let (requested, _) = db
            .find_persona(name)?
            .ok_or_else(|| OneShotError::PersonaNotFound { name: name.clone() })?;
        if session.persona.as_ref() != Some(&requested) {
            let kept: Vec<_> = kept.into_iter().map(|(persona, _)| persona.name).collect();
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

/// The first group setting that `overrides` gives, with the `admc` flag that gives it.
fn group_setting_flag(overrides: &CliOverrides) -> Option<(&'static str, &'static str)> {
    [
        (overrides.scenario.is_some(), "scenario", "--scenario"),
        (overrides.chat_mode.is_some(), "speaker mode", "--chat-mode"),
        (
            !overrides.talkativeness.is_empty(),
            "talkativeness",
            "--talkativeness",
        ),
    ]
    .into_iter()
    .find_map(|(given, setting, flag)| given.then_some((setting, flag)))
}

/// The member of the group `session`'s cast named `name`. Errors with
/// [`OneShotError::SpeakerOutsideGroup`] when `session` is not a group, and
/// [`OneShotError::SpeakerNotInCast`] when no member is named `name`.
fn resolve_speaker(
    session: &Session,
    db: &Database,
    name: &str,
) -> Result<CharacterId, OneShotError> {
    if !session.is_group() {
        return Err(OneShotError::SpeakerOutsideGroup {
            name: name.to_owned(),
        });
    }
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
    session
        .characters
        .iter()
        .map(|attached| Ok(db.resolve_character(&attached.id)?.name))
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

/// The persona the run gives `session`: the one `overrides` names, matched by name in any case, or
/// else the config's default persona when the session has no persona and no messages yet. A run
/// that stores nothing has no stored personas to choose from: naming one is an error, and no
/// default applies. Errors when the named persona, or the default one, is not stored.
fn new_persona(
    session: &Session,
    db: &Database,
    save_mode: &SaveMode,
    config: &Config,
    overrides: &CliOverrides,
) -> Result<Option<PersonaId>, OneShotError> {
    let is_stored = matches!(save_mode, SaveMode::Database { .. });
    if let Some(name) = &overrides.persona {
        if !is_stored {
            return Err(OneShotError::PersonaWithoutDatabase { name: name.clone() });
        }
        let (id, _) = db
            .find_persona(name)?
            .ok_or_else(|| OneShotError::PersonaNotFound { name: name.clone() })?;
        return Ok(Some(id));
    }
    let takes_default = is_stored && session.persona.is_none() && session.tree.head().is_none();
    let Some(default) = config.default_persona.as_ref().filter(|_| takes_default) else {
        return Ok(None);
    };
    if optional(db.load_persona(default))?.is_none() {
        return Err(OneShotError::MissingDefaultPersona {
            id: default.clone(),
        });
    }
    Ok(Some(default.clone()))
}

/// Attaches the characters `overrides` names to `session`. The greetings of a single one start the
/// session when it has no messages yet. Two or more make a group, in the speaker mode `overrides`
/// gives, whose cast [`validate_cast`] checks; a group starts with no greetings.
fn apply_characters(
    session: &mut Session,
    db: &Database,
    overrides: &CliOverrides,
) -> Result<(), OneShotError> {
    let cards = overrides
        .characters
        .iter()
        .map(|name| resolve_character(name, db))
        .collect::<Result<Vec<_>, _>>()?;
    if let [(id, card)] = cards.as_slice() {
        session.characters = vec![CharacterAttachment::new(id.clone())];
        if session.tree.head().is_none() {
            start_with_greetings(&mut session.tree, card);
        }
        return Ok(());
    }
    let members: Vec<CharacterId> = cards.into_iter().map(|(id, _)| id).collect();
    session.characters = validate_cast(db, &members, &overrides.talkativeness)?;
    session.chat_mode = overrides.chat_mode.unwrap_or_default();
    Ok(())
}

/// The card `name` gives: the card file at that path, which is imported, or else the live card
/// whose name matches it in any case. Errors with [`OneShotError::CharacterNotFound`] when neither
/// exists.
fn resolve_character(
    name: &str,
    db: &Database,
) -> Result<(CharacterId, CharacterCard), OneShotError> {
    let path = Path::new(name);
    if path
        .try_exists()
        .map_err(|source| OneShotError::CharacterPath {
            path: name.to_owned(),
            source,
        })?
    {
        return Ok(import_character(db, path)?);
    }
    let Some((id, _)) = db.find_character(name)? else {
        return Err(OneShotError::CharacterNotFound {
            name: name.to_owned(),
        });
    };
    let card = db.load_character(&id)?;
    Ok((id, card))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use adamantine_core::regex_rules::{RegexRule, Scope, Target};
    use adamantine_core::session::{Message, Role};
    use adamantine_storage::db::{SessionChanges, Under};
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
        let completion = requests
            .iter()
            .find(|request| request.url.path() == "/v1/completions")
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&completion.body).unwrap();
        body["prompt"].as_str().unwrap().to_owned()
    }

    async fn run(
        config: &Config,
        save_mode: SaveMode,
        db: &mut Database,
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
            continue_session,
            speaker: None,
            save_mode,
            database_key: None,
        };
        send_one_shot(request, db, &mut Vec::new(), &mut Vec::new()).await
    }

    /// Runs a turn that starts a stored chat, and returns the stored session.
    async fn run_stored(config: &Config, db: &mut Database, overrides: CliOverrides) -> Session {
        let save_mode = SaveMode::Database {
            id: generate_session_id(),
        };
        let saved = run(config, save_mode, db, overrides, None).await.unwrap();
        let SaveMode::Database { id } = saved else {
            panic!("the turn is stored");
        };
        db.load_session(&id).unwrap()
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

        let session = run_stored(&config, &mut db, CliOverrides::default()).await;

        assert!(
            prompt_sent(&server).await.contains("the [redacted] colour"),
            "{}",
            prompt_sent(&server).await
        );
        let reply = session.tree.node(session.tree.head().unwrap()).unwrap();
        assert_eq!(reply.message.content, "the color red");
    }

    #[tokio::test]
    async fn a_one_shot_turn_that_is_not_stored_applies_the_databases_rules_and_never_the_configs()
    {
        let server = replying(&["ok"]).await;
        let mut db = Database::open_in_memory().unwrap();
        regex_rules::create(
            &db,
            &rule("secret", "[redacted]", Scope::PromptSend, Target::User),
        )
        .unwrap();
        let config = Config {
            api_url: Some(api_url(&server)),
            regex: vec![rule("colour", "color", Scope::PromptSend, Target::User)],
            ..Config::default()
        };

        run(
            &config,
            SaveMode::None,
            &mut db,
            CliOverrides::default(),
            None,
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
        run_stored(&config, db, overrides).await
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
        run(&config, save_mode, db, overrides, Some(CONTINUED)).await
    }

    /// Stores [`CONTINUED`]: a chat with Ada whose question has two answers, the first shown.
    fn store_continued(db: &mut Database) {
        store_card(db, "Ada", "", &[]);
        let (ada, _) = db.find_character("Ada").unwrap().unwrap();
        let mut session = Session {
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
            depth: 0,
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
    async fn a_continued_turn_is_stored_beside_a_message_the_app_added_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        store_continued(&mut db);

        continue_while(&mut db, CliOverrides::default(), None, |app| {
            let added = Message::new(Role::User, "From the app".to_owned());
            let under = Under::Message(Some(1));
            app.append_message(CONTINUED, under, &[], &added, &SessionChanges::default())
                .unwrap();
        })
        .await
        .unwrap();

        let stored = db.load_session(CONTINUED).unwrap();
        assert_eq!(
            contents(&stored, &[3, 4, 5]),
            ["From the app", "the secret colour", "red"]
        );
        assert_eq!(stored.tree.current_branch_ids(), [0, 1, 4, 5]);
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
                Some(OneShotError::ReplyNotSaved {
                    source: StoreError::Database(DbError::SessionNotFound { id }),
                    ..
                }) if id == CONTINUED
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
