//! User persona profiles for character roleplay sessions.

use serde::{Deserialize, Serialize};

use crate::character::slugify;

/// The identity of a stored Persona: what sessions and the configured default persona refer to
/// it by. It holds the persona's slug, and serializes as that bare string. It is never a display
/// name; a name typed by the user becomes an id only through [`PersonaId::from_name`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PersonaId(String);

impl PersonaId {
    /// The id of the persona stored under `slug`, as storage or a stored reference holds it.
    pub fn from_slug(slug: impl Into<String>) -> Self {
        Self(slug.into())
    }

    /// Resolves a persona name given at an input boundary (`admc` arguments, import) to the id
    /// of the persona it names: the name's [`slugify`]d form.
    pub fn from_name(name: &str) -> Self {
        Self(slugify(name))
    }

    /// The slug the persona is stored under.
    pub fn as_slug(&self) -> &str {
        &self.0
    }

    pub fn into_slug(self) -> String {
        self.0
    }
}

/// A user persona with a display name and freeform persona description text.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PersonaFile {
    pub name: String,
    pub persona: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_persona_name_resolves_to_its_slug_and_a_slug_to_itself() {
        let id = PersonaId::from_name("Charles Babbage");
        assert_eq!(id, PersonaId::from_slug("charles-babbage"));
        assert_eq!(PersonaId::from_name(id.as_slug()), id);
        assert_eq!(serde_json::to_string(&id).unwrap(), r#""charles-babbage""#);
    }
}
