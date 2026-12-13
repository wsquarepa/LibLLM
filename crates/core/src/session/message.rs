//! Message types: [`Role`], [`Message`], and their parsing / display impls.

use std::fmt;

use super::time::now_iso8601;
use crate::character::CharacterId;

/// The speaker role for a chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    System,
    Summary,
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::User => f.write_str("user"),
            Self::Assistant => f.write_str("assistant"),
            Self::System => f.write_str("system"),
            Self::Summary => f.write_str("summary"),
        }
    }
}

/// Error returned when parsing a [`Role`] from an unrecognized string.
#[derive(Debug, thiserror::Error)]
#[error("unknown role: {0}")]
pub struct ParseRoleError(pub String);

impl std::str::FromStr for Role {
    type Err = ParseRoleError;

    fn from_str(s: &str) -> Result<Self, ParseRoleError> {
        match s {
            "user" => Ok(Self::User),
            "assistant" => Ok(Self::Assistant),
            "system" => Ok(Self::System),
            "summary" => Ok(Self::Summary),
            _ => Err(ParseRoleError(s.to_owned())),
        }
    }
}

/// A single chat message with role, content text, and ISO-8601 timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub content: String,
    pub timestamp: String,
    pub thought_seconds: Option<u32>,
    pub speaker: Option<CharacterId>,
    pub pre_turn_action_points: Option<String>,
}

impl Message {
    pub fn new(role: Role, content: String) -> Self {
        Self {
            role,
            content,
            timestamp: now_iso8601(),
            thought_seconds: None,
            speaker: None,
            pre_turn_action_points: None,
        }
    }

    pub fn with_thought_seconds(mut self, thought_seconds: Option<u32>) -> Self {
        self.thought_seconds = thought_seconds;
        self
    }
}
