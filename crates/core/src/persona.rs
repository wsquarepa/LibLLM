//! User persona profiles for character roleplay sessions.

use serde::{Deserialize, Serialize};

use uuid::Uuid;

/// The kind name [`crate::identity::migrated_id`] derives a Persona's UUID from when the
/// migration keys a slug-keyed persona by UUID.
pub const PERSONA_KIND: &str = "persona";

/// The identity of a stored Persona: the UUID sessions and the configured default persona refer
/// to it by. It serializes as the hyphenated UUID string. It is never a display name; a name
/// given at an input boundary is resolved to an id by looking it up in storage.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PersonaId(Uuid);

impl PersonaId {
    /// A new, random id (UUIDv4) for a persona that is not stored yet.
    pub fn generate() -> Self {
        Self(Uuid::new_v4())
    }

    pub const fn from_uuid(id: Uuid) -> Self {
        Self(id)
    }

    pub const fn uuid(&self) -> Uuid {
        self.0
    }
}

impl std::fmt::Display for PersonaId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A user persona with a display name and freeform persona description text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonaFile {
    pub name: String,
    pub persona: String,
}
