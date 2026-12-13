//! System prompt assembly, worldbook hydration and injection, template substitution, and the
//! chat turn's prompt fitted to the context.

use std::collections::{HashMap, HashSet};

use adamantine_core::author_note::{AuthorNote, inject_author_notes};
use adamantine_core::character::{CharacterCard, CharacterId};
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

/// The card of the session's single character, live or deleted: a deleted character's card
/// carries its name and no content. `None` for a session without a single character or without a
/// database. Errors when the card cannot be read.
pub fn session_card(
    session: &Session,
    db: Option<&Database>,
) -> Result<Option<CharacterCard>, DbError> {
    let (Some(character), Some(db)) = (session.character(), db) else {
        return Ok(None);
    };
    db.load_character(character).map(Some)
}

const CHAR_PLACEHOLDER: &str = "{{char}}";

/// The character and persona names that fill `{{char}}` and `{{user}}` in a session's
/// messages. They are read when the messages are shown or sent, so a greeting stored as the card
/// wrote it reads right and follows a later change of persona.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleNames {
    /// `None` leaves `{{char}}` as typed, as a group does where no character is speaking.
    character: Option<String>,
    user: String,
}

impl RoleNames {
    pub fn new(character: impl Into<String>, user: impl Into<String>) -> Self {
        Self {
            character: Some(character.into()),
            user: user.into(),
        }
    }

    /// The names of a message no character speaks in a group: `{{user}}` is `user` and
    /// `{{char}}` is left as typed.
    pub fn without_character(user: impl Into<String>) -> Self {
        Self {
            character: None,
            user: user.into(),
        }
    }

    /// The names of the sample conversation's character and persona.
    pub(crate) fn sample() -> Self {
        Self::new(sample_character().name, sample_persona().name)
    }

    /// The names of `session`'s current character and persona, or `None` for a session with no
    /// character or with a deleted character, whose messages keep their placeholders raw. The
    /// character is named by the name stored for it, and a persona that no longer exists as the
    /// unnamed user. Errors when either cannot be read.
    pub fn of(session: &Session, db: &Database) -> Result<Option<Self>, DbError> {
        let Some(character) = session.character() else {
            return Ok(None);
        };
        let character = db.resolve_character(character)?;
        if character.deleted {
            return Ok(None);
        }
        Ok(Some(Self::new(
            character.name,
            persona_name(session, Some(db))?,
        )))
    }

    pub fn fill(&self, text: &str) -> String {
        // Filling `{{char}}` with itself leaves it as typed: the fill never rescans what it wrote.
        let character = self.character.as_deref().unwrap_or(CHAR_PLACEHOLDER);
        apply_template_vars(text, character, &self.user)
    }
}

/// The name that fills `{{char}}` for the session's single character: the name on `card`, the
/// card the turn renders, else the name stored for the character. `None` for a session without a
/// single character, one whose card is neither given nor stored, or one whose character is a
/// deleted character. Errors when the stored name cannot be read.
fn solo_character_name(
    session: &Session,
    db: Option<&Database>,
    card: Option<&CharacterCard>,
) -> Result<Option<String>, DbError> {
    match (session.character(), card, db) {
        (None, _, _) | (Some(_), None, None) => Ok(None),
        (Some(_), Some(card), _) => Ok(Some(card.name.clone())),
        (Some(character), None, Some(db)) => {
            let character = db.resolve_character(character)?;
            Ok((!character.deleted).then_some(character.name))
        }
    }
}

/// The name of the session's persona, or the unnamed user's when it has none.
pub(crate) fn persona_name(session: &Session, db: Option<&Database>) -> Result<String, DbError> {
    Ok(user_name(load_active_persona(session, db)?.as_ref()))
}

/// The name of `persona`, or the unnamed user's for none or one without a name.
pub(crate) fn user_name(persona: Option<&PersonaFile>) -> String {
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
pub(crate) fn rendered_branch(session: &Session, db: &Database) -> Result<Vec<Message>, DbError> {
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
    /// The name of each character who recorded a reply on the branch, for a group turn.
    reply_speakers: Option<HashMap<CharacterId, String>>,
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
/// messages at the appropriate depth positions in the message list. The keys are matched against
/// `scanned`, each message's text as the prompt sends it, with its names filled. Entries are
/// injected as stored: the turn prompt's name pass fills their `{{char}}` and `{{user}}` with
/// every other message's. Returns the messages with the entries injected, and the entries as
/// Active entries in injection order: by order, ties in book order and then each book's list
/// order.
fn inject_loaded_worldbook_entries(
    messages: &[&Message],
    scanned: &[String],
    worldbooks: &[LoadedWorldBook],
) -> (Vec<Message>, Vec<Activation>) {
    let msg_texts: Vec<&str> = scanned.iter().map(String::as_str).collect();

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
/// depths, then the speaking character's post-history instructions, the names filled in, the
/// prompt-send regex rules applied, and, once [`Self::with_files`] allows it, `@` tokens that
/// name a user message's own attachments rewritten.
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
    /// The speaking character's post-history instructions with `{{char}}` and `{{user}}` filled,
    /// sent after the branch path and before the reply prefix. `None` when they are blank.
    post_history: Option<String>,
    /// What a group turn adds. `None` outside a group.
    group: Option<GroupVoices>,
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
    /// messages'. Errors when a card, persona or World book the prompt names exists but cannot be
    /// read.
    ///
    /// When `system.group` is set the prompt is a group turn's, spoken by `system.card`:
    /// `{{char}}` is the speaker's name, the speaker's card author's note applies, each reply on
    /// the branch that records its speaker is sent after that speaker's name and `: `, and the
    /// prompt ends with the speaker's name and `: `, which opens the reply. A group turn needs
    /// `db` to name the replies' speakers: without it the turn is refused with
    /// [`DbError::DatabaseNotAvailable`].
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
        let user = user_name(persona.as_ref());
        let applying = crate::worldbooks::applying_ids(global_worldbooks, &session.worldbooks);
        let worldbooks = load_runtime_worldbooks(&applying, db)?;
        let read = match system.group {
            Some(_) => TurnReads {
                names: system.card.map(|card| RoleNames::new(&card.name, user)),
                card_note: system.card.and_then(|card| card.author_note.clone()),
                reply_speakers: Some(reply_speakers(
                    session,
                    db.ok_or(DbError::DatabaseNotAvailable {
                        operation: "naming a group's reply speakers",
                    })?,
                )?),
                persona,
                worldbooks,
            },
            None => TurnReads {
                names: solo_character_name(session, db, system.card)?
                    .map(|character| RoleNames::new(character, user)),
                card_note: load_active_card_author_note(session, db)?,
                reply_speakers: None,
                persona,
                worldbooks,
            },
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
        let read = TurnReads {
            persona: Some(persona),
            names: Some(RoleNames::sample()),
            worldbooks: RuntimeWorldBooks {
                loaded: Vec::new(),
                missing: Vec::new(),
            },
            card_note: None,
            reply_speakers: None,
        };
        let system = SystemBlockInputs {
            linked_prompt: SAMPLE_SYSTEM_PROMPT,
            card: Some(&card),
            group: None,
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
        let user = user_name(read.persona.as_ref());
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
        let group = read
            .reply_speakers
            .map(|reply_speakers| GroupVoices::new(reply_speakers, system, &user));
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
            post_history: system
                .card
                .and_then(|card| post_history_instructions(card, &user)),
            group,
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

    /// The prompt with the group nudge `template`, `{{char}}` and `{{user}}` filled, sent after the
    /// post-history instructions. A blank template sends none, and outside a group turn it changes
    /// nothing.
    pub(crate) fn with_nudge(mut self, template: &str) -> Self {
        let nudge = (!template.trim().is_empty()).then(|| self.named(template));
        if let Some(group) = &mut self.group {
            group.nudge = nudge;
        }
        self
    }

    /// The text that opens the reply in the prompt, and that the reply is shown after: the
    /// speaker's name and `: ` in a group turn, else nothing.
    pub(crate) fn reply_prefix(&self) -> &str {
        self.group
            .as_ref()
            .map_or("", |group| group.reply_prefix.as_str())
    }

    /// What ends the reply: the instruct preset's stop strings and, in a group turn, each other
    /// member's name and the Persona's, each as `Name:` and `[Name]:` at the start of a line.
    pub(crate) fn stop_sequences(&self) -> Vec<String> {
        let mut stops = self.instruct_preset.stop_tokens();
        if let Some(group) = &self.group {
            stops.extend(
                group
                    .stop_names
                    .iter()
                    .flat_map(|name| [format!("\n{name}:"), format!("\n[{name}]:")]),
            );
        }
        stops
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
        let scanned: Vec<String> = kept
            .iter()
            .map(|message| self.named(&message.content))
            .collect();
        let (with_lore, activations) =
            inject_loaded_worldbook_entries(&kept, &scanned, &self.worldbooks);
        let mut named: Vec<Message> = with_lore
            .into_iter()
            .map(|message| Message {
                content: self.named(&message.content),
                ..message
            })
            .collect();
        inject_author_notes(
            &mut named,
            self.card_note.as_ref(),
            self.session_note.as_ref(),
        );
        if let Some(instructions) = &self.post_history {
            let at = match self.end {
                PromptEnd::NewReply => named.len(),
                // The reply being continued is the reply prefix, so the instructions go before it.
                PromptEnd::ContinueReply => named.len().saturating_sub(1),
            };
            named.insert(at, Message::new(Role::System, instructions.clone()));
        }
        if let (PromptEnd::NewReply, Some(nudge)) = (
            &self.end,
            self.group.as_ref().and_then(|group| group.nudge.as_ref()),
        ) {
            named.push(Message::new(Role::System, nudge.clone()));
        }
        // World book entries, author's notes and post-history instructions are system messages,
        // so the user messages keep their order and pair up with `attachments`.
        let outgoing: Vec<Message> = named
            .into_iter()
            .map(|message| {
                let attached = match message.role {
                    Role::User => attachments.next().unwrap_or_default(),
                    _ => Vec::new(),
                };
                let sent = self.outgoing(message, &attached);
                match &self.group {
                    Some(group) => group.named_reply(sent),
                    None => sent,
                }
            })
            .collect();
        let outgoing_refs: Vec<&Message> = outgoing.iter().collect();
        let segments = match self.end {
            PromptEnd::NewReply => {
                let mut rendered = self
                    .instruct_preset
                    .render_segments(&outgoing_refs, self.system_prompt.as_ref());
                rendered.push_content(self.reply_prefix());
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

    /// `text` with `{{char}}` and `{{user}}` filled, or as it is in a session whose placeholders
    /// stay raw.
    fn named(&self, text: &str) -> String {
        match &self.names {
            Some(names) => names.fill(text),
            None => text.to_owned(),
        }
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

/// What a group turn's prompt adds to a solo turn's: who each reply on the branch is from, the
/// nudge, the reply prefix, and the names that end the reply.
struct GroupVoices {
    /// The name of each character who recorded a reply on the branch, by card UUID.
    reply_speakers: HashMap<CharacterId, String>,
    /// The filled nudge, `None` when it is blank.
    nudge: Option<String>,
    /// The speaker's name and `: `.
    reply_prefix: String,
    /// Every other member's name and the Persona's.
    stop_names: Vec<String>,
}

impl GroupVoices {
    /// The voices of a group turn spoken by `system.card` to `user`. The speaker is told from
    /// the other members by name, which the cast keeps unique.
    fn new(
        reply_speakers: HashMap<CharacterId, String>,
        system: &SystemBlockInputs<'_>,
        user: &str,
    ) -> Self {
        let speaker = system.card.map_or("", |card| card.name.as_str());
        let members = system.group.map_or(&[][..], |group| group.members);
        Self {
            reply_speakers,
            nudge: None,
            reply_prefix: format!("{speaker}: "),
            stop_names: members
                .iter()
                .map(|card| card.name.clone())
                .filter(|name| name != speaker)
                .chain([user.to_owned()])
                .collect(),
        }
    }

    /// `message` as the prompt's history sends it: a reply that records its speaker after the
    /// speaker's name and `: `, which the stored reply leaves out.
    fn named_reply(&self, message: Message) -> Message {
        match message
            .speaker
            .as_ref()
            .and_then(|id| self.reply_speakers.get(id))
        {
            Some(name) if message.role == Role::Assistant => Message {
                content: format!("{name}: {}", message.content),
                ..message
            },
            _ => message,
        }
    }
}

/// The stored name of each character who recorded a reply on `session`'s branch, live or deleted.
/// Errors when one cannot be read.
fn reply_speakers(
    session: &Session,
    db: &Database,
) -> Result<HashMap<CharacterId, String>, DbError> {
    let mut names = HashMap::new();
    for message in session.tree.branch_path() {
        if let Some(id) = &message.speaker
            && !names.contains_key(id)
        {
            names.insert(id.clone(), db.load_character_name(id)?);
        }
    }
    Ok(names)
}

/// `card`'s post-history instructions as `card`'s character says them to `user`, or `None` when
/// they hold nothing but whitespace.
fn post_history_instructions(card: &CharacterCard, user: &str) -> Option<String> {
    (!card.post_history_instructions.trim().is_empty())
        .then(|| apply_template_vars(&card.post_history_instructions, &card.name, user))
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

#[cfg(test)]
mod tests {
    use super::*;
    use adamantine_core::character::CharacterCard;
    use adamantine_core::character::CharacterId;
    use adamantine_core::config::FilesConfig;
    use adamantine_core::files::build_snapshot_body;
    use adamantine_core::group_chat::CharacterAttachment;
    use adamantine_core::persona::PersonaId;
    use adamantine_core::preset::builtin_context_presets;
    use adamantine_core::system_block::GroupCast;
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

    fn character_session(character: &CharacterId, persona: Option<&PersonaId>) -> Session {
        Session {
            characters: vec![CharacterAttachment::new(character.clone())],
            persona: persona.cloned(),
            ..Session::default()
        }
    }

    fn store_card(db: &Database, card: &CharacterCard) -> CharacterId {
        db.insert_character(card).expect("card is stored")
    }

    fn named_card(name: &str) -> CharacterCard {
        CharacterCard {
            name: name.to_owned(),
            ..CharacterCard::default()
        }
    }

    #[test]
    fn a_persona_that_is_not_stored_falls_back_to_the_unnamed_user() {
        let (_dir, db) = database();
        let ada = store_card(&db, &named_card("Ada"));
        let session = character_session(&ada, Some(&PersonaId::generate()));

        let names = RoleNames::of(&session, &db)
            .expect("a missing persona is not an error")
            .expect("a character session has names");

        assert_eq!(names.fill("{{char}} and {{user}}"), "Ada and User");
    }

    #[test]
    fn the_message_authors_name_the_roles_as_role_names_does() {
        let (_dir, db) = database();
        let ada = store_card(&db, &named_card("Ada Lovelace"));
        let charles = db
            .insert_persona(&adamantine_core::persona::PersonaFile {
                name: "Charles".to_owned(),
                persona: String::new(),
            })
            .expect("persona is stored");

        for session in [
            Session::default(),
            character_session(&ada, None),
            character_session(&ada, Some(&charles)),
            character_session(&ada, Some(&PersonaId::generate())),
        ] {
            let authors = crate::message_header::MessageAuthors::of(&session, &db)
                .expect("the authors are read");

            assert_eq!(
                authors.role_names(Role::Assistant, None),
                RoleNames::of(&session, &db).expect("the names are read"),
                "{session:?}"
            );
        }
    }

    #[test]
    fn a_deleted_character_leaves_the_name_placeholders_raw() {
        let (_dir, mut db) = database();
        let ada = store_card(&db, &named_card("Ada"));
        db.delete_character(&ada).expect("the card is deleted");
        let session = character_session(&ada, None);

        assert_eq!(
            RoleNames::of(&session, &db).expect("the name is read"),
            None
        );
        assert_eq!(
            crate::message_header::MessageAuthors::of(&session, &db)
                .expect("the authors are read")
                .role_names(Role::Assistant, None),
            None
        );
        assert_eq!(
            solo_character_name(&session, Some(&db), None).expect("the name is read"),
            None
        );
    }

    #[test]
    fn a_card_whose_content_cannot_be_read_is_still_named_by_its_stored_name() {
        let (_dir, db) = database();
        let ada = store_card(&db, &named_card("Ada"));
        db.execute_batch("UPDATE characters SET alternate_greetings = 'not json'")
            .expect("card is corrupted");
        let session = character_session(&ada, None);

        let names = RoleNames::of(&session, &db)
            .expect("the name is read")
            .expect("a character session has names");

        assert_eq!(names.fill("{{char}}"), "Ada");
    }

    #[test]
    fn a_persona_that_cannot_be_read_is_reported_instead_of_left_out() {
        let (_dir, db) = database();
        let ada = store_card(&db, &named_card("Ada"));
        db.execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE personas;")
            .expect("personas table is dropped");
        let session = character_session(&ada, Some(&PersonaId::generate()));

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
    fn a_group_turn_without_a_database_is_refused() {
        let members = [named_card("Ada"), named_card("Bob")];

        let error = TurnPrompt::load(
            &Session::default(),
            None,
            &ContextManager::new(4096),
            &[],
            &[],
            &TurnPresets {
                instruct: &InstructPreset::default(),
                reasoning: None,
                context: &default_context(),
            },
            &SystemBlockInputs {
                card: members.first(),
                group: Some(GroupCast {
                    members: &members,
                    scenario: None,
                }),
                ..SystemBlockInputs::default()
            },
        )
        .err()
        .expect("a group turn names its replies' speakers from the database");

        assert!(
            matches!(
                error,
                DbError::DatabaseNotAvailable {
                    operation: "naming a group's reply speakers"
                }
            ),
            "{error:?}"
        );
    }

    #[test]
    fn the_system_block_names_the_roles_only_in_a_character_session() {
        let (_dir, db) = database();
        let card = CharacterCard {
            name: "Ada".to_owned(),
            personality: "Curious".to_owned(),
            ..CharacterCard::default()
        };
        let ada = store_card(&db, &card);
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

        let named = prompt(&character_session(&ada, None), Some(&card));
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

    fn framed_instruct() -> InstructPreset {
        InstructPreset {
            input_sequence: "<U>".to_owned(),
            input_suffix: "</U>".to_owned(),
            output_sequence: "<A>".to_owned(),
            output_suffix: "</A>".to_owned(),
            system_sequence: "<S>".to_owned(),
            system_suffix: "</S>".to_owned(),
            ..InstructPreset::default()
        }
    }

    fn card_with_instructions(name: &str, instructions: &str) -> CharacterCard {
        CharacterCard {
            post_history_instructions: instructions.to_owned(),
            ..named_card(name)
        }
    }

    /// The prompt for `session` as a turn builds it, with the reply prefix `<think>` and no system
    /// block, so the text after the branch path is only what this ticket orders.
    fn turn_prompt(session: &Session, db: &Database, card: Option<&CharacterCard>) -> TurnPrompt {
        let context = ContextPreset {
            story_string: String::new(),
            ..ContextPreset::default()
        };
        let reasoning = ReasoningPreset {
            name: "test".to_owned(),
            prefix: "<think>".to_owned(),
            suffix: String::new(),
        };
        TurnPrompt::load(
            session,
            Some(db),
            &ContextManager::new(4096),
            &[],
            &[],
            &TurnPresets {
                instruct: &framed_instruct(),
                reasoning: Some(&reasoning),
                context: &context,
            },
            &SystemBlockInputs {
                card,
                ..SystemBlockInputs::default()
            },
        )
        .expect("prompt loads")
    }

    fn solo_session(character: &CharacterId) -> Session {
        Session {
            characters: vec![CharacterAttachment::new(character.clone())],
            ..session_with_user_message("hello")
        }
    }

    #[test]
    fn post_history_instructions_sit_between_the_branch_path_and_the_reply_prefix() {
        let (_dir, db) = database();
        let ada = store_card(
            &db,
            &card_with_instructions("Ada", "Stay in character as {{char}}, talking to {{user}}."),
        );
        let session = solo_session(&ada);
        let card = session_card(&session, Some(&db)).expect("card is read");

        let text = turn_prompt(&session, &db, card.as_ref()).render(0).text;

        assert_eq!(
            text,
            "<U>hello</U><S>Stay in character as Ada, talking to User.</S><A><think>"
        );
    }

    #[test]
    fn a_continued_reply_follows_the_instructions_as_the_reply_prefix() {
        let (_dir, db) = database();
        let ada = store_card(&db, &card_with_instructions("Ada", "Stay in character."));
        let mut session = solo_session(&ada);
        session.tree.push(
            session.tree.head(),
            Message::new(Role::Assistant, "Hi, I".to_owned()),
        );
        let card = session_card(&session, Some(&db)).expect("card is read");

        let text = turn_prompt(&session, &db, card.as_ref())
            .continuing()
            .render(0)
            .text;

        assert_eq!(text, "<U>hello</U><S>Stay in character.</S><A>Hi, I");
    }

    #[test]
    fn blank_post_history_instructions_leave_the_prompt_as_it_was() {
        let (_dir, db) = database();
        let render = |name: &str, instructions: &str| {
            let ada = store_card(&db, &card_with_instructions(name, instructions));
            let session = solo_session(&ada);
            let card = session_card(&session, Some(&db)).expect("card is read");
            turn_prompt(&session, &db, card.as_ref()).render(0).text
        };

        let empty = render("Ada", "");
        let whitespace = render("Bea", " \n\t");

        assert_eq!(empty, "<U>hello</U><A><think>");
        assert_eq!(whitespace, empty);
    }
}
