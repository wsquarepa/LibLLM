//! The characters and personas a session can use, and choosing them for a stored session. Every
//! operation is persisted before it returns.

use adamantine_core::character::{CharacterCard, build_system_prompt};
use adamantine_core::config::Config;
use adamantine_core::persona::PersonaFile;
use adamantine_core::preset::{ContextPreset, resolve_template_preset};
use adamantine_core::session::{Message, Role};
use adamantine_core::template::apply_template_vars;
use adamantine_storage::db::{CharacterBinding, Database};

use crate::sessions_store::{SessionStoreError, open_session};

const DEFAULT_TEMPLATE_PRESET: &str = "Default";
const DESCRIPTION_CHARS: usize = 100;
const UNNAMED_USER: &str = "User";

/// An imported character card as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterEntry {
    /// The key a session stores and the CLI accepts for `--character`.
    pub slug: String,
    /// The name on the card.
    pub name: String,
    /// The card's description on one line, cut to a short length.
    pub description: String,
}

/// A stored persona as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaEntry {
    /// The key a session stores and the CLI accepts for `--persona`.
    pub slug: String,
    /// The name the persona gives the user.
    pub name: String,
    /// The persona's text on one line, cut to a short length.
    pub description: String,
}

/// Every imported character card, ordered by name.
pub fn list_characters(db: &Database) -> Result<Vec<CharacterEntry>, SessionStoreError> {
    db.list_characters()?
        .into_iter()
        .map(|(slug, name)| {
            let card = db.load_character(&slug)?;
            Ok(CharacterEntry {
                slug,
                name,
                description: short_description(&card.description),
            })
        })
        .collect()
}

/// Every stored persona, ordered by name.
pub fn list_personas(db: &Database) -> Result<Vec<PersonaEntry>, SessionStoreError> {
    db.list_personas()?
        .into_iter()
        .map(|(slug, name)| {
            let persona = db.load_persona(&slug)?;
            Ok(PersonaEntry {
                slug,
                name,
                description: short_description(&persona.persona),
            })
        })
        .collect()
}

/// The context template the config names, which shapes a character's system prompt. A name
/// that matches no preset gives the default one. Reads preset files from the configured data
/// directory, so call this on the thread that owns it.
pub fn context_preset(config: &Config) -> ContextPreset {
    resolve_template_preset(
        config
            .template_preset
            .as_deref()
            .unwrap_or(DEFAULT_TEMPLATE_PRESET),
        &adamantine_config::template_presets_dir(),
    )
}

/// Binds the stored session to the character with `slug`, or to none with `None`. The
/// session's system prompt and listed name follow the card; its messages are left as they are.
///
/// Errors with [`SessionStoreError::NotFound`] for an unknown session,
/// [`SessionStoreError::CharacterNotFound`] for an unknown card, and
/// [`SessionStoreError::GroupSession`] for a group, which a single character would replace.
pub fn set_session_character(
    db: &mut Database,
    session_id: &str,
    slug: Option<&str>,
    template: &ContextPreset,
) -> Result<(), SessionStoreError> {
    if open_session(db, session_id)?.characters.len() >= 2 {
        return Err(SessionStoreError::GroupSession {
            id: session_id.to_owned(),
        });
    }
    let binding = match slug {
        Some(slug) => Some(binding_for(slug, &require_character(db, slug)?, template)),
        None => None,
    };
    db.set_session_character(session_id, binding.as_ref())?;
    Ok(())
}

/// Gives the stored session the persona with `slug`, or none with `None`.
///
/// Errors with [`SessionStoreError::NotFound`] for an unknown session and
/// [`SessionStoreError::PersonaNotFound`] for an unknown persona.
pub fn set_session_persona(
    db: &Database,
    session_id: &str,
    slug: Option<&str>,
) -> Result<(), SessionStoreError> {
    if let Some(slug) = slug {
        require_persona(db, slug)?;
    }
    db.set_session_persona(session_id, slug)?;
    Ok(())
}

/// Loads the card with `slug`, or errors with [`SessionStoreError::CharacterNotFound`].
pub(crate) fn require_character(
    db: &Database,
    slug: &str,
) -> Result<CharacterCard, SessionStoreError> {
    if !db
        .list_characters()?
        .iter()
        .any(|(stored, _)| stored == slug)
    {
        return Err(SessionStoreError::CharacterNotFound {
            slug: slug.to_owned(),
        });
    }
    Ok(db.load_character(slug)?)
}

/// Loads the persona with `slug`, or errors with [`SessionStoreError::PersonaNotFound`].
pub(crate) fn require_persona(db: &Database, slug: &str) -> Result<PersonaFile, SessionStoreError> {
    if !db.list_personas()?.iter().any(|(stored, _)| stored == slug) {
        return Err(SessionStoreError::PersonaNotFound {
            slug: slug.to_owned(),
        });
    }
    Ok(db.load_persona(slug)?)
}

pub(crate) fn binding_for(
    slug: &str,
    card: &CharacterCard,
    template: &ContextPreset,
) -> CharacterBinding {
    CharacterBinding {
        slug: slug.to_owned(),
        display_name: card.name.clone(),
        system_prompt: build_system_prompt(card, Some(template)),
    }
}

/// The card's greeting as the first assistant message, with `{{char}}` and `{{user}}` filled
/// in, or `None` when the card has no greeting.
pub(crate) fn greeting(card: &CharacterCard, user: Option<&PersonaFile>) -> Option<Message> {
    if card.first_mes.is_empty() {
        return None;
    }
    let user_name = user
        .map(|persona| persona.name.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(UNNAMED_USER);
    Some(Message::new(
        Role::Assistant,
        apply_template_vars(&card.first_mes, &card.name, user_name),
    ))
}

fn short_description(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= DESCRIPTION_CHARS {
        return one_line;
    }
    let mut cut: String = one_line.chars().take(DESCRIPTION_CHARS).collect();
    cut.push('\u{2026}');
    cut
}

#[cfg(test)]
pub(crate) mod tests {
    use adamantine_core::character::slugify;
    use adamantine_core::group_chat::CharacterAttachment;
    use adamantine_core::session::Session;
    use tempfile::TempDir;

    use super::*;
    use crate::sessions_store;

    pub(crate) fn database() -> (TempDir, Database) {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Database::open(&dir.path().join("data.db"), None).expect("database opens");
        (dir, db)
    }

    pub(crate) fn import_card(
        db: &Database,
        name: &str,
        description: &str,
        greeting: &str,
    ) -> String {
        let card = CharacterCard {
            name: name.to_owned(),
            description: description.to_owned(),
            first_mes: greeting.to_owned(),
            ..CharacterCard::default()
        };
        let slug = slugify(name);
        db.insert_character(&slug, &card).expect("card is stored");
        slug
    }

    pub(crate) fn import_persona(db: &Database, name: &str, text: &str) -> String {
        let slug = slugify(name);
        db.insert_persona(
            &slug,
            &PersonaFile {
                name: name.to_owned(),
                persona: text.to_owned(),
            },
        )
        .expect("persona is stored");
        slug
    }

    fn template() -> ContextPreset {
        resolve_template_preset(DEFAULT_TEMPLATE_PRESET, std::path::Path::new("no-such-dir"))
    }

    #[test]
    fn characters_are_listed_by_name_with_a_one_line_description() {
        let (_dir, db) = database();
        import_card(&db, "Zed", "Last\nin line", "");
        import_card(&db, "Ada Lovelace", "A mathematician.", "");

        let entries = list_characters(&db).expect("listing works");

        assert_eq!(
            entries,
            [
                CharacterEntry {
                    slug: "ada-lovelace".to_owned(),
                    name: "Ada Lovelace".to_owned(),
                    description: "A mathematician.".to_owned(),
                },
                CharacterEntry {
                    slug: "zed".to_owned(),
                    name: "Zed".to_owned(),
                    description: "Last in line".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn a_long_description_is_cut_with_an_ellipsis() {
        let (_dir, db) = database();
        import_card(&db, "Ada", &"word ".repeat(60), "");

        let description = list_characters(&db)
            .expect("listing works")
            .remove(0)
            .description;

        assert_eq!(description.chars().count(), DESCRIPTION_CHARS + 1);
        assert!(description.ends_with('\u{2026}'), "{description}");
    }

    #[test]
    fn personas_are_listed_by_name_with_a_description() {
        let (_dir, db) = database();
        import_persona(&db, "Me", "A curious person.");
        import_persona(&db, "Alt", "");

        let entries = list_personas(&db).expect("listing works");

        let shown: Vec<(&str, &str, &str)> = entries
            .iter()
            .map(|e| (e.slug.as_str(), e.name.as_str(), e.description.as_str()))
            .collect();
        assert_eq!(
            shown,
            [("alt", "Alt", ""), ("me", "Me", "A curious person.")]
        );
    }

    #[test]
    fn an_empty_store_lists_nothing() {
        let (_dir, db) = database();

        assert!(list_characters(&db).expect("listing works").is_empty());
        assert!(list_personas(&db).expect("listing works").is_empty());
    }

    #[test]
    fn choosing_a_character_is_stored_with_its_prompt_and_name_and_keeps_the_messages() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada Lovelace", "A mathematician.", "Hello!");
        let id = sessions_store::create_session(&mut db).expect("session is created");
        let mut with_message = Session::default();
        with_message
            .tree
            .push(None, Message::new(Role::User, "Hi".to_owned()));
        db.save_session(&id, &with_message)
            .expect("message is stored");

        set_session_character(&mut db, &id, Some(&slug), &template()).expect("character is set");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.character.as_deref(), Some("ada-lovelace"));
        assert_eq!(stored.characters.len(), 1);
        let prompt = stored.system_prompt.expect("a system prompt is stored");
        assert!(prompt.contains("Ada Lovelace"), "{prompt}");
        assert!(prompt.contains("A mathematician."), "{prompt}");
        assert_eq!(stored.tree.node_count(), 1);
        let listed = sessions_store::list_sessions(&db).expect("listing works");
        assert_eq!(listed[0].name, "Ada Lovelace");
        assert_eq!(listed[0].character.as_deref(), Some("Ada Lovelace"));
    }

    #[test]
    fn choosing_no_character_clears_it() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "A mathematician.", "");
        let id = sessions_store::create_session(&mut db).expect("session is created");
        set_session_character(&mut db, &id, Some(&slug), &template()).expect("character is set");

        set_session_character(&mut db, &id, None, &template()).expect("character is cleared");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.character, None);
        assert!(stored.characters.is_empty());
        assert_eq!(stored.system_prompt, None);
    }

    #[test]
    fn an_unknown_character_is_refused_and_the_session_keeps_its_own() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "A mathematician.", "");
        let id = sessions_store::create_session(&mut db).expect("session is created");
        set_session_character(&mut db, &id, Some(&slug), &template()).expect("character is set");

        let error = set_session_character(&mut db, &id, Some("ghost"), &template())
            .expect_err("an unknown card is refused");

        assert!(matches!(error, SessionStoreError::CharacterNotFound { slug } if slug == "ghost"));
        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.character.as_deref(), Some("ada"));
    }

    #[test]
    fn an_unknown_session_is_refused() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "");

        let error = set_session_character(&mut db, "nope", Some(&slug), &template())
            .expect_err("an unknown session is refused");
        let persona_error =
            set_session_persona(&db, "nope", None).expect_err("an unknown session is refused");

        assert!(matches!(error, SessionStoreError::NotFound { id } if id == "nope"));
        assert!(matches!(persona_error, SessionStoreError::NotFound { id } if id == "nope"));
    }

    #[test]
    fn a_group_session_is_not_replaced_by_one_character() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "");
        let id = sessions_store::create_session(&mut db).expect("session is created");
        let group = Session {
            characters: vec![
                CharacterAttachment::new("a".to_owned()),
                CharacterAttachment::new("b".to_owned()),
            ],
            ..Session::default()
        };
        db.save_session(&id, &group).expect("group is stored");

        let error = set_session_character(&mut db, &id, Some(&slug), &template())
            .expect_err("a group is refused");

        assert!(matches!(error, SessionStoreError::GroupSession { .. }));
        assert_eq!(open_session(&db, &id).expect("opens").characters.len(), 2);
    }

    #[test]
    fn choosing_a_persona_is_stored_and_can_be_cleared() {
        let (_dir, mut db) = database();
        let slug = import_persona(&db, "Me", "A curious person.");
        let id = sessions_store::create_session(&mut db).expect("session is created");

        set_session_persona(&db, &id, Some(&slug)).expect("persona is set");
        assert_eq!(
            open_session(&db, &id).expect("opens").persona.as_deref(),
            Some("me")
        );

        set_session_persona(&db, &id, None).expect("persona is cleared");
        assert_eq!(open_session(&db, &id).expect("opens").persona, None);
    }

    #[test]
    fn an_unknown_persona_is_refused_and_the_session_keeps_its_own() {
        let (_dir, mut db) = database();
        let slug = import_persona(&db, "Me", "");
        let id = sessions_store::create_session(&mut db).expect("session is created");
        set_session_persona(&db, &id, Some(&slug)).expect("persona is set");

        let error = set_session_persona(&db, &id, Some("ghost")).expect_err("refused");

        assert!(matches!(error, SessionStoreError::PersonaNotFound { slug } if slug == "ghost"));
        assert_eq!(
            open_session(&db, &id).expect("opens").persona.as_deref(),
            Some("me")
        );
    }
}
