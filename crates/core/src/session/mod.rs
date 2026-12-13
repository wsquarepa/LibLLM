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
