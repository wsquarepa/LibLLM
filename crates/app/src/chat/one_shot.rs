//! A single turn whose messages are saved together after a successful reply.

use std::io::Write;
use std::path::{Path, PathBuf};

use adamantine_core::author_note::{AuthorNote, DEFAULT_DEPTH};
use adamantine_core::character::{self, CharacterCard};
use adamantine_core::config::{CliOverrides, Config};
use adamantine_core::context::ContextManager;
use adamantine_core::files::{
    Attachment, AttachmentLimits, FileError, build_snapshot_body, check_message_total, expand_path,
    file_reference_ranges, read_attachment, read_stdin_attachment,
};
use adamantine_core::group_chat::{
    CharacterAttachment, GroupChatValidationError, validate_group_chat_args,
};
use adamantine_core::preset::ContextPreset;
use adamantine_core::sampling::SamplingParams;
use adamantine_core::session::{Message, Role, SaveMode, Session, generate_session_id};
use adamantine_protocol::ApiError;
use adamantine_protocol::redact::redact_error_text;
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, save_session_for_mode};
use adamantine_storage::error::optional;
use thiserror::Error;

use crate::characters::{CharacterImportError, import_character, read_character_card};
use crate::presets::{PresetLibrary, UnknownInstructPreset};
use crate::prompt::TurnPrompt;
use crate::sampling_presets;
use crate::settings::{Environment, effective_settings};

pub struct OneShotRequest<'a> {
    pub text: String,
    /// Bytes piped to stdin. While attachments are enabled they are attached as `stdin`, ahead
    /// of the files the message names, and the message gains a trailing `@stdin`.
    pub stdin: Option<Vec<u8>>,
    pub working_dir: &'a Path,
    pub config: &'a Config,
    pub environment: &'a Environment,
    pub overrides: CliOverrides,
    pub presets: &'a PresetLibrary,
    /// The sampling defaults read without opening a writable session database.
    pub sessionless_sampling: Option<SamplingParams>,
    pub continue_session: Option<&'a str>,
    pub save_mode: SaveMode,
}

#[derive(Debug, Error)]
pub enum OneShotError {
    #[error("a message cannot be empty")]
    EmptyMessage,
    #[error("The model returned an empty reply")]
    EmptyReply,
    #[error(
        "cannot continue session {id} without opening its database; supply a passkey or use --no-encrypt for a plaintext directory"
    )]
    ContinueWithoutDatabase { id: String },
    #[error("character not found: {name}")]
    CharacterNotFound { name: String },
    #[error("could not inspect character path {path}")]
    CharacterPath {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Import(#[from] CharacterImportError),
    #[error(transparent)]
    Group(#[from] GroupChatValidationError),
    #[error(transparent)]
    Preset(#[from] UnknownInstructPreset),
    #[error(transparent)]
    Attachment(#[from] FileError),
    #[error(transparent)]
    Storage(#[from] DbError),
    #[error("completion request to {url} failed")]
    Completion {
        url: String,
        #[source]
        source: ApiError,
    },
}

/// Streams the reply into `writer`, returning the session ID if a save mode assigned one.
/// The turn is saved in one transaction. Invalid inputs, a refused attachment, request and writer
/// failures, empty replies, and database errors leave the session's messages unchanged.
///
/// While `[files] enabled` is on, piped stdin and every `@<path>` token in the message are read
/// as attachments, in that order, and stored as file snapshots above the message; the first
/// refusal fails the turn with [`OneShotError::Attachment`].
pub async fn send_one_shot(
    request: OneShotRequest<'_>,
    db: Option<&mut Database>,
    writer: &mut impl Write,
) -> Result<SaveMode, OneShotError> {
    let OneShotRequest {
        text,
        stdin,
        working_dir,
        config,
        environment,
        overrides,
        presets,
        sessionless_sampling,
        continue_session,
        mut save_mode,
    } = request;
    let stdin = stdin.filter(|_| config.files.enabled);
    let text = match stdin {
        Some(_) => format!("{text} {STDIN_TOKEN}"),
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
    let instruct = match overrides.template.as_deref() {
        Some(name) => presets.instruct_named(name)?,
        None => presets.instruct(config),
    };
    let instruct = &instruct.preset;
    let reasoning = &presets.reasoning(config).preset;
    apply_session_overrides(&mut session, config, &overrides);
    if !overrides.characters.is_empty() {
        apply_characters(
            &mut session,
            db.as_deref(),
            &overrides,
            &presets.context(config).preset,
        )?;
        save_mode.set_id(generate_session_id());
    }

    let sampling = match db.as_deref() {
        Some(db) => sampling_presets::resolve(
            db,
            continue_session.filter(|id| save_mode.id() == Some(*id)),
            &overrides.sampling,
        )?,
        None => sessionless_sampling
            .unwrap_or_default()
            .with_overrides(&overrides.sampling),
    };
    let settings = effective_settings(config, environment, &overrides);
    let client = settings.connection().build_client();
    let context_limit = config.summarization.context_size;
    let paths = if config.files.enabled {
        named_paths(&text, working_dir)
    } else {
        Vec::new()
    };
    let counter = if stdin.is_some() || !paths.is_empty() {
        TokenCounter::new(client.clone()).await
    } else {
        super::estimating_token_counter()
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
    for attachment in attachments {
        let snapshot = build_snapshot_body(&attachment.basename, &attachment.text);
        session
            .tree
            .push(session.tree.head(), Message::new(Role::System, snapshot));
    }
    session
        .tree
        .push(session.tree.head(), Message::new(Role::User, text));

    let saved_prompt = session.system_prompt.clone();
    if let Some(prompt) = overrides.system_prompt {
        session.system_prompt = Some(prompt);
    }
    let prompt = TurnPrompt::load(
        &session,
        db.as_deref(),
        &ContextManager::new(context_limit),
        &config.worldbooks,
        &config.regex,
        instruct,
        Some(reasoning),
    )?
    .with_files(&config.files);
    session.system_prompt = saved_prompt;

    let fitted = prompt.fitted(&counter, context_limit).await;
    let stops = instruct.stop_tokens();
    let stops: Vec<_> = stops.iter().map(String::as_str).collect();
    let reply = client
        .stream_completion(&fitted, &stops, &sampling, writer)
        .await
        .map_err(|source| OneShotError::Completion {
            url: redact_error_text(&client.completions_url()),
            source,
        })?;
    let received = prompt.received_reply(&reply);
    if reply.trim().is_empty() || received.trim().is_empty() {
        return Err(OneShotError::EmptyReply);
    }
    session.tree.push(
        session.tree.head(),
        Message::new(Role::Assistant, received.into_owned()),
    );
    save_session_for_mode(&save_mode, &session, db)?;
    Ok(save_mode)
}

/// The token a message gains when piped stdin is attached; it names the `stdin` attachment.
const STDIN_TOKEN: &str = "@stdin";

/// The files the `@<path>` tokens in `text` name, resolved against `working_dir`, in order.
/// `@stdin` names piped stdin rather than a file.
fn named_paths(text: &str, working_dir: &Path) -> Vec<PathBuf> {
    file_reference_ranges(text)
        .into_iter()
        .filter(|reference| reference.raw != STDIN_TOKEN)
        .map(|reference| expand_path(reference.path(), working_dir))
        .collect()
}

/// `stdin` and the files at `paths` read as attachments, in that order, counted with `counter`.
/// Fails at the first file refused, or at the first that takes the attachments' extracted text
/// over `per_message_bytes`.
async fn read_attachments(
    stdin: Option<Vec<u8>>,
    paths: &[PathBuf],
    limits: AttachmentLimits,
    per_message_bytes: usize,
    counter: &TokenCounter,
) -> Result<Vec<Attachment>, FileError> {
    let count = async |text: &str| counter.count_authoritative(text).await;
    let mut attachments = Vec::new();
    if let Some(bytes) = stdin {
        attachments.push(read_stdin_attachment(bytes, limits, count).await?);
    }
    for path in paths {
        let total: usize = attachments.iter().map(Attachment::byte_size).sum();
        let attachment = read_attachment(path, limits, count).await?;
        check_message_total(total + attachment.byte_size(), per_message_bytes)?;
        attachments.push(attachment);
    }
    Ok(attachments)
}

fn apply_session_overrides(session: &mut Session, config: &Config, overrides: &CliOverrides) {
    if let Some(persona) = &overrides.persona {
        session.persona = Some(persona.clone());
    } else if session.persona.is_none() && session.tree.head().is_none() {
        session.persona = config.default_persona.clone();
    }
    if let Some(note) = &overrides.author_note {
        session.author_note = (!note.trim().is_empty()).then(|| AuthorNote {
            text: note.clone(),
            depth: overrides.author_note_depth.unwrap_or(DEFAULT_DEPTH),
            at_top: overrides.author_note_at_top.unwrap_or_default(),
        });
    }
    if let Some(scenario) = &overrides.scenario {
        session.scenario = Some(scenario.clone());
    }
}

fn apply_characters(
    session: &mut Session,
    db: Option<&Database>,
    overrides: &CliOverrides,
    context: &ContextPreset,
) -> Result<(), OneShotError> {
    let cards = overrides
        .characters
        .iter()
        .map(|name| resolve_character(name, db))
        .collect::<Result<Vec<_>, _>>()?;
    let names = overrides
        .characters
        .iter()
        .cloned()
        .zip(cards.iter().map(|(_, card)| card.name.clone()))
        .collect();
    validate_group_chat_args(&overrides.characters, &overrides.talkativeness, &names)?;
    session.characters = overrides
        .characters
        .iter()
        .zip(&cards)
        .map(|(name, (slug, _))| {
            let mut attachment = CharacterAttachment::new(slug.clone());
            if let Some(value) = overrides.talkativeness.get(name) {
                attachment.talkativeness = *value;
            }
            attachment
        })
        .collect();
    session.chat_mode = overrides.chat_mode.unwrap_or_default();
    let single = cards.len() == 1;
    if let [(slug, card)] = cards.as_slice() {
        session.character = Some(slug.clone());
        session.system_prompt = Some(character::build_system_prompt(card, Some(context)));
    }
    if session.tree.head().is_none() {
        for (slug, card) in cards {
            if !card.first_mes.is_empty() {
                let mut greeting = Message::new(Role::Assistant, card.first_mes);
                greeting.speaker = (!single).then_some(slug);
                session.tree.push(session.tree.head(), greeting);
            }
        }
    }
    Ok(())
}

fn resolve_character(
    name: &str,
    db: Option<&Database>,
) -> Result<(String, CharacterCard), OneShotError> {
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
                Ok((card.name.clone(), card))
            }
        };
    }
    let slug = character::slugify(name);
    if let Some(db) = db
        && let Some(card) = optional(db.load_character(&slug))?
    {
        return Ok((slug, card));
    }
    Err(OneShotError::CharacterNotFound {
        name: name.to_owned(),
    })
}
