//! System prompt assembly, worldbook hydration and injection, template substitution, and the
//! chat turn's prompt fitted to the context.

use adamantine_core::author_note::{AuthorNote, inject_author_notes};
use adamantine_core::config::FilesConfig;
use adamantine_core::context::{ContextManager, drop_oldest_non_summary, droppable_count};
use adamantine_core::files::{is_snapshot, rewrite_user_message, snapshot_basename};
use adamantine_core::preset::{InstructPreset, ReasoningPreset};
use adamantine_core::regex_rules::{self, CompiledRule, RegexRule, Scope, compile_rules};
use adamantine_core::session::{Message, Role, Session};
use adamantine_core::template::apply_template_vars;
use adamantine_core::text::error_chain;
use adamantine_core::worldinfo::{ActivatedEntry, RuntimeWorldBook};
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::optional;

use crate::message_header::role_name;
use crate::sessions::{load_active_card_author_note, load_active_persona};

/// Assembles the final system prompt from session, builtin defaults, and persona.
///
/// Falls back to the builtin assistant or roleplay prompt when the session has no explicit
/// system prompt. Appends persona description when a character session has a persona set.
/// Returns `None` when neither a base prompt nor a persona is available. A builtin prompt,
/// persona or card that does not exist is left out (the card's slug stands in for its name);
/// one that exists but cannot be read is returned as the error.
#[expect(clippy::expect_used, reason = "has_persona is persona.is_some()")]
pub fn build_effective_system_prompt(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<String>, DbError> {
    let is_character = session.character.is_some();

    let session_prompt = session.system_prompt.as_deref().unwrap_or("");

    let builtin_name = if is_character {
        adamantine_core::system_prompt::BUILTIN_ROLEPLAY
    } else {
        adamantine_core::system_prompt::BUILTIN_ASSISTANT
    };
    let resolved_default = match db {
        Some(db) => optional(db.load_prompt(builtin_name))?.map(|p| p.content),
        None => None,
    };
    let config_default = resolved_default.as_deref().unwrap_or("");

    let base = if session_prompt.is_empty() {
        config_default
    } else {
        session_prompt
    };

    let persona = load_active_persona(session, db)?;

    let has_persona = is_character && persona.is_some();

    if base.is_empty() && !has_persona {
        return Ok(None);
    }

    let mut parts: Vec<String> = Vec::new();
    if !base.is_empty() {
        parts.push(base.to_owned());
    }
    if has_persona {
        let pf = persona
            .as_ref()
            .expect("persona is Some, guarded by has_persona which checks is_some()");
        let name = if pf.name.is_empty() {
            "the user"
        } else {
            &pf.name
        };
        let mut persona_line = format!("The user's name is {name}.");
        if !pf.persona.is_empty() {
            persona_line.push_str(&format!(" {}", pf.persona));
        }
        parts.push(persona_line);
    }

    let mut result = parts.join("\n\n");
    if is_character {
        let char_name = match session.character.as_deref() {
            Some(stored) => character_display_name(stored, db)?,
            None => String::new(),
        };
        let user_name = persona
            .as_ref()
            .and_then(|p| {
                if p.name.is_empty() {
                    None
                } else {
                    Some(p.name.as_str())
                }
            })
            .unwrap_or(role_name(Role::User));
        result = apply_template_vars(&result, &char_name, user_name);
    }

    Ok(Some(result))
}

/// The name on the card stored under `character`. A stored session keeps the card's slug there,
/// while a session just built from a card keeps its name, so a value that is no card's slug is
/// already the name. A card that exists but cannot be read is the error.
pub(crate) fn character_display_name(
    character: &str,
    db: Option<&Database>,
) -> Result<String, DbError> {
    let card = match db {
        Some(db) => optional(db.load_character(character))?,
        None => None,
    };
    Ok(card.map_or_else(|| character.to_owned(), |card| card.name))
}

/// The character and persona names that fill `{{char}}` and `{{user}}` in a session's
/// messages. They are read when the messages are shown or sent, so a greeting stored as the card
/// wrote it reads right and follows a later change of persona.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleNames {
    character: String,
    user: String,
}

impl RoleNames {
    pub fn new(character: impl Into<String>, user: impl Into<String>) -> Self {
        Self {
            character: character.into(),
            user: user.into(),
        }
    }

    /// The names of `session`'s current character and persona, or `None` for a session with no
    /// character, whose messages have no names to fill. A card or persona that no longer exists
    /// is named by its slug or as the unnamed user; one that cannot be read is the error.
    pub fn of(session: &Session, db: Option<&Database>) -> Result<Option<Self>, DbError> {
        let Some(stored) = session.character.as_deref() else {
            return Ok(None);
        };
        Ok(Some(Self::new(
            character_display_name(stored, db)?,
            persona_name(session, db)?,
        )))
    }

    pub fn fill(&self, text: &str) -> String {
        apply_template_vars(text, &self.character, &self.user)
    }
}

/// The name of the session's persona, or the unnamed user's when it has none.
pub(crate) fn persona_name(session: &Session, db: Option<&Database>) -> Result<String, DbError> {
    Ok(load_active_persona(session, db)?
        .map(|persona| persona.name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| role_name(Role::User).to_owned()))
}

/// The session's visible branch with `{{char}}` and `{{user}}` filled in from its current
/// character and persona. A session with no character is returned as stored. Used for the
/// prompt; what the chat shows is built by [`crate::display::shown_branch`]. Errors as
/// [`RoleNames::of`] does.
#[cfg(test)]
pub(crate) fn rendered_branch(
    session: &Session,
    db: Option<&Database>,
) -> Result<Vec<Message>, DbError> {
    let branch = session.tree.branch_path().into_iter().cloned();
    let Some(names) = RoleNames::of(session, db)? else {
        return Ok(branch.collect());
    };
    Ok(branch
        .map(|message| Message {
            content: names.fill(&message.content),
            ..message
        })
        .collect())
}

/// The world books `configured` for every session followed by the session's own, each once.
pub fn enabled_worldbook_names(session: &Session, configured: &[String]) -> Vec<String> {
    let mut enabled = configured.to_vec();
    for name in &session.worldbooks {
        if !enabled.iter().any(|existing| existing == name) {
            enabled.push(name.clone());
        }
    }
    enabled
}

/// The world books named in `enabled`, ready to scan. A name no stored world book has is
/// skipped; one that exists but cannot be read is the error.
pub fn load_runtime_worldbooks(
    enabled: &[String],
    db: Option<&Database>,
) -> Result<Vec<RuntimeWorldBook>, DbError> {
    let _span = tracing::info_span!(
        "worldbook.runtime",
        phase = "hydrate",
        enabled_count = enabled.len()
    )
    .entered();
    let Some(db) = db else { return Ok(Vec::new()) };
    let mut books = Vec::new();
    for name in enabled {
        if let Some(book) = optional(db.load_worldbook(name))? {
            books.push(RuntimeWorldBook::from_worldbook(&book));
        }
    }
    Ok(books)
}

/// Scans all loaded worldbooks against recent messages and injects activated entries as system
/// messages at the appropriate depth positions in the message list. `character` is the name
/// that fills `{{char}}` in the entries; a session with no character (`None`) gets none.
pub fn inject_loaded_worldbook_entries(
    messages: &[&Message],
    character: Option<&str>,
    user_name: &str,
    worldbooks: &[RuntimeWorldBook],
) -> Vec<Message> {
    let Some(char_name) = character.filter(|_| !worldbooks.is_empty()) else {
        return messages.iter().map(|m| (*m).clone()).collect();
    };
    let msg_texts: Vec<&str> = messages.iter().map(|m| m.content.as_str()).collect();

    let mut all_activated: Vec<ActivatedEntry> = worldbooks
        .iter()
        .flat_map(|wb| adamantine_core::worldinfo::scan_runtime_entries(wb, &msg_texts))
        .collect();

    if all_activated.is_empty() {
        return messages.iter().map(|m| (*m).clone()).collect();
    }

    all_activated.sort_by_key(|e| e.order);

    let mut result: Vec<Message> = messages.iter().map(|m| (*m).clone()).collect();
    let len = result.len();

    let mut insertions: Vec<(usize, usize, Message)> = all_activated
        .into_iter()
        .enumerate()
        .map(|(i, entry)| {
            let content = apply_template_vars(&entry.content, char_name, user_name);
            let pos = if entry.depth == 0 || entry.depth >= len {
                0
            } else {
                len - entry.depth
            };
            (pos, i, Message::new(Role::System, content))
        })
        .collect();

    insertions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (pos, _, msg) in insertions {
        result.insert(pos, msg);
    }

    result
}

enum PromptEnd {
    NewReply,
    ContinueReply,
}

/// What the prompt of one chat turn is built from, read from the database once so it can be
/// rendered again with fewer messages while it is fitted to the context.
///
/// This is the 3.x chat's prompt: the visible branch from its last summary on, with the
/// activated world book entries and the card's and session's author's notes placed at their
/// depths, the names filled in, the prompt-send regex rules applied, and, once
/// [`Self::with_files`] allows it, `@` tokens that name a user message's own attachments
/// rewritten.
pub struct TurnPrompt {
    /// The visible branch from its last summary on, as stored.
    messages: Vec<Message>,
    system_prompt: Option<String>,
    names: Option<RoleNames>,
    /// The name that fills `{{char}}` in world book entries, `None` for a session with no
    /// character.
    lore_character: Option<String>,
    user_name: String,
    worldbooks: Vec<RuntimeWorldBook>,
    card_note: Option<AuthorNote>,
    session_note: Option<AuthorNote>,
    rules: Vec<CompiledRule>,
    instruct_preset: InstructPreset,
    reasoning_preset: Option<ReasoningPreset>,
    end: PromptEnd,
    /// Whether a user message's `@` tokens that name its own attachments are sent as
    /// `[basename]`.
    rewrites_file_references: bool,
}

impl TurnPrompt {
    /// Reads what the turn's prompt needs for `session` from `db`. `configured_worldbooks` are
    /// the world books the config enables for every session, and `regex` the config's rules.
    /// Errors when a card, persona, world book or builtin prompt the prompt names exists but
    /// cannot be read.
    pub fn load(
        session: &Session,
        db: Option<&Database>,
        context: &ContextManager,
        configured_worldbooks: &[String],
        regex: &[RegexRule],
        instruct_preset: &InstructPreset,
        reasoning_preset: Option<&ReasoningPreset>,
    ) -> Result<Self, DbError> {
        let branch = session.tree.branch_path();
        let names = RoleNames::of(session, db)?;
        let lore_character = match &names {
            Some(names) => Some(names.character.clone()),
            None => session.characters.first().map(|c| c.slug.clone()),
        };
        let enabled = enabled_worldbook_names(session, configured_worldbooks);
        Ok(Self {
            messages: context
                .summary_aware_path(&branch)
                .into_iter()
                .cloned()
                .collect(),
            system_prompt: build_effective_system_prompt(session, db)?,
            lore_character,
            user_name: persona_name(session, db)?,
            names,
            worldbooks: load_runtime_worldbooks(&enabled, db)?,
            card_note: load_active_card_author_note(session, db)?,
            session_note: session.author_note.clone(),
            rules: compile_rules(regex),
            instruct_preset: instruct_preset.clone(),
            reasoning_preset: reasoning_preset.cloned(),
            end: PromptEnd::NewReply,
            rewrites_file_references: false,
        })
    }

    /// The prompt under the `[files]` settings `files`. While attachments are enabled, a user
    /// message's `@` token whose basename matches one of the file snapshots directly above that
    /// message is sent as `[basename]`; otherwise, and until this is called, every message is
    /// sent with its `@` text as stored.
    pub fn with_files(mut self, files: &FilesConfig) -> Self {
        self.rewrites_file_references = files.enabled;
        self
    }

    pub(crate) fn continuing(mut self) -> Self {
        self.end = PromptEnd::ContinueReply;
        self
    }

    /// The prompt with as few of the oldest messages left out as makes it fit in `token_limit`
    /// tokens counted by `counter`. A summary is never left out, nor the newest message, so the
    /// prompt can still be over the limit. When the tokens cannot be counted the whole prompt is
    /// sent, as 3.x did, and the failure is logged.
    pub async fn fitted(&self, counter: &TokenCounter, token_limit: usize) -> String {
        let dropped = match self.drop_to_fit(counter, token_limit, 0).await {
            Ok(dropped) => dropped,
            Err(error) => {
                tracing::warn!(result = "fallback_untrimmed", error = %error_chain(&error), "chat.prompt.fit");
                0
            }
        };
        tracing::info!(
            branch_len = self.messages.len(),
            dropped,
            worldbook_count = self.worldbooks.len(),
            token_limit,
            "chat.prompt.fit"
        );
        self.render(dropped)
    }

    /// How many of the oldest messages [`Self::fitted`] leaves out. `likely_drop` is where the
    /// search starts, such as the answer for an earlier draft of the same prompt; it changes how
    /// many tokenize requests are made, never the answer. Pass 0 when there is none.
    pub(crate) async fn drop_to_fit(
        &self,
        counter: &TokenCounter,
        token_limit: usize,
        likely_drop: usize,
    ) -> adamantine_protocol::error::Result<usize> {
        let max_drop = self.droppable().saturating_sub(1);
        smallest_drop(max_drop, likely_drop, |k| {
            fits_within(counter, token_limit, self.render(k))
        })
        .await
    }

    fn droppable(&self) -> usize {
        let refs: Vec<&Message> = self.messages.iter().collect();
        droppable_count(&refs)
    }

    /// The prompt with the `dropped` oldest messages other than summaries left out.
    pub fn render(&self, dropped: usize) -> String {
        let refs: Vec<&Message> = self.messages.iter().collect();
        let kept = drop_oldest_non_summary(&refs, dropped);
        let mut attachments = attached_basenames(&kept).into_iter();
        let with_lore = inject_loaded_worldbook_entries(
            &kept,
            self.lore_character.as_deref(),
            &self.user_name,
            &self.worldbooks,
        );
        let mut named: Vec<Message> = match &self.names {
            Some(names) => with_lore
                .into_iter()
                .map(|message| Message {
                    content: names.fill(&message.content),
                    ..message
                })
                .collect(),
            None => with_lore,
        };
        inject_author_notes(
            &mut named,
            self.card_note.as_ref(),
            self.session_note.as_ref(),
        );
        // World book entries and author's notes are system messages, so the user messages keep
        // their order and pair up with `attachments`.
        let outgoing: Vec<Message> = named
            .into_iter()
            .map(|message| {
                let attached = match message.role {
                    Role::User => attachments.next().unwrap_or_default(),
                    _ => Vec::new(),
                };
                self.outgoing(message, &attached)
            })
            .collect();
        let outgoing_refs: Vec<&Message> = outgoing.iter().collect();
        match self.end {
            PromptEnd::NewReply => {
                let rendered = self
                    .instruct_preset
                    .render(&outgoing_refs, self.system_prompt.as_deref());
                match &self.reasoning_preset {
                    Some(preset) => preset.apply_prefix(&rendered),
                    None => rendered,
                }
            }
            PromptEnd::ContinueReply => self
                .instruct_preset
                .render_continuation(&outgoing_refs, self.system_prompt.as_deref()),
        }
    }

    pub(crate) fn received_reply<'a>(&self, reply: &'a str) -> std::borrow::Cow<'a, str> {
        regex_rules::apply(&self.rules, Scope::PromptRecv, Role::Assistant, reply)
    }

    /// `message` as it is sent: rewritten by the prompt-send rules and, for a user message whose
    /// own attachments are `attached`, with the `@` tokens that name them rewritten.
    fn outgoing(&self, message: Message, attached: &[String]) -> Message {
        // A file snapshot's delimiter lines were validated when the file was attached; a rule
        // could turn escaped content into a delimiter line, so system snapshots skip the rules.
        let ruled = if message.role == Role::System && is_snapshot(&message.content) {
            message.content
        } else {
            regex_rules::apply(
                &self.rules,
                Scope::PromptSend,
                message.role,
                &message.content,
            )
            .into_owned()
        };
        let content = match message.role {
            Role::User if self.rewrites_file_references => rewrite_user_message(&ruled, attached),
            _ => ruled,
        };
        Message { content, ..message }
    }
}

/// The basenames of the file snapshots directly above each user message in `messages`, one
/// entry per user message in order. A snapshot left out of `messages` is not counted, so a
/// token never names a file the model was not sent.
fn attached_basenames(messages: &[&Message]) -> Vec<Vec<String>> {
    let mut per_user_message = Vec::new();
    let mut run = Vec::new();
    for message in messages {
        match message.role {
            Role::User => per_user_message.push(std::mem::take(&mut run)),
            Role::System if is_snapshot(&message.content) => {
                run.extend(snapshot_basename(&message.content));
            }
            _ => run.clear(),
        }
    }
    per_user_message
}

async fn fits_within(
    counter: &TokenCounter,
    budget: usize,
    prompt: String,
) -> adamantine_protocol::error::Result<bool> {
    Ok(counter.count_authoritative(&prompt).await? <= budget)
}

/// The smallest `k` in `0..=max_drop` for which `fits(k)` holds, or `max_drop` when none does.
/// `fits` must keep holding once it holds, as dropping more messages never makes a prompt longer.
///
/// A `likely_drop` of 0 asks about 0 and then bisects. Any other starts there and widens in
/// doubling steps until the answer is bracketed, so a right guess takes two questions.
async fn smallest_drop<F, Fut, E>(max_drop: usize, likely_drop: usize, fits: F) -> Result<usize, E>
where
    F: Fn(usize) -> Fut,
    Fut: Future<Output = Result<bool, E>>,
{
    let start = likely_drop.min(max_drop);
    // Nothing below `lo` fits, and `hi` either fits or is `max_drop`.
    let (mut lo, mut hi) = (0, max_drop);
    let mut step = 1;
    if start == 0 {
        if fits(0).await? {
            return Ok(0);
        }
        lo = 1;
    } else if fits(start).await? {
        hi = start;
        while lo < hi {
            let probe = start.saturating_sub(step);
            if !fits(probe).await? {
                lo = probe + 1;
                break;
            }
            hi = probe;
            step *= 2;
        }
    } else {
        lo = start + 1;
        while lo < hi {
            let probe = (start + step).min(hi - 1);
            if fits(probe).await? {
                hi = probe;
                break;
            }
            lo = probe + 1;
            step *= 2;
        }
    }
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if fits(mid).await? {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Ok(hi)
}

pub fn replace_template_vars<F>(
    session: &Session,
    messages: Vec<Message>,
    user_name: &str,
    resolve_speaker_name: F,
) -> Vec<Message>
where
    F: Fn(&str) -> Option<String>,
{
    if session.character.is_none() && session.characters.is_empty() {
        return messages;
    }

    let default_char_name: String = session
        .character
        .clone()
        .or_else(|| {
            session
                .characters
                .first()
                .map(|c| resolve_speaker_name(&c.slug).unwrap_or_else(|| c.slug.clone()))
        })
        .unwrap_or_default();

    messages
        .into_iter()
        .map(|mut msg| {
            let char_name = match msg.speaker.as_deref() {
                Some(slug) => resolve_speaker_name(slug).unwrap_or_else(|| slug.to_owned()),
                None => default_char_name.clone(),
            };
            msg.content = apply_template_vars(&msg.content, &char_name, user_name);
            msg
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use adamantine_core::character::CharacterCard;
    use adamantine_core::config::{Config, FilesConfig};
    use adamantine_core::files::build_snapshot_body;
    use adamantine_storage::DbError;

    fn session_with_user_message(content: &str) -> Session {
        let mut session = Session::default();
        session
            .tree
            .push(None, Message::new(Role::User, content.to_owned()));
        session
    }

    #[tokio::test]
    async fn the_drop_search_finds_the_same_answer_from_any_start() {
        for max_drop in 0..=20 {
            // A `first_fit` past `max_drop` is a prompt that never fits.
            for first_fit in 0..=max_drop + 1 {
                for likely_drop in 0..=max_drop + 2 {
                    let asked = std::cell::Cell::new(0);
                    let found = smallest_drop(max_drop, likely_drop, |k| {
                        assert!(k <= max_drop, "asked about {k} of {max_drop}");
                        asked.set(asked.get() + 1);
                        std::future::ready(Ok::<_, std::convert::Infallible>(k >= first_fit))
                    })
                    .await
                    .unwrap();

                    let case =
                        format!("max {max_drop}, first fit {first_fit}, start {likely_drop}");
                    assert_eq!(found, first_fit.min(max_drop), "{case}");
                    assert!(asked.get() <= 10, "{case} asked {}", asked.get());
                    if likely_drop == first_fit && first_fit <= max_drop {
                        assert!(asked.get() <= 2, "{case} asked {}", asked.get());
                    }
                }
            }
        }
    }

    #[test]
    fn completion_prompt_renders_the_branch_with_the_effective_system_prompt() {
        let mut session = session_with_user_message("hello there");
        session.system_prompt = Some("Be brief.".to_owned());
        let instruct = InstructPreset::default();

        let prompt = TurnPrompt::load(
            &session,
            None,
            &ContextManager::new(4096),
            &[],
            &[],
            &instruct,
            None,
        )
        .expect("prompt loads")
        .render(0);

        let branch: Vec<&Message> = session.tree.branch_path();
        assert_eq!(prompt, instruct.render(&branch, Some("Be brief.")));
        assert!(prompt.contains("hello there"));
    }

    #[test]
    fn completion_prompt_ends_with_the_reasoning_prefix() {
        let session = session_with_user_message("hello there");
        let reasoning = ReasoningPreset {
            name: "test".to_owned(),
            prefix: "<think>\n".to_owned(),
            suffix: "\n</think>".to_owned(),
            separator: String::new(),
        };

        let prompt = TurnPrompt::load(
            &session,
            None,
            &ContextManager::new(4096),
            &[],
            &[],
            &InstructPreset::default(),
            Some(&reasoning),
        )
        .expect("prompt loads")
        .render(0);

        assert!(prompt.ends_with("<think>\n"));
    }

    /// A file snapshot of notes.md under a user message that names it, a reply, and a second
    /// user message, with no attachments, that names it again.
    fn session_with_an_attachment(first: &str, second: &str) -> Session {
        let mut session = Session::default();
        for message in [
            Message::new(Role::System, build_snapshot_body("notes.md", "the notes")),
            Message::new(Role::User, first.to_owned()),
            Message::new(Role::Assistant, "Read them.".to_owned()),
            Message::new(Role::User, second.to_owned()),
        ] {
            session.tree.push(session.tree.head(), message);
        }
        session
    }

    fn rendered_with(session: &Session, files: &FilesConfig) -> String {
        TurnPrompt::load(
            session,
            None,
            &ContextManager::new(4096),
            &[],
            &[],
            &InstructPreset::default(),
            None,
        )
        .expect("prompt loads")
        .with_files(files)
        .render(0)
    }

    #[test]
    fn only_a_token_naming_one_of_its_own_messages_attachments_is_sent_as_the_basename() {
        let session = session_with_an_attachment(
            "read @./notes.md not @other.md me@notes.md \\@notes.md",
            "again @notes.md",
        );

        let prompt = rendered_with(&session, &FilesConfig::default());

        assert!(
            prompt.contains("read [notes.md] not @other.md me@notes.md \\@notes.md"),
            "{prompt}"
        );
        assert!(prompt.contains("again @notes.md"), "{prompt}");
    }

    #[test]
    fn with_attachments_disabled_every_token_is_sent_as_stored() {
        let session = session_with_an_attachment("read @./notes.md", "again @notes.md");
        let disabled = FilesConfig {
            enabled: false,
            ..FilesConfig::default()
        };

        let prompt = rendered_with(&session, &disabled);

        assert!(prompt.contains("read @./notes.md"), "{prompt}");
        assert!(prompt.contains("<<<FILE notes.md>>>"), "{prompt}");
        assert!(!prompt.contains("[notes.md]"), "{prompt}");
    }

    #[test]
    fn a_token_whose_snapshot_was_left_out_to_fit_is_sent_as_typed() {
        let session = session_with_an_attachment("read @notes.md", "again");
        let prompt = TurnPrompt::load(
            &session,
            None,
            &ContextManager::new(4096),
            &[],
            &[],
            &InstructPreset::default(),
            None,
        )
        .expect("prompt loads")
        .with_files(&FilesConfig::default());

        let fitted = prompt.render(1);

        assert!(!fitted.contains("<<<FILE notes.md>>>"), "{fitted}");
        assert!(fitted.contains("read @notes.md"), "{fitted}");
    }

    fn database() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Database::open(&dir.path().join("data.db"), None).expect("database opens");
        (dir, db)
    }

    fn character_session(character: &str, persona: Option<&str>) -> Session {
        Session {
            character: Some(character.to_owned()),
            persona: persona.map(str::to_owned),
            ..Session::default()
        }
    }

    #[test]
    fn a_missing_card_and_persona_fall_back_to_the_slug_and_the_unnamed_user() {
        let (_dir, db) = database();
        let session = character_session("ghost", Some("nobody"));

        let names = RoleNames::of(&session, Some(&db))
            .expect("a missing card or persona is not an error")
            .expect("a character session has names");

        assert_eq!(names.fill("{{char}} and {{user}}"), "ghost and User");
    }

    #[test]
    fn the_message_authors_name_the_roles_as_role_names_does() {
        let (_dir, db) = database();
        db.insert_character(
            "ada",
            &CharacterCard {
                name: "Ada Lovelace".to_owned(),
                ..CharacterCard::default()
            },
        )
        .expect("card is stored");
        let named = adamantine_core::persona::PersonaFile {
            name: "Charles".to_owned(),
            persona: String::new(),
        };
        db.insert_persona("charles", &named)
            .expect("persona is stored");
        let unnamed = adamantine_core::persona::PersonaFile {
            name: String::new(),
            persona: String::new(),
        };
        db.insert_persona("blank", &unnamed)
            .expect("persona is stored");

        for session in [
            Session::default(),
            character_session("ada", None),
            character_session("ada", Some("charles")),
            character_session("ada", Some("blank")),
            character_session("ghost", Some("nobody")),
        ] {
            let authors = crate::message_header::MessageAuthors::of(&session, Some(&db))
                .expect("the authors are read");

            assert_eq!(
                authors.role_names(),
                RoleNames::of(&session, Some(&db)).expect("the names are read"),
                "{session:?}"
            );
        }
    }

    #[test]
    fn a_card_that_cannot_be_read_is_reported_instead_of_its_slug() {
        let (_dir, db) = database();
        db.insert_character(
            "ada",
            &CharacterCard {
                name: "Ada".to_owned(),
                ..CharacterCard::default()
            },
        )
        .expect("card is stored");
        db.execute_batch("UPDATE characters SET alternate_greetings = 'not json'")
            .expect("card is corrupted");
        let session = character_session("ada", None);

        let error =
            RoleNames::of(&session, Some(&db)).expect_err("the unreadable card is reported");

        assert!(matches!(error, DbError::Json { .. }), "{error:?}");
    }

    #[test]
    fn a_persona_that_cannot_be_read_is_reported_instead_of_left_out() {
        let (_dir, db) = database();
        db.execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE personas;")
            .expect("personas table is dropped");
        let session = character_session("ada", Some("charles"));

        let error = build_effective_system_prompt(&session, Some(&db))
            .expect_err("the unreadable persona is reported");

        assert!(matches!(error, DbError::Query { .. }), "{error:?}");
    }

    #[test]
    fn enabled_worldbook_names_session_only() {
        let session = Session {
            worldbooks: vec!["lore_a".to_owned(), "lore_b".to_owned()],
            ..Session::default()
        };
        let cfg = Config::default();

        let names = enabled_worldbook_names(&session, &cfg.worldbooks);
        assert_eq!(names, vec!["lore_a", "lore_b"]);
    }

    #[test]
    fn enabled_worldbook_names_merged_dedup() {
        let session = Session {
            worldbooks: vec!["shared".to_owned(), "session_only".to_owned()],
            ..Session::default()
        };
        let cfg = Config {
            worldbooks: vec!["shared".to_owned(), "cfg_only".to_owned()],
            ..Config::default()
        };

        let names = enabled_worldbook_names(&session, &cfg.worldbooks);
        assert!(names.contains(&"shared".to_owned()));
        assert!(names.contains(&"cfg_only".to_owned()));
        assert!(names.contains(&"session_only".to_owned()));
        assert_eq!(
            names.iter().filter(|n| *n == "shared").count(),
            1,
            "shared should appear exactly once"
        );
    }

    #[test]
    fn enabled_worldbook_names_both_empty() {
        let session = Session::default();
        let cfg = Config::default();

        let names = enabled_worldbook_names(&session, &cfg.worldbooks);
        assert!(names.is_empty());
    }
}
