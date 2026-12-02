//! System prompts: authored objects keyed by UUID (ADR-0018), with the built-ins Assistant and
//! Roleplay seeded at fixed UUIDs.

use serde::{Deserialize, Serialize};
use uuid::{Uuid, uuid};

/// The built-in prompt for sessions without a character.
pub const ASSISTANT_SYSTEM_PROMPT_ID: Uuid = uuid!("302a997f-95a2-4a83-b9a6-4ac8a44dce3f");
/// The name the Assistant built-in is seeded under, which cannot change.
pub const ASSISTANT_SYSTEM_PROMPT_NAME: &str = "Assistant";
/// The built-in prompt for sessions with a character.
pub const ROLEPLAY_SYSTEM_PROMPT_ID: Uuid = uuid!("aff2d5a0-cdf9-4232-894e-ff608f7f3cba");
/// The name the Roleplay built-in is seeded under, which cannot change.
pub const ROLEPLAY_SYSTEM_PROMPT_NAME: &str = "Roleplay";

/// A system prompt's name and content, as a file to import carries them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SystemPromptFile {
    pub name: String,
    pub content: String,
}

/// A stored system prompt. A built-in can have its content edited but cannot be renamed or
/// deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemPrompt {
    pub id: Uuid,
    pub name: String,
    pub content: String,
    pub builtin: bool,
}

/// Whether a session has a character, one or a cast, which decides the built-in system prompt it
/// links by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterPresence {
    WithCharacter,
    WithoutCharacter,
}

/// The built-in a session links by default (ADR-0028): Roleplay with a character and Assistant
/// without one.
pub fn built_in_for(presence: CharacterPresence) -> Uuid {
    match presence {
        CharacterPresence::WithCharacter => ROLEPLAY_SYSTEM_PROMPT_ID,
        CharacterPresence::WithoutCharacter => ASSISTANT_SYSTEM_PROMPT_ID,
    }
}
