//! Listing, creating, forking, renaming, deleting and opening stored sessions. Every operation is
//! persisted before it returns.

use std::collections::HashMap;
use std::time::SystemTime;

use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::persona::PersonaId;
use adamantine_core::session::{NodeId, Role, Session, generate_session_id};
use adamantine_core::text::error_chain;
use adamantine_storage::db::{Database, LastMessage};
use adamantine_storage::{DbError, ObjectKind};
use chrono::{DateTime, FixedOffset, Local, TimeZone};
use markdown::mdast::Node;
use markdown::{ParseOptions, to_mdast};
use thiserror::Error;
use uuid::Uuid;

use crate::characters::{character_picture_key, require_character, start_with_greetings};
use crate::display::DisplaySettings;
use crate::group_cast::{CastError, validate_cast};
use crate::prompt::{RoleNames, persona_name};

/// The most of a preview that is kept, which is more than a row can show and spares it laying
/// out a long unbroken reply.
const PREVIEW_CHARS: usize = 200;

/// Who a preview names as the speaker of the user's messages.
const USER_SPEAKER: &str = "You";
/// Who a preview names as the speaker of a reply in a session without a character.
const ASSISTANT_SPEAKER: &str = "Assistant";

/// A role a chat fixes when it is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatRole {
    Character,
    Persona,
}

impl std::fmt::Display for ChatRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Character => "character",
            Self::Persona => "persona",
        })
    }
}

#[derive(Debug, Error)]
pub enum SessionStoreError {
    #[error("a session name cannot be empty")]
    EmptyName,
    #[error("session not found: {id}")]
    NotFound { id: String },
    #[error("message {node_id} does not exist in session {session_id}")]
    MessageNotFound { session_id: String, node_id: NodeId },
    #[error("character not found: {id}")]
    CharacterNotFound { id: CharacterId },
    #[error("persona not found: {id}")]
    PersonaNotFound { id: PersonaId },
    #[error(
        "the {role} of session {id} is chosen when the chat is created and still exists, so it \
         cannot be changed; start a new chat to use another {role}"
    )]
    RoleLocked { id: String, role: ChatRole },
    #[error("session {id} is not a group chat, so it has no cast to edit")]
    NotAGroup { id: String },
    #[error(transparent)]
    Cast(#[from] CastError),
    #[error("session storage failed")]
    Storage(#[source] DbError),
}

impl From<DbError> for SessionStoreError {
    fn from(error: DbError) -> Self {
        match error {
            DbError::SessionNotFound { id } => Self::NotFound { id },
            DbError::MessageNotFound {
                session_id,
                node_id,
            } => Self::MessageNotFound {
                session_id,
                node_id,
            },
            DbError::NotFound {
                kind: ObjectKind::Character,
                id,
            } => Self::CharacterNotFound {
                id: CharacterId::from_uuid(id),
            },
            DbError::NotFound {
                kind: ObjectKind::Persona,
                id,
            } => Self::PersonaNotFound {
                id: PersonaId::from_uuid(id),
            },
            other => Self::Storage(other),
        }
    }
}

/// A group's cast as the session list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedCast {
    /// The first two members, in cast order.
    pub first: [ListedMember; 2],
    /// How many members the cast has besides those two.
    pub others: usize,
}

/// A cast member as the session list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedMember {
    pub id: CharacterId,
    /// `None` when even the stored name cannot be read.
    pub name: Option<String>,
    /// A content key for the member's picture, if present.
    pub picture_key: Option<String>,
}

/// One row of the session list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub name: String,
    /// The name stored for the solo character. `None` for a session with no character or a
    /// group, or when the name cannot be read.
    pub character: Option<String>,
    /// The solo character.
    pub character_id: Option<CharacterId>,
    /// A content key for the solo character's picture, if present.
    pub character_picture_key: Option<String>,
    /// A group's cast as its row shows it. `None` for any other session.
    pub cast: Option<ListedCast>,
    /// Who sent the last message and the first line of its text as the chat shows it, without
    /// the Markdown formatting marks: `Mira: The lamp flickers.` or `You: Then I flip the
    /// table.` `None` for a session with no message, or one whose last message shows no text.
    pub preview: Option<String>,
    /// RFC 3339 timestamp of the last message, if the session has one.
    pub last_message_at: Option<String>,
    /// Whether the session's Branch path holds a message, so there is a conversation to export.
    pub has_branch_path: bool,
    /// RFC 3339 timestamp of the last change to the session.
    pub last_activity: String,
    age_timestamp: Option<DateTime<FixedOffset>>,
}

impl SessionSummary {
    /// How long ago the last message was sent, or the session last changed where it has no
    /// message: `now`, `5m`, `2h` or `3d`, and `?` when the stored timestamp cannot be read.
    pub fn age_label(&self) -> String {
        self.age_label_at(&Local::now())
    }

    fn age_label_at<Tz: TimeZone>(&self, now: &DateTime<Tz>) -> String {
        self.age_timestamp.as_ref().map_or_else(
            || "?".to_owned(),
            |sent| age_between(&sent.with_timezone(&now.timezone()), now),
        )
    }
}

/// How long ago `sent` was, in the format of [`SessionSummary::age_label`].
pub fn age_label_since(sent: SystemTime) -> String {
    age_between(&DateTime::<Local>::from(sent), &Local::now())
}

/// The age at `now` of `sent`: `now` under a minute (including future times), then `5m`,
/// `2h`, or from a full day on the number of local dates between them, as `3d`.
pub(crate) fn age_between<Tz: TimeZone>(sent: &DateTime<Tz>, now: &DateTime<Tz>) -> String {
    let elapsed = now.clone().signed_duration_since(sent);
    if elapsed.num_days() > 0 {
        let dates = now.date_naive().signed_duration_since(sent.date_naive());
        // A date lasts 25 hours when the clocks fall back, so a full day can pass within one.
        format!("{}d", dates.num_days().max(1))
    } else if elapsed.num_hours() > 0 {
        format!("{}h", elapsed.num_hours())
    } else if elapsed.num_minutes() > 0 {
        format!("{}m", elapsed.num_minutes())
    } else {
        "now".to_owned()
    }
}

/// The first line of `text` with anything on it, trimmed and cut at [`PREVIEW_CHARS`].
fn preview_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(line.chars().take(PREVIEW_CHARS).collect())
}

/// `text` read as GitHub-flavoured Markdown, as the chat reads it, with the formatting marks
/// dropped and each block on a line of its own. Text the parser cannot read is logged and kept
/// as written, as the chat shows it.
fn without_markdown(text: &str) -> String {
    let parsed = std::panic::catch_unwind(|| to_mdast(text, &ParseOptions::gfm()));
    match parsed {
        Ok(Ok(root)) => {
            let mut plain = String::new();
            push_blocks(&root, &mut plain);
            plain
        }
        Ok(Err(error)) => {
            tracing::warn!(rule_id = %error.rule_id, "sessions_store.preview_unparsed");
            text.to_owned()
        }
        Err(_) => {
            tracing::warn!(failure = "panic", "sessions_store.preview_unparsed");
            text.to_owned()
        }
    }
}

/// Appends the text of each block under `container`, each followed by a line break.
fn push_blocks(container: &Node, plain: &mut String) {
    for block in container.children().into_iter().flatten() {
        match block {
            Node::Blockquote(_) | Node::List(_) | Node::ListItem(_) | Node::Table(_) => {
                push_blocks(block, plain);
            }
            _ => {
                push_inline(block, plain);
                plain.push('\n');
            }
        }
    }
}

/// Appends the text `node` shows, without its formatting marks.
fn push_inline(node: &Node, plain: &mut String) {
    match node {
        Node::Text(text) => plain.push_str(&text.value),
        Node::InlineCode(code) => plain.push_str(&code.value),
        Node::Code(code) => plain.push_str(&code.value),
        Node::InlineMath(math) => plain.push_str(&math.value),
        Node::Math(math) => plain.push_str(&math.value),
        Node::Html(html) => plain.push_str(&html.value),
        Node::Image(image) => plain.push_str(&image.alt),
        Node::Break(_) => plain.push('\n'),
        Node::TableCell(_) => {
            push_children(node, plain);
            plain.push(' ');
        }
        _ => push_children(node, plain),
    }
}

fn push_children(node: &Node, plain: &mut String) {
    for child in node.children().into_iter().flatten() {
        push_inline(child, plain);
    }
}

/// The preview of `message`, said by `author` when it is a reply: the name of the session's
/// character, or of a group reply's speaker, if there is one.
fn preview_of(
    message: &LastMessage,
    author: Option<&str>,
    names: Option<&RoleNames>,
    display: &DisplaySettings,
) -> Option<String> {
    let shown = display.shown(message.role, &message.content, names).text;
    let line = preview_line(&without_markdown(&shown))?;
    let speaker = match message.role {
        Role::User => USER_SPEAKER,
        Role::Assistant => author.unwrap_or(ASSISTANT_SPEAKER),
        Role::System => "System",
        Role::Summary => "Summary",
    };
    Some(format!("{speaker}: {line}"))
}

/// What the session list takes from one character card.
struct ListedCard {
    /// The name stored for the character, live or deleted.
    name: String,
    /// Whether `name` may fill `{{char}}`. A deleted character, or a card whose content cannot
    /// be read, may not, which leaves the macros as stored, as the chat does.
    fills_macros: bool,
    picture_key: Option<String>,
}

/// Reads the card `id`, or `None` when even its name cannot be read. What cannot be read is
/// logged and left out.
fn listed_card(db: &Database, id: &CharacterId) -> Option<ListedCard> {
    let resolved = db
        .resolve_character(id)
        .inspect_err(|error| {
            tracing::warn!(%id, error = %error_chain(&error), "sessions_store.character_name_unreadable");
        })
        .ok()?;
    let name = resolved.name;
    if resolved.deleted {
        return Some(ListedCard {
            name,
            fills_macros: false,
            picture_key: None,
        });
    }
    if let Err(error) = db.load_character(id) {
        tracing::warn!(%id, error = %error_chain(&error), "sessions_store.character_unreadable");
        return Some(ListedCard {
            name,
            fills_macros: false,
            picture_key: None,
        });
    }
    let picture_key = character_picture_key(db, id).unwrap_or_else(|error| {
        tracing::warn!(%id, error = %error_chain(&error), "sessions_store.character_picture_unreadable");
        None
    });
    Some(ListedCard {
        name,
        fills_macros: true,
        picture_key,
    })
}

/// The name that fills `{{user}}` under the persona `id`. One that cannot be read is logged and
/// leaves the macros as stored.
fn user_name(db: &Database, id: Option<&PersonaId>) -> Option<String> {
    let session = Session {
        persona: id.cloned(),
        ..Session::default()
    };
    persona_name(&session, Some(db))
        .inspect_err(|error| {
            tracing::warn!(persona = id.map(tracing::field::display), error = %error_chain(&error), "sessions_store.persona_unreadable");
        })
        .ok()
}

/// Every stored session, most recently active first, each with the first line of its last
/// message as `display` shows it.
pub fn list_sessions(
    db: &Database,
    display: &DisplaySettings,
) -> Result<Vec<SessionSummary>, SessionStoreError> {
    let mut cards: HashMap<CharacterId, Option<ListedCard>> = HashMap::new();
    let mut users: HashMap<Option<PersonaId>, Option<String>> = HashMap::new();
    Ok(db
        .list_sessions()?
        .into_iter()
        .map(|entry| {
            let (character, cast) = match entry.characters.as_slice() {
                [] => (None, None),
                [only] => (Some(only), None),
                [first, second, others @ ..] => (
                    None,
                    Some(ListedCast {
                        first: [first, second].map(|id| {
                            let card = cached_card(&mut cards, db, id);
                            ListedMember {
                                id: id.clone(),
                                name: card.map(|card| card.name.clone()),
                                picture_key: card.and_then(|card| card.picture_key.clone()),
                            }
                        }),
                        others: others.len(),
                    }),
                ),
            };
            // A one-character chat's messages are all filled with its character's name; in a group
            // a reply is its own speaker's, and `{{char}}` in any other message stays as typed.
            let in_group = cast.is_some();
            let author_id = match &entry.last_message {
                Some(message) if in_group && message.role == Role::Assistant => {
                    message.speaker.as_ref()
                }
                Some(_) if in_group => None,
                _ => character,
            };
            for id in [character, author_id].into_iter().flatten() {
                cached_card(&mut cards, db, id);
            }
            let listed = |id: Option<&CharacterId>| id.and_then(|id| cards.get(id)?.as_ref());
            let card = listed(character);
            let author = listed(author_id);
            let preview = entry.last_message.as_ref().and_then(|message| {
                let user = users
                    .entry(entry.persona.clone())
                    .or_insert_with_key(|id| user_name(db, id.as_ref()))
                    .as_deref();
                let named = author.filter(|author| author.fills_macros);
                let names = match (in_group, named, user) {
                    (_, Some(author), Some(user)) => Some(RoleNames::new(&author.name, user)),
                    (true, None, Some(user)) => Some(RoleNames::without_character(user)),
                    _ => None,
                };
                let author = author.map(|author| author.name.as_str());
                preview_of(message, author, names.as_ref(), display)
            });
            let has_branch_path = entry.last_message.is_some();
            let last_message_at = entry.last_message.map(|message| message.timestamp);
            let timestamp = last_message_at.as_deref().unwrap_or(&entry.updated_at);
            let age_timestamp = DateTime::parse_from_rfc3339(timestamp)
                .inspect_err(|error| {
                    tracing::warn!(
                        session_id = %entry.id,
                        timestamp,
                        error = %error_chain(&error),
                        "sessions_store.unparseable_timestamp"
                    );
                })
                .ok();
            SessionSummary {
                id: entry.id,
                name: entry.name,
                character: card.map(|card| card.name.clone()),
                character_picture_key: card.and_then(|card| card.picture_key.clone()),
                character_id: character.cloned(),
                cast,
                preview,
                last_message_at,
                has_branch_path,
                last_activity: entry.updated_at,
                age_timestamp,
            }
        })
        .collect())
}

/// The card `id` from `cards`, read into it by [`listed_card`] the first time it is asked for.
fn cached_card<'a>(
    cards: &'a mut HashMap<CharacterId, Option<ListedCard>>,
    db: &Database,
    id: &CharacterId,
) -> Option<&'a ListedCard> {
    cards
        .entry(id.clone())
        .or_insert_with(|| listed_card(db, id))
        .as_ref()
}

/// Stores a blank session and returns its id. Character and persona are chosen later.
pub fn create_session(db: &mut Database) -> Result<String, SessionStoreError> {
    let id = generate_session_id();
    db.insert_session(&id, &Session::default(), None)?;
    Ok(id)
}

/// Stores a blank session with an optional persona and returns its id.
///
/// Errors with [`SessionStoreError::PersonaNotFound`] for an unknown persona, or
/// [`SessionStoreError::Storage`] if the session cannot be stored.
pub fn create_session_with(
    db: &mut Database,
    persona: Option<&PersonaId>,
) -> Result<String, SessionStoreError> {
    if let Some(persona) = persona {
        db.load_persona(persona)?;
    }
    let id = generate_session_id();
    let session = Session {
        persona: persona.cloned(),
        ..Session::default()
    };
    db.insert_session(&id, &session, None)?;
    Ok(id)
}

/// What a new chat with one character starts with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewChat<'a> {
    pub character: &'a CharacterId,
    pub persona: Option<&'a PersonaId>,
    pub sampling_preset: Uuid,
}

/// Stores a one-character session linked to its sampling preset and to the Roleplay system
/// prompt, and returns its id. It starts from the card's greeting as written and is listed under
/// the card's name.
///
/// Errors with [`SessionStoreError::CharacterNotFound`] or [`SessionStoreError::PersonaNotFound`]
/// for an unknown id, and with [`SessionStoreError::Storage`] for an unknown sampling preset.
/// Nothing is stored on any error.
pub fn create_chat(db: &mut Database, chat: &NewChat<'_>) -> Result<String, SessionStoreError> {
    if let Some(persona) = chat.persona {
        db.load_persona(persona)?;
    }
    let card = require_character(db, chat.character)?;
    let session = character_session(chat.character, &card, chat.persona);
    let id = generate_session_id();
    db.insert_session(&id, &session, Some(chat.sampling_preset))?;
    Ok(id)
}

fn character_session(
    character: &CharacterId,
    card: &CharacterCard,
    persona: Option<&PersonaId>,
) -> Session {
    let mut session = Session {
        characters: vec![CharacterAttachment::new(character.clone())],
        persona: persona.cloned(),
        ..Session::default()
    };
    start_with_greetings(&mut session.tree, card);
    session
}

/// What a new group chat starts with.
#[derive(Debug, Clone, Copy)]
pub struct NewGroup<'a> {
    /// The cast, in order.
    pub members: &'a [CharacterId],
    /// Talkativeness by member name, as [`validate_cast`] takes it.
    pub talkativeness: &'a HashMap<String, f32>,
    pub chat_mode: ChatMode,
    /// The shared situation. A blank one is stored as none.
    pub scenario: Option<&'a str>,
    pub persona: Option<&'a PersonaId>,
    pub sampling_preset: Uuid,
}

/// Stores a group session linked to its sampling preset and to the Roleplay system prompt, and
/// returns its id. It has no messages and is listed under its members' names.
///
/// Errors with [`SessionStoreError::Cast`] for a cast [`validate_cast`] refuses, with
/// [`SessionStoreError::PersonaNotFound`] for an unknown persona, and with
/// [`SessionStoreError::Storage`] for an unknown sampling preset. Nothing is stored on any error.
pub fn create_group(db: &mut Database, group: &NewGroup<'_>) -> Result<String, SessionStoreError> {
    if let Some(persona) = group.persona {
        db.load_persona(persona)?;
    }
    let session = Session {
        characters: validate_cast(db, group.members, group.talkativeness)?,
        chat_mode: group.chat_mode,
        scenario: stored_scenario(group.scenario).map(str::to_owned),
        persona: group.persona.cloned(),
        ..Session::default()
    };
    let id = generate_session_id();
    db.insert_session(&id, &session, Some(group.sampling_preset))?;
    Ok(id)
}

/// A scenario as it is stored: a blank one is none.
fn stored_scenario(scenario: Option<&str>) -> Option<&str> {
    scenario.filter(|scenario| !scenario.trim().is_empty())
}

/// What Edit group… stores for an existing group.
#[derive(Debug, Clone, Copy)]
pub struct GroupEdit<'a> {
    /// The cast, in order.
    pub members: &'a [CharacterId],
    /// Talkativeness by member name, as [`validate_cast`] takes it.
    pub talkativeness: &'a HashMap<String, f32>,
    pub chat_mode: ChatMode,
    /// The shared situation. A blank one is stored as none.
    pub scenario: Option<&'a str>,
}

/// Stores `edit` as the cast, speaker mode and scenario of the group `id`, the cast rows in one
/// transaction. A member who joins, or whose talkativeness changes, starts at action value
/// 1 / talkativeness; every other member keeps its action value as stored, so an edit made while
/// a turn chain runs applies from the chain's next speaker choice. The persona, the messages and
/// their recorded speakers are not touched, so removing a member relabels no reply.
///
/// Errors with [`SessionStoreError::NotFound`] for an unknown session,
/// [`SessionStoreError::NotAGroup`] for a session that is not a group, which never becomes one,
/// and [`SessionStoreError::Cast`] for a cast [`validate_cast`] refuses, among them one of fewer
/// than two members. Nothing is stored on any error.
pub fn edit_group(
    db: &mut Database,
    id: &str,
    edit: &GroupEdit<'_>,
) -> Result<(), SessionStoreError> {
    if !db.load_session_cast(id)?.is_group() {
        return Err(SessionStoreError::NotAGroup { id: id.to_owned() });
    }
    let edited = validate_cast(db, edit.members, edit.talkativeness)?;
    db.replace_session_cast(
        id,
        edit.chat_mode,
        stored_scenario(edit.scenario),
        |stored| keep_action_values(stored, edited),
    )?;
    Ok(())
}

/// `edited`, in which each member `stored` holds at the same talkativeness keeps its stored
/// action value instead of the fresh one.
fn keep_action_values(
    stored: &[CharacterAttachment],
    mut edited: Vec<CharacterAttachment>,
) -> Vec<CharacterAttachment> {
    for member in &mut edited {
        if let Some(kept) = stored.iter().find(|kept| {
            kept.id == member.id && kept.talkativeness.to_bits() == member.talkativeness.to_bits()
        }) {
            member.action_points = kept.action_points;
        }
    }
    edited
}

/// Stores a new session holding the branch path from the first message down to `node_id` of the
/// session `id`, and returns its id. The fork has the original's character, persona, presets and
/// other settings, and is named "<the original's name> (fork)". The original is not changed.
///
/// Errors with [`SessionStoreError::NotFound`] for an unknown session and
/// [`SessionStoreError::MessageNotFound`] for a message it does not hold, in which cases nothing
/// is stored.
pub fn fork_session(
    db: &mut Database,
    id: &str,
    node_id: NodeId,
) -> Result<String, SessionStoreError> {
    let fork = generate_session_id();
    db.fork_session(id, &fork, node_id, |name| format!("{name} (fork)"))?;
    Ok(fork)
}

/// Renames the session to `name` with surrounding whitespace removed.
pub fn rename_session(db: &Database, id: &str, name: &str) -> Result<(), SessionStoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(SessionStoreError::EmptyName);
    }
    db.rename_session(id, name)?;
    Ok(())
}

pub fn delete_session(db: &Database, id: &str) -> Result<(), SessionStoreError> {
    db.delete_session(id)?;
    Ok(())
}

pub fn open_session(db: &Database, id: &str) -> Result<Session, SessionStoreError> {
    Ok(db.load_session(id)?)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use adamantine_core::character::CharacterId;
    use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
    use adamantine_core::persona::PersonaId;
    use adamantine_core::preset::{DEEPSEEK_REASONING_PRESET_ID, builtin_reasoning_presets};
    use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams};
    use adamantine_core::session::{Message, Role};
    use adamantine_core::system_prompt::{ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID};
    use chrono::{MappedLocalTime, NaiveDate, NaiveDateTime};
    use tracing::{Event, Level, Subscriber};
    use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
    use uuid::Uuid;

    use super::*;
    use crate::characters::tests::{database, import_card, import_persona};
    use crate::prompt::rendered_branch;
    use crate::sampling_presets;

    /// Display settings with no rules and no reasoning preset.
    fn plain() -> DisplaySettings {
        DisplaySettings::new(&[], None)
    }

    #[test]
    fn a_session_with_a_character_starts_from_its_greeting_and_is_named_after_it() {
        let (_dir, mut db) = database();
        let slug = import_card(
            &db,
            "Ada Lovelace",
            "A mathematician.",
            "I am {{char}}. Welcome, {{user}}!",
        );
        let persona = import_persona(&db, "Charles", "A friend.");

        let id = create_chat(
            &mut db,
            &NewChat {
                character: &slug,
                persona: Some(&persona),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");

        let stored = open_session(&db, &id).expect("session opens");
        let messages: Vec<(Role, String)> = stored
            .tree
            .branch_path()
            .into_iter()
            .map(|m| (m.role, m.content.clone()))
            .collect();
        assert_eq!(
            messages,
            [(
                Role::Assistant,
                "I am {{char}}. Welcome, {{user}}!".to_owned()
            )]
        );
        let shown: Vec<String> = rendered_branch(&stored, &db)
            .expect("branch renders")
            .into_iter()
            .map(|m| m.content)
            .collect();
        assert_eq!(shown, ["I am Ada Lovelace. Welcome, Charles!"]);
        assert_eq!(stored.character(), Some(&slug));
        assert_eq!(stored.persona, Some(persona));
        assert_eq!(
            db.session_system_prompt(&id).expect("the link is read").id,
            ROLEPLAY_SYSTEM_PROMPT_ID
        );
        let listed = list_sessions(&db, &plain()).expect("listing works");
        assert_eq!(listed[0].name, "Ada Lovelace");
        assert_eq!(listed[0].character.as_deref(), Some("Ada Lovelace"));
    }

    #[test]
    fn without_a_persona_the_greeting_addresses_the_user_generically() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "Hello, {{user}}.");

        let id = create_chat(
            &mut db,
            &NewChat {
                character: &slug,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.persona, None);
        assert_eq!(
            rendered_branch(&stored, &db).expect("branch renders")[0].content,
            "Hello, User."
        );
    }

    #[test]
    fn a_card_without_a_greeting_starts_empty() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "");

        let id = create_chat(
            &mut db,
            &NewChat {
                character: &slug,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");

        assert_eq!(open_session(&db, &id).expect("opens").tree.node_count(), 0);
    }

    /// Starts a chat with a card holding `first_message` and `alternate_greetings`, and returns
    /// the texts of its first replies in order and the one the chat opens on.
    fn first_replies(
        first_message: &str,
        alternate_greetings: &[&str],
    ) -> (Vec<String>, Option<String>) {
        let (_dir, mut db) = database();
        let card = CharacterCard {
            name: "Ada".to_owned(),
            first_mes: first_message.to_owned(),
            alternate_greetings: alternate_greetings
                .iter()
                .map(|greeting| (*greeting).to_owned())
                .collect(),
            ..CharacterCard::default()
        };
        let character = db.insert_character(&card).expect("card is stored");
        let id = create_chat(
            &mut db,
            &NewChat {
                character: &character,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");

        let stored = open_session(&db, &id).expect("session opens");
        let shown: Vec<_> = stored
            .tree
            .branch_path()
            .into_iter()
            .map(|message| message.content.clone())
            .collect();
        assert!(shown.len() <= 1, "the chat opens on one reply: {shown:?}");
        let replies = match stored.tree.current_branch_ids().first() {
            Some(&reply) => stored
                .tree
                .siblings_of(reply)
                .into_iter()
                .map(|id| {
                    let message = &stored.tree.node(id).expect("a sibling is stored").message;
                    assert_eq!(message.role, Role::Assistant);
                    message.content.clone()
                })
                .collect(),
            None => Vec::new(),
        };
        (replies, shown.into_iter().next())
    }

    #[test]
    fn a_new_chat_offers_every_greeting_as_a_first_reply_in_order_and_opens_on_the_first_message() {
        let (replies, shown) = first_replies(
            "Good day, {{user}}.",
            &["Hello again.", " \n", "", "Welcome back, {{user}}."],
        );

        assert_eq!(
            replies,
            [
                "Good day, {{user}}.",
                "Hello again.",
                "Welcome back, {{user}}."
            ]
        );
        assert_eq!(shown.as_deref(), Some("Good day, {{user}}."));
    }

    #[test]
    fn a_new_chat_from_a_card_with_a_blank_first_message_opens_on_its_first_alternate_greeting() {
        let (replies, shown) = first_replies("  ", &["", "Hello again.", "Welcome back."]);

        assert_eq!(replies, ["Hello again.", "Welcome back."]);
        assert_eq!(shown.as_deref(), Some("Hello again."));
    }

    #[test]
    fn a_new_chat_from_a_card_with_only_blank_greetings_starts_empty() {
        assert_eq!(first_replies("", &["", "\t"]), (Vec::new(), None));
    }

    #[test]
    fn a_session_with_neither_character_nor_persona_is_blank() {
        let (_dir, mut db) = database();

        let id = create_session_with(&mut db, None).expect("session is created");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.tree.node_count(), 0);
        assert_eq!(stored.character(), None);
        assert_eq!(
            list_sessions(&db, &plain()).expect("listing works")[0].name,
            "Assistant"
        );
        assert_eq!(
            db.session_system_prompt(&id).expect("the link is read").id,
            ASSISTANT_SYSTEM_PROMPT_ID
        );
    }

    #[test]
    fn a_new_group_is_stored_empty_with_its_cast_mode_scenario_persona_and_preset() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "Hi from Ada");
        let bob = import_card(&db, "Bob", "", "Hi from Bob");
        let persona = import_persona(&db, "Charles", "A friend.");
        let warm = sampling_presets::create(&db, "Warm", &SamplingParams::default()).unwrap();

        let id = create_group(
            &mut db,
            &NewGroup {
                members: &[bob.clone(), ada.clone()],
                talkativeness: &HashMap::from([("Ada".to_owned(), 0.25)]),
                chat_mode: ChatMode::WeightedRandom,
                scenario: Some("A shared workshop."),
                persona: Some(&persona),
                sampling_preset: warm,
            },
        )
        .expect("the group is created");

        let stored = open_session(&db, &id).expect("session opens");
        let cast: Vec<(CharacterId, f32, f32)> = stored
            .characters
            .iter()
            .map(|member| {
                (
                    member.id.clone(),
                    member.talkativeness,
                    member.action_points,
                )
            })
            .collect();
        assert_eq!(cast, [(bob, 0.5, 2.0), (ada, 0.25, 4.0)]);
        assert_eq!(stored.character(), None);
        assert_eq!(stored.chat_mode, ChatMode::WeightedRandom);
        assert_eq!(stored.scenario.as_deref(), Some("A shared workshop."));
        assert_eq!(stored.persona, Some(persona));
        assert_eq!(stored.tree.node_count(), 0, "a group posts no greetings");
        assert_eq!(sampling_presets::for_session(&db, &id).unwrap().id, warm);
        assert_eq!(
            db.session_system_prompt(&id).unwrap().id,
            ROLEPLAY_SYSTEM_PROMPT_ID
        );
        let listed = &list_sessions(&db, &plain()).unwrap()[0];
        assert_eq!(listed.name, "Bob, Ada");
        let cast = listed
            .cast
            .as_ref()
            .expect("a group is listed with its cast");
        assert_eq!(
            cast.first.each_ref().map(|member| member.name.as_deref()),
            [Some("Bob"), Some("Ada")]
        );
        assert_eq!(cast.others, 0);
    }

    /// A stored group of Ada (talkativeness 1) and Bob (0.5) as Charles, whose action values a
    /// few turns moved to 0.75 and 1.5.
    fn played_group(db: &mut Database) -> (String, [CharacterId; 2], PersonaId) {
        let ada = import_card(db, "Ada", "", "");
        let bob = import_card(db, "Bob", "", "");
        let persona = import_persona(db, "Charles", "A friend.");
        let id = create_group(
            db,
            &NewGroup {
                members: &[ada.clone(), bob.clone()],
                talkativeness: &HashMap::from([("Ada".to_owned(), 1.0), ("Bob".to_owned(), 0.5)]),
                chat_mode: ChatMode::ActionValue,
                scenario: None,
                persona: Some(&persona),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("the group is created");
        db.replace_session_cast(&id, ChatMode::ActionValue, None, |cast| {
            let mut cast = cast.to_vec();
            cast[0].action_points = 0.75;
            cast[1].action_points = 1.5;
            cast
        })
        .unwrap();
        (id, [ada, bob], persona)
    }

    fn stored_cast(db: &Database, id: &str) -> Vec<(CharacterId, f32, f32)> {
        open_session(db, id)
            .unwrap()
            .characters
            .iter()
            .map(|member| {
                (
                    member.id.clone(),
                    member.talkativeness,
                    member.action_points,
                )
            })
            .collect()
    }

    #[test]
    fn a_cast_edit_resets_only_joining_and_retuned_members_and_keeps_the_persona() {
        let (_dir, mut db) = database();
        let (id, [ada, bob], persona) = played_group(&mut db);
        let cyd = import_card(&db, "Cyd", "", "");

        edit_group(
            &mut db,
            &id,
            &GroupEdit {
                members: &[bob.clone(), ada.clone(), cyd.clone()],
                talkativeness: &HashMap::from([
                    ("Ada".to_owned(), 1.0),
                    ("Bob".to_owned(), 0.25),
                    ("Cyd".to_owned(), 0.5),
                ]),
                chat_mode: ChatMode::WeightedRandom,
                scenario: Some("A shared workshop."),
            },
        )
        .expect("the cast is edited");

        assert_eq!(
            stored_cast(&db, &id),
            [(bob, 0.25, 4.0), (ada, 1.0, 0.75), (cyd, 0.5, 2.0)],
            "Ada keeps her action value; Bob's slider moved and Cyd joined"
        );
        let stored = open_session(&db, &id).unwrap();
        assert_eq!(stored.persona, Some(persona));
        assert_eq!(stored.character(), None);
        assert_eq!(stored.chat_mode, ChatMode::WeightedRandom);
        assert_eq!(stored.scenario.as_deref(), Some("A shared workshop."));
        assert_eq!(
            list_sessions(&db, &plain()).unwrap()[0].name,
            "Bob, Ada, Cyd"
        );
    }

    #[test]
    fn a_cast_edit_below_two_members_is_refused_and_stores_nothing() {
        let (_dir, mut db) = database();
        let (id, [ada, bob], _) = played_group(&mut db);
        let talkativeness = HashMap::new();

        let error = edit_group(
            &mut db,
            &id,
            &GroupEdit {
                members: std::slice::from_ref(&ada),
                talkativeness: &talkativeness,
                chat_mode: ChatMode::RoundRobin,
                scenario: Some("Alone."),
            },
        )
        .expect_err("a group of one is refused");

        assert!(
            matches!(error, SessionStoreError::Cast(CastError::Size { count: 1 })),
            "{error:?}"
        );
        assert_eq!(stored_cast(&db, &id), [(ada, 1.0, 0.75), (bob, 0.5, 1.5)]);
        let stored = open_session(&db, &id).unwrap();
        assert_eq!(stored.chat_mode, ChatMode::ActionValue);
        assert_eq!(stored.scenario, None);
    }

    #[test]
    fn a_cast_edit_of_a_one_character_chat_is_refused() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let bob = import_card(&db, "Bob", "", "");
        let id = create_chat(
            &mut db,
            &NewChat {
                character: &ada,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .unwrap();

        let error = edit_group(
            &mut db,
            &id,
            &GroupEdit {
                members: &[ada.clone(), bob],
                talkativeness: &HashMap::new(),
                chat_mode: ChatMode::ActionValue,
                scenario: None,
            },
        )
        .expect_err("a one-character chat never becomes a group");

        assert!(
            matches!(&error, SessionStoreError::NotAGroup { id: refused } if *refused == id),
            "{error:?}"
        );
        assert_eq!(open_session(&db, &id).unwrap().character(), Some(&ada));
    }

    #[test]
    fn a_fork_of_a_group_keeps_its_cast_in_order_with_talkativeness_and_action_values_its_mode_and_scenario()
     {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let bob = import_card(&db, "Bob", "", "");
        let mut group = Session {
            characters: vec![
                CharacterAttachment {
                    id: bob.clone(),
                    talkativeness: 0.75,
                    action_points: 1.25,
                },
                CharacterAttachment {
                    id: ada.clone(),
                    talkativeness: 0.0,
                    action_points: f32::INFINITY,
                },
            ],
            chat_mode: ChatMode::Directed,
            scenario: Some("A shared workshop.".to_owned()),
            ..Session::default()
        };
        let hello = group
            .tree
            .push(None, Message::new(Role::User, "Hello".to_owned()));
        db.insert_session("group", &group, None).unwrap();

        let fork = fork_session(&mut db, "group", hello).expect("the group forks");

        let forked = open_session(&db, &fork).unwrap();
        let cast: Vec<(CharacterId, f32, f32)> = forked
            .characters
            .iter()
            .map(|member| {
                (
                    member.id.clone(),
                    member.talkativeness,
                    member.action_points,
                )
            })
            .collect();
        assert_eq!(cast, [(bob, 0.75, 1.25), (ada, 0.0, f32::INFINITY)]);
        assert_eq!(forked.chat_mode, ChatMode::Directed);
        assert_eq!(forked.scenario.as_deref(), Some("A shared workshop."));
    }

    #[test]
    fn a_blank_scenario_is_none_and_a_refused_group_stores_nothing() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let bob = import_card(&db, "Bob", "", "");
        let talkativeness = HashMap::new();
        let group = |members| NewGroup {
            members,
            talkativeness: &talkativeness,
            chat_mode: ChatMode::default(),
            scenario: Some("  \n"),
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        };

        let twice = [ada.clone(), ada.clone()];
        let pair = [ada.clone(), bob];

        let refused = create_group(&mut db, &group(&twice))
            .expect_err("two members with one name are refused");
        let unlisted = list_sessions(&db, &plain()).unwrap();
        let id = create_group(&mut db, &group(&pair)).unwrap();

        assert!(
            matches!(
                &refused,
                SessionStoreError::Cast(CastError::DuplicateName { name }) if name == "Ada"
            ),
            "{refused:?}"
        );
        assert_eq!(unlisted, Vec::new());
        assert_eq!(open_session(&db, &id).unwrap().scenario, None);
    }

    #[test]
    fn an_unknown_character_or_persona_creates_no_session() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "Hi");

        let character = create_chat(
            &mut db,
            &NewChat {
                character: &CharacterId::generate(),
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect_err("an unknown card is refused");
        let persona = create_chat(
            &mut db,
            &NewChat {
                character: &slug,
                persona: Some(&PersonaId::generate()),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect_err("an unknown persona is refused");

        assert!(matches!(
            character,
            SessionStoreError::CharacterNotFound { .. }
        ));
        assert!(matches!(persona, SessionStoreError::PersonaNotFound { .. }));
        assert!(
            list_sessions(&db, &plain())
                .expect("listing works")
                .is_empty()
        );
    }

    #[test]
    fn a_new_chat_is_linked_to_its_character_persona_and_sampling_preset() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "Hello, {{user}}.");
        let persona = import_persona(&db, "Charles", "A friend.");
        let preset = sampling_presets::create(&db, "Warm", &SamplingParams::default())
            .expect("the preset is stored");

        let chat = NewChat {
            character: &slug,
            persona: Some(&persona),
            sampling_preset: preset,
        };
        let id = create_chat(&mut db, &chat).expect("the chat is created");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.character(), Some(&slug));
        assert_eq!(stored.persona, Some(persona));
        assert_eq!(stored.tree.node_count(), 1);
        assert_eq!(
            sampling_presets::for_session(&db, &id)
                .expect("the link reads")
                .id,
            preset
        );
        assert_eq!(
            list_sessions(&db, &plain()).expect("listing works")[0].name,
            "Ada"
        );
    }

    #[test]
    fn a_new_chat_naming_a_missing_sampling_preset_stores_nothing() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "Hi");
        let chat = NewChat {
            character: &slug,
            persona: None,
            sampling_preset: Uuid::new_v4(),
        };

        let error = create_chat(&mut db, &chat).expect_err("the preset is unknown");

        assert!(
            matches!(
                error,
                SessionStoreError::Storage(DbError::NotFound {
                    kind: ObjectKind::SamplingPreset,
                    ..
                })
            ),
            "{error:?}"
        );
        assert!(
            list_sessions(&db, &plain())
                .expect("listing works")
                .is_empty()
        );
    }

    fn two_hours_east(timestamp: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(timestamp)
            .expect("the time reads")
            .with_timezone(&FixedOffset::east_opt(2 * 60 * 60).expect("a real offset"))
    }

    #[test]
    fn a_relative_age_counts_in_its_largest_whole_unit() {
        let now = two_hours_east("2026-03-04T12:00:00Z");

        for (sent, age) in [
            ("2026-03-04T12:00:00Z", "now"),
            ("2026-03-04T11:59:01Z", "now"),
            ("2026-03-04T11:59:00Z", "1m"),
            ("2026-03-04T11:00:01Z", "59m"),
            ("2026-03-04T11:00:00Z", "1h"),
            ("2026-03-03T12:00:01Z", "23h"),
            ("2026-03-03T12:00:00Z", "1d"),
            ("2026-02-02T12:00:00Z", "30d"),
            ("2026-03-04T12:05:00Z", "now"),
        ] {
            assert_eq!(age_between(&two_hours_east(sent), &now), age, "{sent}");
        }
    }

    #[test]
    fn days_of_age_are_counted_between_local_dates() {
        // 00:30 on the 4th, locally. The message was sent late on the 2nd, 26 hours before,
        // which is one date back in UTC and two locally.
        let now = two_hours_east("2026-03-03T22:30:00Z");

        assert_eq!(
            age_between(&two_hours_east("2026-03-02T20:15:00Z"), &now),
            "2d"
        );
    }

    /// Two hours east of UTC until 01:00 UTC on 25 October 2026 and one hour east from then on,
    /// so that the local day of the change lasts 25 hours.
    #[derive(Clone, Copy)]
    struct ClocksFallBack;

    impl TimeZone for ClocksFallBack {
        type Offset = FixedOffset;

        fn from_offset(_: &FixedOffset) -> Self {
            Self
        }

        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
            let change = DateTime::parse_from_rfc3339("2026-10-25T01:00:00Z")
                .expect("the time reads")
                .naive_utc();
            let hours = if *utc < change { 2 } else { 1 };
            FixedOffset::east_opt(hours * 60 * 60).expect("a real offset")
        }

        fn offset_from_utc_date(&self, _: &NaiveDate) -> FixedOffset {
            unreachable!("an age is read from instants")
        }

        fn offset_from_local_date(&self, _: &NaiveDate) -> MappedLocalTime<FixedOffset> {
            unreachable!("an age is read from instants")
        }

        fn offset_from_local_datetime(&self, _: &NaiveDateTime) -> MappedLocalTime<FixedOffset> {
            unreachable!("an age is read from instants")
        }
    }

    #[test]
    fn a_full_day_old_is_one_day_even_within_a_date_that_lasts_longer() {
        // 00:10 to 23:20 on the 25th, locally, which is 24 hours and 10 minutes.
        let now = DateTime::parse_from_rfc3339("2026-10-25T22:20:00Z")
            .expect("the time reads")
            .with_timezone(&ClocksFallBack);

        assert_eq!(
            age_between(
                &two_hours_east("2026-10-24T22:10:00Z").with_timezone(&ClocksFallBack),
                &now
            ),
            "1d"
        );
    }

    #[test]
    fn a_row_is_as_old_as_its_last_message_and_without_one_as_its_last_activity() {
        let now = two_hours_east("2026-04-22T12:00:00Z");
        let (_dir, mut db) = database();
        db.insert_session("blank", &Session::default(), None)
            .unwrap();
        let mut talked = Session::default();
        let mut message = Message::new(Role::User, "hello".to_owned());
        message.timestamp = "2026-04-20T12:00:00Z".to_owned();
        talked.tree.push(None, message);
        db.insert_session("talked", &talked, None).unwrap();
        db.execute_batch("UPDATE sessions SET updated_at = '2026-04-22T09:30:00Z'")
            .unwrap();

        let rows = list_sessions(&db, &plain()).unwrap();

        for row in rows {
            let expected = if row.id == "blank" { "2h" } else { "2d" };
            assert_eq!(row.age_label_at(&now), expected);
        }
    }

    struct CountSessionWarnings(Arc<AtomicUsize>);

    impl<S: Subscriber> Layer<S> for CountSessionWarnings {
        fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
            let metadata = event.metadata();
            if metadata.target() == module_path!().trim_end_matches("::tests")
                && *metadata.level() == Level::WARN
            {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    #[test]
    fn age_label_marks_an_unreadable_timestamp() {
        let (_dir, mut db) = database();
        create_session(&mut db).unwrap();
        db.execute_batch("UPDATE sessions SET updated_at = 'garbage'")
            .unwrap();
        let warnings = Arc::new(AtomicUsize::new(0));
        let subscriber =
            tracing_subscriber::registry().with(CountSessionWarnings(Arc::clone(&warnings)));
        tracing::subscriber::with_default(subscriber, || {
            let rows = list_sessions(&db, &plain()).unwrap();
            assert_eq!(warnings.load(Ordering::Relaxed), 1);
            assert_eq!(rows[0].age_label(), "?");
            assert_eq!(rows[0].age_label(), "?");
            assert_eq!(warnings.load(Ordering::Relaxed), 1);
        });
    }

    #[test]
    fn a_session_is_listed_with_the_first_line_of_its_last_message_as_the_chat_shows_it() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "");
        let persona = import_persona(&db, "Charles", "A friend.");
        let mut talked = Session {
            characters: vec![CharacterAttachment::new(slug)],
            persona: Some(persona),
            ..Session::default()
        };
        let asked = talked
            .tree
            .push(None, Message::new(Role::User, "Tell me".to_owned()));
        let reply = Message::new(
            Role::Assistant,
            "<think>Who asks?</think>\n\n  Of course, {{user}}. I am {{char}}.  \nMore.".to_owned(),
        );
        let sent_at = reply.timestamp.clone();
        talked.tree.push(Some(asked), reply);
        db.insert_session("talked", &talked, None)
            .expect("the session is stored");
        let reasoning = builtin_reasoning_presets()
            .into_iter()
            .find(|seed| seed.id == DEEPSEEK_REASONING_PRESET_ID)
            .map(|seed| seed.preset);

        let listed =
            list_sessions(&db, &DisplaySettings::new(&[], reasoning)).expect("listing works");

        assert_eq!(
            listed[0].preview.as_deref(),
            Some("Ada: Of course, Charles. I am Ada.")
        );
        assert_eq!(listed[0].last_message_at.as_deref(), Some(sent_at.as_str()));
    }

    #[test]
    fn only_a_session_with_a_message_on_its_branch_path_is_listed_as_having_one() {
        let (_dir, mut db) = database();
        let mut silent = Session::default();
        silent
            .tree
            .push(None, Message::new(Role::Assistant, String::new()));
        db.insert_session("a-blank", &Session::default(), None)
            .unwrap();
        db.insert_session("b-silent", &silent, None).unwrap();

        let mut listed = list_sessions(&db, &plain()).expect("listing works");
        listed.sort_by(|a, b| a.id.cmp(&b.id));

        assert!(!listed[0].has_branch_path);
        assert!(
            listed[1].has_branch_path && listed[1].preview.is_none(),
            "a message that shows no text is still on the Branch path: {:?}",
            listed[1]
        );
    }

    #[test]
    fn a_group_reply_is_previewed_as_its_speakers_and_a_message_keeps_char_as_typed() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let bob = import_card(&db, "Bob", "", "");
        let persona = import_persona(&db, "Charles", "A friend.");
        let group = |last: Message| {
            let mut session = Session {
                characters: vec![
                    CharacterAttachment::new(ada.clone()),
                    CharacterAttachment::new(bob.clone()),
                ],
                persona: Some(persona.clone()),
                ..Session::default()
            };
            session.tree.push(None, last);
            session
        };
        let reply = Message {
            speaker: Some(bob.clone()),
            ..Message::new(Role::Assistant, "I am {{char}}, {{user}}.".to_owned())
        };
        let asked = Message::new(Role::User, "Are you {{char}}, {{user}}?".to_owned());
        db.insert_session("a-replied", &group(reply), None).unwrap();
        db.insert_session("b-asked", &group(asked), None).unwrap();

        let mut listed = list_sessions(&db, &plain()).expect("listing works");
        listed.sort_by(|a, b| a.id.cmp(&b.id));

        let previews: Vec<_> = listed.iter().map(|row| row.preview.as_deref()).collect();
        assert_eq!(
            previews,
            [
                Some("Bob: I am Bob, Charles."),
                Some("You: Are you {{char}}, Charles?"),
            ]
        );
    }

    #[test]
    fn an_unreadable_card_is_listed_by_its_stored_name_with_the_macros_as_stored() {
        let (_dir, mut db) = database();
        let damaged = import_card(&db, "Ada", "", "");
        let mut talked = Session {
            characters: vec![CharacterAttachment::new(damaged)],
            ..Session::default()
        };
        talked.tree.push(
            None,
            Message::new(Role::Assistant, "I am {{char}}, {{user}}.".to_owned()),
        );
        db.insert_session("damaged", &talked, None)
            .expect("the session is stored");
        db.execute_batch("UPDATE characters SET alternate_greetings = 'not json'")
            .expect("the card is corrupted");

        let listed = list_sessions(&db, &plain()).expect("listing works");

        let rows: Vec<_> = listed
            .iter()
            .map(|row| {
                (
                    row.character.as_deref(),
                    row.character_picture_key.as_deref(),
                    row.preview.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [(Some("Ada"), None, Some("Ada: I am {{char}}, {{user}}."))]
        );
    }

    #[test]
    fn a_deleted_characters_session_is_listed_by_its_name_with_the_macros_as_stored() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let mut talked = Session {
            characters: vec![CharacterAttachment::new(ada.clone())],
            ..Session::default()
        };
        talked.tree.push(
            None,
            Message::new(Role::Assistant, "I am {{char}}, {{user}}.".to_owned()),
        );
        db.insert_session("deleted", &talked, None)
            .expect("the session is stored");
        db.delete_character(&ada).expect("the card is deleted");

        let listed = list_sessions(&db, &plain()).expect("listing works");

        let rows: Vec<_> = listed
            .iter()
            .map(|row| (row.character.as_deref(), row.preview.as_deref()))
            .collect();
        assert_eq!(rows, [(Some("Ada"), Some("Ada: I am {{char}}, {{user}}."))]);
    }

    #[test]
    fn a_session_with_nothing_to_show_has_no_preview() {
        let (_dir, mut db) = database();
        create_session(&mut db).expect("the session is stored");
        let mut blank_reply = Session::default();
        blank_reply
            .tree
            .push(None, Message::new(Role::User, " \n\t\n".to_owned()));
        db.insert_session("spaces", &blank_reply, None)
            .expect("the session is stored");

        let listed = list_sessions(&db, &plain()).expect("listing works");

        assert!(listed.iter().all(|row| row.preview.is_none()), "{listed:?}");
    }

    #[test]
    fn a_preview_names_its_speaker_and_drops_the_markdown_marks() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Mira", "", "");
        let mut replied = Session {
            characters: vec![CharacterAttachment::new(slug)],
            ..Session::default()
        };
        replied.tree.push(
            None,
            Message::new(
                Role::Assistant,
                "*She stares at the **empty** room.*\nThe lamp flickers.".to_owned(),
            ),
        );
        let mut answered = Session::default();
        answered.tree.push(
            None,
            Message::new(
                Role::User,
                "> Then I flip the `table`, [loudly](https://example.com).".to_owned(),
            ),
        );
        db.insert_session("replied", &replied, None)
            .expect("the session is stored");
        db.insert_session("answered", &answered, None)
            .expect("the session is stored");

        let mut listed = list_sessions(&db, &plain()).expect("listing works");
        listed.sort_by(|a, b| a.id.cmp(&b.id));

        let previews: Vec<_> = listed.iter().map(|row| row.preview.as_deref()).collect();
        assert_eq!(
            previews,
            [
                Some("You: Then I flip the table, loudly."),
                Some("Mira: She stares at the empty room."),
            ]
        );
    }

    #[test]
    fn a_reply_without_a_character_is_the_assistants() {
        let message = LastMessage {
            role: Role::Assistant,
            content: "# Hello\n\nthere".to_owned(),
            timestamp: String::new(),
            speaker: None,
        };

        assert_eq!(
            preview_of(&message, None, None, &plain()).as_deref(),
            Some("Assistant: Hello")
        );
    }

    #[test]
    fn a_message_of_only_formatting_marks_has_no_preview() {
        let message = LastMessage {
            role: Role::User,
            content: "***\n\n**  **".to_owned(),
            timestamp: String::new(),
            speaker: None,
        };

        assert_eq!(preview_of(&message, None, None, &plain()), None);
    }

    #[test]
    fn a_preview_stops_at_its_character_limit() {
        let long = "\u{e9}".repeat(PREVIEW_CHARS + 50);

        assert_eq!(
            preview_line(&long).map(|line| line.chars().count()),
            Some(PREVIEW_CHARS)
        );
    }
}
