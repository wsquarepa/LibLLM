//! System prompt assembly, worldbook hydration and injection, template substitution, and the
//! chat turn's prompt fitted to the context.

use std::collections::HashSet;

use adamantine_core::author_note::{AuthorNote, inject_author_notes};
use adamantine_core::character::CharacterCard;
use adamantine_core::config::FilesConfig;
use adamantine_core::context::{ContextManager, drop_oldest_non_summary, droppable_count};
use adamantine_core::files::{is_snapshot, rewrite_user_message, snapshot_basename};
use adamantine_core::persona::PersonaFile;
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_core::regex_rules::{self, CompiledRule, RegexRule, Scope};
use adamantine_core::sample_conversation::{
    SAMPLE_SYSTEM_PROMPT, sample_character, sample_persona, sample_session,
};
use adamantine_core::segmented_text::SegmentedText;
use adamantine_core::session::{Message, Role, Session};
use adamantine_core::system_block::{SystemBlockInputs, render_system_block};
use adamantine_core::template::apply_template_vars;
use adamantine_core::text::error_chain;
use adamantine_core::worldinfo::{
    ActivatedEntry, RuntimeWorldBook, WorldBook, names_legacy_worldbooks,
    resolve_configured_worldbooks,
};
use adamantine_protocol::tokenizer::TokenCounter;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use adamantine_storage::error::optional;
use uuid::Uuid;

use crate::message_header::role_name;
use crate::sessions::{load_active_card_author_note, load_active_persona};

/// The session's character card: its character column looked up as a card's slug and, when no
/// card has that slug, as a card's name. `None` for a session without a single character,
/// without a database, or whose column matches no card. A card that exists but cannot be read is
/// the error.
pub fn session_card(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<CharacterCard>, DbError> {
    let (Some(character), Some(db)) = (session.character.as_deref(), db) else {
        return Ok(None);
    };
    if let Some(card) = optional(db.load_character(character))? {
        return Ok(Some(card));
    }
    match db
        .list_characters()?
        .into_iter()
        .find(|(_, name)| name == character)
    {
        Some((slug, _)) => db.load_character(&slug).map(Some),
        None => Ok(None),
    }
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
        match session.character {
            Some(_) => Self::with_user(session, db, persona_name(session, db)?),
            None => Ok(None),
        }
    }

    /// As [`Self::of`], with `user` already known as the name that fills `{{user}}`.
    fn with_user(
        session: &Session,
        db: Option<&Database>,
        user: String,
    ) -> Result<Option<Self>, DbError> {
        let Some(stored) = session.character.as_deref() else {
            return Ok(None);
        };
        Ok(Some(Self::new(character_display_name(stored, db)?, user)))
    }

    pub fn fill(&self, text: &str) -> String {
        apply_template_vars(text, &self.character, &self.user)
    }
}

/// The name of the session's persona, or the unnamed user's when it has none.
pub(crate) fn persona_name(session: &Session, db: Option<&Database>) -> Result<String, DbError> {
    Ok(user_name(load_active_persona(session, db)?.as_ref()))
}

/// The name of `persona`, or the unnamed user's for none or one without a name.
fn user_name(persona: Option<&PersonaFile>) -> String {
    persona
        .map(|persona| persona.name.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(role_name(Role::User))
        .to_owned()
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

/// The global World books the `config.toml` `worldbooks` `entries` name, each once, in order:
/// each UUID as is, and each 3.x name the config rewrite has not replaced yet resolved among the
/// stored books as the rewrite resolves it. A name that names no book is skipped with a warning
/// naming it. Errors when the stored books cannot be listed, which only a 3.x name needs.
pub fn global_worldbook_ids(entries: &[String], db: &Database) -> Result<Vec<Uuid>, DbError> {
    let stored: HashSet<Uuid> = if names_legacy_worldbooks(entries) {
        db.list_worldbooks()?
            .into_iter()
            .map(|book| book.id)
            .collect()
    } else {
        HashSet::new()
    };
    let (ids, unresolved) = resolve_configured_worldbooks(entries, &stored);
    for entry in unresolved {
        tracing::warn!(entry, "worldbook.unresolved_name");
    }
    Ok(ids)
}

/// A World book that applies to a turn: its UUID, its scan-ready form, and the name and entry
/// labels that name its Active entries in the app.
struct LoadedWorldBook {
    id: Uuid,
    name: String,
    /// Each entry's title and keys, in the book's list order.
    labels: Vec<(String, Vec<String>)>,
    runtime: RuntimeWorldBook,
}

impl LoadedWorldBook {
    fn new(id: Uuid, book: WorldBook) -> Self {
        let runtime = RuntimeWorldBook::from_worldbook(&book);
        Self {
            id,
            name: book.name,
            labels: book
                .entries
                .into_iter()
                .map(|entry| (entry.title, entry.keys))
                .collect(),
            runtime,
        }
    }

    /// The Active entry that entry `index` of the book is reported as.
    fn activation(&self, index: usize) -> Activation {
        let (title, keys) = &self.labels[index];
        Activation {
            book: self.id,
            book_name: self.name.clone(),
            entry: index,
            title: title.clone(),
            keys: keys.clone(),
        }
    }
}

/// An Active entry: a World book entry that a turn prompt injected, with what names it in the
/// app. None of it reaches the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activation {
    pub book: Uuid,
    pub book_name: String,
    /// The entry's position in its book's list.
    pub entry: usize,
    pub title: String,
    pub keys: Vec<String>,
}

/// A rendered turn prompt: the text to send and its Active entries in injection order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedPrompt {
    pub text: String,
    pub activations: Vec<Activation>,
}

/// The World books a turn prompt applies, read from the database.
struct RuntimeWorldBooks {
    /// The books that exist, in order, ready to scan.
    loaded: Vec<LoadedWorldBook>,
    /// The UUIDs with no book, which only a global entry of the config can hold.
    missing: Vec<Uuid>,
}

/// What a turn prompt reads from the database besides the session.
struct TurnReads {
    persona: Option<PersonaFile>,
    names: Option<RoleNames>,
    worldbooks: RuntimeWorldBooks,
    card_note: Option<AuthorNote>,
}

/// The World books `ids`, in order, ready to scan, and the UUIDs among them that name no book.
/// A book that exists but cannot be read is the error.
fn load_runtime_worldbooks(
    ids: &[Uuid],
    db: Option<&Database>,
) -> Result<RuntimeWorldBooks, DbError> {
    let _span = tracing::info_span!(
        "worldbook.runtime",
        phase = "hydrate",
        enabled_count = ids.len()
    )
    .entered();
    let mut books = RuntimeWorldBooks {
        loaded: Vec::new(),
        missing: Vec::new(),
    };
    let Some(db) = db else { return Ok(books) };
    for &id in ids {
        match optional(db.get_worldbook(id))? {
            Some(book) => books.loaded.push(LoadedWorldBook::new(id, book)),
            None => books.missing.push(id),
        }
    }
    Ok(books)
}

/// Scans all loaded worldbooks against recent messages and injects activated entries as system
/// messages at the appropriate depth positions in the message list. Entries are injected as
/// stored: the turn prompt's name pass fills their `{{char}}` and `{{user}}` with every other
/// message's. Returns the messages with the entries injected, and the entries as Active entries
/// in injection order: by order, ties in book order and then each book's list order.
fn inject_loaded_worldbook_entries(
    messages: &[&Message],
    worldbooks: &[LoadedWorldBook],
) -> (Vec<Message>, Vec<Activation>) {
    let msg_texts: Vec<&str> = messages.iter().map(|m| m.content.as_str()).collect();

    let mut all_activated: Vec<(&LoadedWorldBook, ActivatedEntry)> = worldbooks
        .iter()
        .flat_map(|wb| {
            adamantine_core::worldinfo::scan_runtime_entries(&wb.runtime, &msg_texts)
                .into_iter()
                .map(move |entry| (wb, entry))
        })
        .collect();

    let mut result: Vec<Message> = messages.iter().map(|m| (*m).clone()).collect();
    if all_activated.is_empty() {
        return (result, Vec::new());
    }

    all_activated.sort_by_key(|(_, e)| e.order);
    let activations = all_activated
        .iter()
        .map(|(wb, entry)| wb.activation(entry.index))
        .collect();

    let len = result.len();

    let mut insertions: Vec<(usize, usize, Message)> = all_activated
        .into_iter()
        .enumerate()
        .map(|(i, (_, entry))| {
            let pos = if entry.depth == 0 || entry.depth >= len {
                0
            } else {
                len - entry.depth
            };
            (pos, i, Message::new(Role::System, entry.content))
        })
        .collect();

    insertions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (pos, _, msg) in insertions {
        result.insert(pos, msg);
    }

    (result, activations)
}

/// The presets a turn's prompt is rendered with: the instruct preset frames it, the reasoning
/// preset, if any, ends it, and the Context preset's story string is its system block.
#[derive(Clone, Copy)]
pub struct TurnPresets<'a> {
    pub instruct: &'a InstructPreset,
    pub reasoning: Option<&'a ReasoningPreset>,
    pub context: &'a ContextPreset,
}

enum PromptEnd {
    NewReply,
    ContinueReply,
}

/// What the prompt of one chat turn is built from, read from the database once so it can be
/// rendered again with fewer messages while it is fitted to the context.
///
/// This is the 3.x chat's prompt: the visible branch from its last summary on, with the
/// activated World book entries and the card's and session's author's notes placed at their
/// depths, the names filled in, the prompt-send regex rules applied, and, once
/// [`Self::with_files`] allows it, `@` tokens that name a user message's own attachments
/// rewritten.
pub struct TurnPrompt {
    /// The visible branch from its last summary on, as stored.
    messages: Vec<Message>,
    system_prompt: Option<SegmentedText>,
    names: Option<RoleNames>,
    worldbooks: Vec<LoadedWorldBook>,
    /// The applying World book UUIDs that name no book, reported when the prompt is sent.
    missing_worldbooks: Vec<Uuid>,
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
    /// Reads what the turn's prompt needs for `session` from `db`. `global_worldbooks` are the
    /// World books the config applies to every session, and `regex` the stored rules. A World
    /// book UUID that names no book is skipped, and [`Self::fitted`] warns about it.
    /// The system block is rendered from `presets.context` and `system`, whose `persona` is
    /// replaced by the session's Persona, and its `{{char}}` and `{{user}}` are filled like the
    /// messages'. Errors when a card, persona or World book the prompt names exists but cannot be read.
    pub fn load(
        session: &Session,
        db: Option<&Database>,
        context: &ContextManager,
        global_worldbooks: &[Uuid],
        regex: &[RegexRule],
        presets: &TurnPresets<'_>,
        system: &SystemBlockInputs<'_>,
    ) -> Result<Self, DbError> {
        let persona = load_active_persona(session, db)?;
        let names = RoleNames::with_user(session, db, user_name(persona.as_ref()))?;
        let applying = crate::worldbooks::applying_ids(global_worldbooks, &session.worldbooks);
        let worldbooks = load_runtime_worldbooks(&applying, db)?;
        let card_note = load_active_card_author_note(session, db)?;
        let read = TurnReads {
            persona,
            names,
            worldbooks,
            card_note,
        };
        Ok(Self::assemble(
            session, context, read, regex, presets, system,
        ))
    }

    /// The prompt of the sample conversation's waiting turn, which names the sample character and
    /// persona and is read from nothing stored. `regex` are the stored rules.
    pub(crate) fn sample(regex: &[RegexRule], presets: &TurnPresets<'_>) -> Self {
        let card = sample_character();
        let persona = sample_persona();
        let names = RoleNames::new(card.name.clone(), persona.name.clone());
        let read = TurnReads {
            persona: Some(persona),
            names: Some(names),
            worldbooks: RuntimeWorldBooks {
                loaded: Vec::new(),
                missing: Vec::new(),
            },
            card_note: None,
        };
        let system = SystemBlockInputs {
            linked_prompt: SAMPLE_SYSTEM_PROMPT,
            card: Some(&card),
            persona: None,
            run_override: None,
        };
        let context = ContextManager::new(usize::MAX);
        Self::assemble(&sample_session(), &context, read, regex, presets, &system)
    }

    /// The prompt of `session` from what was read for it, with its system block rendered as
    /// [`Self::load`] says from `read`'s Persona.
    fn assemble(
        session: &Session,
        context: &ContextManager,
        read: TurnReads,
        regex: &[RegexRule],
        presets: &TurnPresets<'_>,
        system: &SystemBlockInputs<'_>,
    ) -> Self {
        let branch = session.tree.branch_path();
        let block = render_system_block(
            presets.context,
            &SystemBlockInputs {
                persona: read
                    .persona
                    .as_ref()
                    .map(|persona| persona.persona.as_str()),
                ..*system
            },
        );
        let system_prompt = match &read.names {
            Some(names) => block.map(|block| block.map_text(|text| names.fill(text))),
            None => block,
        };
        Self {
            messages: context
                .summary_aware_path(&branch)
                .into_iter()
                .cloned()
                .collect(),
            system_prompt,
            names: read.names,
            worldbooks: read.worldbooks.loaded,
            missing_worldbooks: read.worldbooks.missing,
            card_note: read.card_note,
            session_note: session.author_note.clone(),
            rules: crate::regex_rules::compile(regex),
            instruct_preset: presets.instruct.clone(),
            reasoning_preset: presets.reasoning.cloned(),
            end: PromptEnd::NewReply,
            rewrites_file_references: false,
        }
    }

    /// The prompt under the `[files]` settings `files`. While attachments are enabled, a user
    /// message's `@` token whose basename matches one of the file snapshots directly above that
    /// message is sent as `[basename]`; otherwise, and until this is called, every message is
    /// sent with its `@` text as stored.
    pub fn with_files(mut self, files: &FilesConfig) -> Self {
        self.rewrites_file_references = files.enabled;
        self
    }

    /// Replaces the session note for this turn. `None` clears it for the turn.
    pub(crate) fn with_session_note(mut self, note: Option<AuthorNote>) -> Self {
        self.session_note = note;
        self
    }

    pub(crate) fn continuing(mut self) -> Self {
        self.end = PromptEnd::ContinueReply;
        self
    }

    /// The prompt with as few of the oldest messages left out as makes it fit in `token_limit`
    /// tokens counted by `counter`. A summary is never left out, nor the newest message, so the
    /// prompt can still be over the limit. When the tokens cannot be counted the whole prompt is
    /// sent, as 3.x did, and the failure is logged. Its Active entries are those of this render,
    /// never of the renders tried while fitting it.
    ///
    /// This is the render a turn sends, so each applying World book UUID that names no book is
    /// warned about here: loading a prompt to count it or to decide on condensing warns nothing.
    pub async fn fitted(&self, counter: &TokenCounter, token_limit: usize) -> RenderedPrompt {
        for id in &self.missing_worldbooks {
            tracing::warn!(%id, "worldbook.missing");
        }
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
            fits_within(counter, token_limit, self.render(k).text)
        })
        .await
    }

    fn droppable(&self) -> usize {
        let refs: Vec<&Message> = self.messages.iter().collect();
        droppable_count(&refs)
    }

    /// The prompt with the `dropped` oldest messages other than summaries left out, and the
    /// World book entries it injects.
    pub fn render(&self, dropped: usize) -> RenderedPrompt {
        let (segments, activations) = self.render_segments(dropped);
        RenderedPrompt {
            text: segments.to_string(),
            activations,
        }
    }

    /// As [`Self::render`], with the text the presets contribute marked as theirs.
    pub fn render_segments(&self, dropped: usize) -> (SegmentedText, Vec<Activation>) {
        let refs: Vec<&Message> = self.messages.iter().collect();
        let kept = drop_oldest_non_summary(&refs, dropped);
        let mut attachments = attached_basenames(&kept).into_iter();
        let (with_lore, activations) = inject_loaded_worldbook_entries(&kept, &self.worldbooks);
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
        let segments = match self.end {
            PromptEnd::NewReply => {
                let mut rendered = self
                    .instruct_preset
                    .render_segments(&outgoing_refs, self.system_prompt.as_ref());
                if let Some(preset) = &self.reasoning_preset {
                    rendered.push_preset(&preset.prefix);
                }
                rendered
            }
            PromptEnd::ContinueReply => self
                .instruct_preset
                .render_continuation_segments(&outgoing_refs, self.system_prompt.as_ref()),
        };
        (segments, activations)
    }

    /// `reply`, the whole text of an assistant reply, as it is stored: rewritten by the prompt
    /// receive rules. Every path that stores a reply calls this once, never on a reply already
    /// stored.
    pub(crate) fn received_reply<'a>(&self, reply: &'a str) -> std::borrow::Cow<'a, str> {
        regex_rules::apply(&self.rules, Scope::PromptRecv, Role::Assistant, reply)
    }

    /// `message` as it is sent: rewritten by the prompt-send rules and, for a user message whose
    /// own attachments are `attached`, with the `@` tokens that name them rewritten.
    fn outgoing(&self, message: Message, attached: &[String]) -> Message {
        let ruled = regex_rules::apply(
            &self.rules,
            Scope::PromptSend,
            message.role,
            &message.content,
        )
        .into_owned();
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
    use adamantine_core::config::FilesConfig;
    use adamantine_core::files::build_snapshot_body;
    use adamantine_core::preset::builtin_context_presets;
    use adamantine_core::worldinfo::Entry;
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

    fn default_context() -> ContextPreset {
        builtin_context_presets().remove(0).preset
    }

    #[test]
    fn completion_prompt_ends_with_the_reasoning_prefix() {
        let session = session_with_user_message("hello there");
        let reasoning = ReasoningPreset {
            name: "test".to_owned(),
            prefix: "<think>\n".to_owned(),
            suffix: "\n</think>".to_owned(),
        };

        let prompt = TurnPrompt::load(
            &session,
            None,
            &ContextManager::new(4096),
            &[],
            &[],
            &TurnPresets {
                instruct: &InstructPreset::default(),
                reasoning: Some(&reasoning),
                context: &default_context(),
            },
            &SystemBlockInputs::default(),
        )
        .expect("prompt loads")
        .render(0)
        .text;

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
            &TurnPresets {
                instruct: &InstructPreset::default(),
                reasoning: None,
                context: &default_context(),
            },
            &SystemBlockInputs::default(),
        )
        .expect("prompt loads")
        .with_files(files)
        .render(0)
        .text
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
            &TurnPresets {
                instruct: &InstructPreset::default(),
                reasoning: None,
                context: &default_context(),
            },
            &SystemBlockInputs::default(),
        )
        .expect("prompt loads")
        .with_files(&FilesConfig::default());

        let fitted = prompt.render(1).text;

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

        let error = TurnPrompt::load(
            &session,
            Some(&db),
            &ContextManager::new(4096),
            &[],
            &[],
            &TurnPresets {
                instruct: &InstructPreset::default(),
                reasoning: None,
                context: &default_context(),
            },
            &SystemBlockInputs::default(),
        )
        .err()
        .expect("the unreadable persona is reported");

        assert!(matches!(error, DbError::Query { .. }), "{error:?}");
    }

    #[test]
    fn the_system_block_names_the_roles_only_in_a_character_session() {
        let (_dir, db) = database();
        let card = CharacterCard {
            name: "Ada".to_owned(),
            personality: "Curious".to_owned(),
            ..CharacterCard::default()
        };
        db.insert_character("ada", &card).expect("card is stored");
        let context = ContextPreset {
            story_string: "{{char}}'s personality: {{personality}}. Talk to {{user}}.".to_owned(),
            ..ContextPreset::default()
        };
        let prompt = |session: &Session, card| {
            TurnPrompt::load(
                session,
                Some(&db),
                &ContextManager::new(4096),
                &[],
                &[],
                &TurnPresets {
                    instruct: &InstructPreset::default(),
                    reasoning: None,
                    context: &context,
                },
                &SystemBlockInputs {
                    card,
                    ..SystemBlockInputs::default()
                },
            )
            .expect("prompt loads")
            .render(0)
            .text
        };

        let named = prompt(&character_session("ada", None), Some(&card));
        let plain = prompt(&Session::default(), None);

        assert!(
            named.contains("Ada's personality: Curious. Talk to User."),
            "{named}"
        );
        assert!(
            plain.contains("{{char}}'s personality: . Talk to {{user}}."),
            "{plain}"
        );
    }

    fn constant(title: &str, order: i64, enabled: bool) -> Entry {
        Entry {
            title: title.to_owned(),
            content: format!("{title}-LORE"),
            constant: true,
            enabled,
            order,
            ..Entry::blank()
        }
    }

    #[test]
    fn the_active_entries_are_listed_in_injection_order_by_their_place_in_the_book() {
        let (_dir, db) = database();
        let global = db
            .insert_worldbook(&WorldBook {
                name: "Global".to_owned(),
                entries: vec![
                    constant("Off", 1, false),
                    constant("Tie in global", 5, true),
                    constant("First", 1, true),
                ],
            })
            .expect("book is stored");
        let own = db
            .insert_worldbook(&WorldBook {
                name: "Own".to_owned(),
                entries: vec![constant("Tie in own", 5, true)],
            })
            .expect("book is stored");
        let session = Session {
            worldbooks: vec![own],
            ..session_with_user_message("hello")
        };

        let rendered = TurnPrompt::load(
            &session,
            Some(&db),
            &ContextManager::new(4096),
            &[global],
            &[],
            &TurnPresets {
                instruct: &InstructPreset::default(),
                reasoning: None,
                context: &default_context(),
            },
            &SystemBlockInputs::default(),
        )
        .expect("prompt loads")
        .render(0);

        let listed: Vec<(&str, Uuid, usize)> = rendered
            .activations
            .iter()
            .map(|active| (active.title.as_str(), active.book, active.entry))
            .collect();
        assert_eq!(
            listed,
            [
                ("First", global, 2),
                ("Tie in global", global, 1),
                ("Tie in own", own, 0)
            ]
        );
        assert!(!rendered.text.contains("Off-LORE"), "{}", rendered.text);
    }

    #[test]
    fn injected_entries_and_notes_never_shift_which_files_a_user_message_names() {
        let (_dir, db) = database();
        let lore = Entry {
            depth: 1,
            ..constant("Between", 1, true)
        };
        let book = db
            .insert_worldbook(&WorldBook {
                name: "Book".to_owned(),
                entries: vec![lore],
            })
            .expect("book is stored");
        let mut session = Session {
            worldbooks: vec![book],
            author_note: Some(AuthorNote {
                text: "NOTE".to_owned(),
                depth: 3,
                at_top: false,
            }),
            ..Session::default()
        };
        for message in [
            Message::new(Role::System, build_snapshot_body("notes.md", "the notes")),
            Message::new(Role::User, "first @notes.md @plan.md".to_owned()),
            Message::new(Role::Assistant, "Read them.".to_owned()),
            Message::new(Role::System, build_snapshot_body("plan.md", "the plan")),
            Message::new(Role::User, "second @notes.md @plan.md".to_owned()),
        ] {
            session.tree.push(session.tree.head(), message);
        }

        let prompt = TurnPrompt::load(
            &session,
            Some(&db),
            &ContextManager::new(4096),
            &[],
            &[],
            &TurnPresets {
                instruct: &InstructPreset::default(),
                reasoning: None,
                context: &default_context(),
            },
            &SystemBlockInputs::default(),
        )
        .expect("prompt loads")
        .with_files(&FilesConfig::default())
        .render(0)
        .text;

        let note = prompt.find("NOTE").expect("the note is injected");
        let lore = prompt.find("Between-LORE").expect("the entry is injected");
        let plan = prompt.find("<<<FILE plan.md>>>").expect("the plan is sent");
        let second = prompt.find("second").expect("the second message is sent");
        assert!(note < plan && plan < lore && lore < second, "{prompt}");
        assert!(prompt.contains("first [notes.md] @plan.md"), "{prompt}");
        assert!(prompt.contains("second @notes.md [plan.md]"), "{prompt}");
    }
}
