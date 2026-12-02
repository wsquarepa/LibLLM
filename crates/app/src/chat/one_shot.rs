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
use adamantine_core::preset::ContextPreset;
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::sampling::SamplingParams;
use adamantine_core::session::{Message, Role, SaveMode, Session, generate_session_id};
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
use crate::prompt::TurnPrompt;
use crate::settings::{Environment, effective_settings};
use crate::{regex_rules, sampling_presets};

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
    /// The regex rules read without opening a writable session database, applied when the turn
    /// has no database of its own. Empty when none could be read: the config's rules never
    /// apply.
    pub sessionless_rules: Vec<RegexRule>,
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
        sessionless_rules,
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

    let saved_prompt = session.system_prompt.clone();
    if let Some(prompt) = overrides.system_prompt {
        session.system_prompt = Some(prompt);
    }
    let rules = match db.as_deref() {
        Some(db) => regex_rules::rules(db)?,
        None => sessionless_rules,
    };
    let prompt = TurnPrompt::load(
        &session,
        db.as_deref(),
        &ContextManager::new(context_limit),
        &config.worldbooks,
        &rules,
        instruct,
        Some(reasoning),
    )?;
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use adamantine_core::regex_rules::{Scope, Target};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::chat::tests::{api_url, sse_body};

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
        let working_dir = tempfile::tempdir().unwrap();
        let request = OneShotRequest {
            text: "the secret colour".to_owned(),
            attachments: Vec::new(),
            working_dir: working_dir.path(),
            config,
            environment: &Environment::from_lookup(|_| None),
            overrides: CliOverrides::default(),
            presets: &PresetLibrary::builtin(),
            sessionless_sampling: None,
            sessionless_rules,
            continue_session: None,
            save_mode,
        };
        send_one_shot(request, db, &mut Vec::new()).await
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
}
