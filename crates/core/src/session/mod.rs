//! Conversation session types with a branching message tree backed by an arena allocator.

mod message;
mod time;
mod tree;

pub use message::{Message, ParseRoleError, Role};
pub use time::{now_compact, now_iso8601};
pub use tree::{MessageTree, Node, NodeId};

use crate::character::CharacterId;
use crate::persona::PersonaId;
use crate::system_prompt::CharacterPresence;

/// Controls whether and how a session is persisted to the database.
#[derive(Clone)]
pub enum SaveMode {
    /// Session is ephemeral and will not be saved.
    None,
    /// Session is actively persisted to the database under the given ID.
    Database { id: String },
    /// Session has a database ID but cannot be saved until a passkey is provided.
    PendingPasskey { id: String },
}

impl SaveMode {
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Database { id } => Some(id),
            Self::PendingPasskey { id } => Some(id),
        }
    }

    pub fn set_id(&mut self, new_id: String) {
        match self {
            Self::None => {}
            Self::Database { id } => *id = new_id,
            Self::PendingPasskey { id } => *id = new_id,
        }
    }

    pub fn needs_passkey(&self) -> bool {
        matches!(self, Self::PendingPasskey { .. })
    }
}

/// A conversation session: a message tree plus metadata (model, character, worldbooks, etc.).
#[derive(Debug, Default)]
pub struct Session {
    pub tree: MessageTree,
    pub model: Option<String>,
    pub character: Option<CharacterId>,
    /// The World books the session attaches, in attaching order.
    pub worldbooks: Vec<uuid::Uuid>,
    pub persona: Option<PersonaId>,
    pub scenario: Option<String>,
    pub characters: Vec<crate::group_chat::CharacterAttachment>,
    pub chat_mode: crate::group_chat::ChatMode,
    pub author_note: Option<crate::author_note::AuthorNote>,
}

impl Session {
    /// Whether it has a character, one or a cast, which makes Roleplay its default system prompt.
    pub fn character_presence(&self) -> CharacterPresence {
        if self.character.is_some() || !self.characters.is_empty() {
            CharacterPresence::WithCharacter
        } else {
            CharacterPresence::WithoutCharacter
        }
    }

    /// Whether this is a group chat, which it is from its second attached character.
    pub fn is_group(&self) -> bool {
        self.characters.len() >= 2
    }
}

pub fn generate_session_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character::CharacterId;

    #[test]
    fn save_mode_set_id_updates_database() {
        let mut mode = SaveMode::Database { id: "old".into() };
        mode.set_id("new".into());
        assert_eq!(mode.id(), Some("new"));
    }

    #[test]
    fn save_mode_set_id_noop_for_none() {
        let mut mode = SaveMode::None;
        mode.set_id("ignored".into());
        assert_eq!(mode.id(), None);
    }

    #[test]
    fn save_mode_needs_passkey() {
        assert!(SaveMode::PendingPasskey { id: "x".into() }.needs_passkey());
        assert!(!SaveMode::None.needs_passkey());
        assert!(!SaveMode::Database { id: "x".into() }.needs_passkey());
    }

    #[test]
    fn a_session_is_a_group_from_its_second_character() {
        let with = |count: usize| Session {
            characters: (0..count)
                .map(|_| crate::group_chat::CharacterAttachment::new(CharacterId::generate()))
                .collect(),
            ..Default::default()
        };
        assert_eq!(
            [0, 1, 2, 3].map(|count| with(count).is_group()),
            [false, false, true, true]
        );
    }
}
