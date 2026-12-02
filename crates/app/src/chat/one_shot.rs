//! A single turn whose messages are saved together after a successful reply.

use std::io::Write;
use std::path::Path;

use adamantine_core::author_note::{AuthorNote, DEFAULT_DEPTH};
use adamantine_core::character::{self, CharacterCard};
use adamantine_core::config::{CliOverrides, Config};
use adamantine_core::context::ContextManager;
use adamantine_core::files::{
    FileError, ResolvedFile, assemble_snapshot_messages, resolve_with_prepended_resolved,
};
use adamantine_core::group_chat::{
    CharacterAttachment, GroupChatValidationError, validate_group_chat_args,
};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::session::{Message, Role, SaveMode, Session, generate_session_id};
use adamantine_core::system_prompt::built_in_for;
use adamantine_protocol::ApiError;
use adamantine_protocol::redact::redact_error_text;
use adamantine_protocol::summarize::check_file_fits;
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::DbError;
use adamantine_storage::db::{Database, save_session_for_mode};
use adamantine_storage::error::optional;
use thiserror::Error;

use crate::characters::{CharacterImportError, import_character, read_character_card};
use crate::presets::{PresetLibrary, UnknownInstructPreset};
use crate::prompt::{SystemSources, TurnPresets, TurnPrompt, session_card};
use crate::sampling_presets;
use crate::settings::{Environment, effective_settings};

pub struct OneShotRequest<'a> {
    pub text: String,
    /// Already-resolved attachments placed before any paths in the message, such as piped stdin.
    pub attachments: Vec<ResolvedFile>,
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
/// The turn is saved in one transaction. Invalid inputs, request and writer failures, empty
/// replies, and database errors leave the session's messages unchanged.
pub async fn send_one_shot(
    request: OneShotRequest<'_>,
    db: Option<&mut Database>,
    writer: &mut impl Write,
) -> Result<SaveMode, OneShotError> {
    let OneShotRequest {
        text,
        attachments,
        working_dir,
        config,
        environment,
        overrides,
        presets,
        sessionless_sampling,
        continue_session,
        mut save_mode,
    } = request;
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
    let mut file_card = None;
    if !overrides.characters.is_empty() {
        file_card = apply_characters(&mut session, db.as_deref(), &overrides)?;
        save_mode.set_id(generate_session_id());
    }
    let stored_id = continue_session.filter(|id| save_mode.id() == Some(*id));

    let sampling = match db.as_deref() {
        Some(db) => sampling_presets::resolve(db, stored_id, &overrides.sampling)?,
        None => sessionless_sampling
            .unwrap_or_default()
            .with_overrides(&overrides.sampling),
    };
    let settings = effective_settings(config, environment, &overrides);
    let client = settings.connection().build_client();
    let files = resolve_with_prepended_resolved(attachments, &text, working_dir, &config.files)?;
    let context_limit = config.summarization.context_size;
    let counter = if config.summarization.enabled && !files.is_empty() {
        let counter = TokenCounter::new(client.clone()).await;
        for file in &files {
            check_file_fits(&counter, file, &config.files.summary_prompt, context_limit).await?;
        }
        counter
    } else {
        super::estimating_token_counter()
    };
    for snapshot in assemble_snapshot_messages(files, &config.files)? {
        session.tree.push(session.tree.head(), snapshot);
    }
    session
        .tree
        .push(session.tree.head(), Message::new(Role::User, text));

    let linked_prompt = match db.as_deref() {
        Some(db) => match stored_id {
            Some(id) => db.session_system_prompt(id)?.content,
            None => {
                db.load_system_prompt(built_in_for(session.has_character()))?
                    .content
            }
        },
        None => String::new(),
    };
    let card = match db.as_deref() {
        Some(db) => session_card(&session, Some(db))?,
        None => file_card,
    };
    let prompt = TurnPrompt::load(
        &session,
        db.as_deref(),
        &ContextManager::new(context_limit),
        &config.worldbooks,
        &config.regex,
        &TurnPresets {
            instruct,
            reasoning: Some(reasoning),
            context: &presets.context(config).preset,
        },
        &SystemSources {
            linked_prompt: &linked_prompt,
            card: card.as_ref(),
            run_override: overrides.system_prompt.as_deref(),
        },
    )?;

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

/// Attaches the characters `overrides` names to `session`, with their greetings when it has no
/// messages yet, and returns the card of a single character. Without a database a card can only
/// come from a file, and the returned card is the only place it is kept.
fn apply_characters(
    session: &mut Session,
    db: Option<&Database>,
    overrides: &CliOverrides,
) -> Result<Option<CharacterCard>, OneShotError> {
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
    if let [(slug, _)] = cards.as_slice() {
        session.character = Some(slug.clone());
    }
    if session.tree.head().is_none() {
        for (slug, card) in &cards {
            if !card.first_mes.is_empty() {
                let mut greeting = Message::new(Role::Assistant, card.first_mes.clone());
                greeting.speaker = (!single).then(|| slug.clone());
                session.tree.push(session.tree.head(), greeting);
            }
        }
    }
    let mut cards = cards.into_iter().map(|(_, card)| card);
    Ok(if single { cards.next() } else { None })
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
