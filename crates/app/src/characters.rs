//! The characters and personas a session can use, and choosing them for a stored session. Every
//! operation is persisted before it returns.

use std::path::{Path, PathBuf};

use adamantine_core::character::{CharacterCard, build_system_prompt, slugify};
use adamantine_core::config::Config;
use adamantine_core::persona::PersonaFile;
use adamantine_core::preset::ContextPreset;
use adamantine_core::session::{Message, Role};
use adamantine_core::text::error_chain;
use adamantine_storage::DbError;
use adamantine_storage::db::{CharacterBinding, Database};

pub use adamantine_storage::db::LibraryEntry;

use crate::import::{ImportError, ImportItem, ImportKind, read_file};
pub use crate::pictures::PictureError;
use crate::pictures::encode_png;
use crate::presets::PresetLibrary;
use crate::sessions_store::{SessionStoreError, open_session};

#[derive(Debug, thiserror::Error)]
pub enum CharacterImportError {
    #[error(transparent)]
    File(#[from] ImportError),
    #[error("failed to store character card {path}")]
    Storage {
        path: PathBuf,
        #[source]
        source: DbError,
    },
}

/// Reads a JSON or PNG file as a character card, with the file's bytes as the picture of a PNG
/// card. The checks are those of an import whose kind is chosen as Character card.
///
/// Errors as [`read_file`] does.
pub(crate) fn read_character_card(
    path: &Path,
) -> Result<(CharacterCard, Option<Vec<u8>>), ImportError> {
    let item = read_file(path, Some(ImportKind::CharacterCard))?
        .into_items()
        .into_iter()
        .next();
    let Some(ImportItem::CharacterCard { card, picture }) = item else {
        unreachable!("a file read as a character card yields one");
    };
    Ok((*card, picture))
}

/// Imports a JSON or PNG character card, returning its slug and parsed card. A PNG
/// card's original picture is stored uncropped with the card in one database write.
///
/// Returns an error if the file or picture is invalid, or the card cannot be stored.
pub fn import_character(
    db: &Database,
    path: &Path,
) -> Result<(String, CharacterCard), CharacterImportError> {
    let (card, picture) = read_character_card(path)?;
    let slug = slugify(&card.name);
    db.insert_character_with_picture(&slug, &card, picture.as_deref())
        .map_err(|source| CharacterImportError::Storage {
            path: path.to_owned(),
            source,
        })?;
    Ok((slug, card))
}

/// Returns the card's About text if present. Errors for an unknown slug or storage failure.
pub fn character_about(db: &Database, slug: &str) -> Result<Option<String>, SessionStoreError> {
    Ok(db.load_character(slug)?.about().map(str::to_owned))
}

/// Returns the character's optional, uncropped PNG bytes.
///
/// Errors for an unknown slug or storage failure.
pub fn character_picture(db: &Database, slug: &str) -> Result<Option<Vec<u8>>, SessionStoreError> {
    Ok(db.load_character_picture(slug)?)
}

/// Returns the character picture's content key without loading its PNG bytes.
///
/// A missing character or picture returns `None`. A database read failure returns an error.
pub fn character_picture_key(
    db: &Database,
    slug: &str,
) -> Result<Option<String>, SessionStoreError> {
    Ok(db.load_character_picture_key(slug)?)
}

/// Returns uncropped PNG bytes for the given slug and content key, if they still match.
///
/// A database read failure returns an error.
pub fn character_picture_for_key(
    db: &Database,
    slug: &str,
    key: &str,
) -> Result<Option<Vec<u8>>, SessionStoreError> {
    Ok(db.load_character_picture_for_key(slug, key)?)
}

/// Returns the persona's optional, uncropped PNG bytes.
///
/// Errors for an unknown slug or storage failure.
pub fn persona_picture(db: &Database, slug: &str) -> Result<Option<Vec<u8>>, SessionStoreError> {
    Ok(db.load_persona_picture(slug)?)
}

/// Returns the persona picture's content key without loading its PNG bytes.
///
/// A missing persona or picture returns `None`. A database read failure returns an error.
pub fn persona_picture_key(db: &Database, slug: &str) -> Result<Option<String>, SessionStoreError> {
    Ok(db.load_persona_picture_key(slug)?)
}

/// Returns uncropped PNG bytes for the given slug and content key, if they still match.
///
/// A database read failure returns an error.
pub fn persona_picture_for_key(
    db: &Database,
    slug: &str,
    key: &str,
) -> Result<Option<Vec<u8>>, SessionStoreError> {
    Ok(db.load_persona_picture_for_key(slug, key)?)
}

/// Stores PNG, JPEG, or WebP bytes as uncropped PNG for the character with this slug.
///
/// Returns an error if the image cannot be converted or the character cannot be updated.
pub fn set_character_picture(db: &Database, slug: &str, bytes: &[u8]) -> Result<(), PictureError> {
    let png = encode_png(bytes)?;
    db.set_character_picture(slug, &png)
        .map_err(SessionStoreError::from)?;
    Ok(())
}

/// Stores PNG, JPEG, or WebP bytes as uncropped PNG for the persona with this slug.
///
/// Returns an error if the image cannot be converted or the persona cannot be updated.
pub fn set_persona_picture(db: &Database, slug: &str, bytes: &[u8]) -> Result<(), PictureError> {
    let png = encode_png(bytes)?;
    db.set_persona_picture(slug, &png)
        .map_err(SessionStoreError::from)?;
    Ok(())
}

/// The authored objects the Library can browse.
pub struct LibraryEntries {
    pub characters: Vec<LibraryEntry>,
    pub personas: Vec<LibraryEntry>,
}

/// Returns the Library's objects and their session counts in name order.
/// Returns an error if the database cannot list either kind.
pub fn list_library(db: &Database) -> Result<LibraryEntries, SessionStoreError> {
    Ok(LibraryEntries {
        characters: db.library_characters()?,
        personas: db.library_personas()?,
    })
}

/// An imported character card as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterEntry {
    /// The key a session stores and the CLI accepts for `--character`.
    pub slug: String,
    /// The name on the card.
    pub name: String,
    /// Why the card cannot be read, when it cannot. Such a card is listed but cannot be chosen.
    pub problem: Option<String>,
}

/// A stored persona as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaEntry {
    /// The key a session stores and the CLI accepts for `--persona`.
    pub slug: String,
    /// The name the persona gives the user.
    pub name: String,
    /// Why the persona cannot be read, when it cannot. Such a persona is listed but cannot be
    /// chosen.
    pub problem: Option<String>,
}

/// Every imported character card, ordered by name. A card that cannot be read is listed with
/// the reason in [`CharacterEntry::problem`], so one bad card does not hide the
/// others.
pub fn list_characters(db: &Database) -> Result<Vec<CharacterEntry>, SessionStoreError> {
    Ok(db
        .list_characters()?
        .into_iter()
        .map(|(slug, name)| match db.load_character(&slug) {
            Ok(_) => CharacterEntry {
                slug,
                name,
                problem: None,
            },
            Err(error) => {
                tracing::warn!(slug = %slug, error = %error_chain(&error), "characters.unreadable_card");
                CharacterEntry {
                    name,
                    slug,
                    problem: Some(error_chain(&error)),
                }
            }
        })
        .collect())
}

/// Every stored persona, ordered by name. One that cannot be read is listed with
/// the reason in [`PersonaEntry::problem`].
pub fn list_personas(db: &Database) -> Result<Vec<PersonaEntry>, SessionStoreError> {
    Ok(db
        .list_personas()?
        .into_iter()
        .map(|(slug, name)| match db.load_persona(&slug) {
            Ok(_) => PersonaEntry {
                slug,
                name,
                problem: None,
            },
            Err(error) => {
                tracing::warn!(slug = %slug, error = %error_chain(&error), "characters.unreadable_persona");
                PersonaEntry {
                    name,
                    slug,
                    problem: Some(error_chain(&error)),
                }
            }
        })
        .collect())
}

/// The context preset the config chooses, which shapes a character's system prompt. A choice
/// that matches no preset gives the default one. Errors if the library cannot be read.
pub fn context_preset(db: &Database, config: &Config) -> Result<ContextPreset, DbError> {
    Ok(PresetLibrary::load(db)?.context(config).preset.clone())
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
    if open_session(db, session_id)?.is_group() {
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
        name: card.name.clone(),
        system_prompt: build_system_prompt(card, Some(template)),
    }
}

/// The card's greeting as the first assistant message, or `None` when the card has none. It is
/// stored as written: `{{char}}` and `{{user}}` are filled in when the chat is shown and when
/// the prompt is built, so the greeting follows a later change of persona.
pub(crate) fn greeting(card: &CharacterCard) -> Option<Message> {
    if card.first_mes.is_empty() {
        return None;
    }
    Some(Message::new(Role::Assistant, card.first_mes.clone()))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Cursor;

    use adamantine_core::character::slugify;
    use adamantine_core::group_chat::CharacterAttachment;
    use adamantine_core::preset::builtin_context_presets;
    use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
    use adamantine_core::session::Session;
    use image::ImageFormat;
    use tempfile::TempDir;

    use super::*;
    use crate::display::DisplaySettings;
    use crate::prompt::rendered_branch;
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
        builtin_context_presets().remove(0).preset
    }

    #[test]
    fn chosen_pictures_are_reencoded_as_uncropped_png_for_characters_and_personas() {
        let (_dir, db) = database();
        let character = import_card(&db, "Ada", "", "");
        let persona = import_persona(&db, "Charles", "");
        assert_eq!(character_picture(&db, &character).unwrap(), None);
        assert_eq!(persona_picture(&db, &persona).unwrap(), None);

        let original = image::RgbImage::from_fn(4, 2, |x, y| {
            image::Rgb([(x * 60) as u8, (y * 200) as u8, 20])
        });
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
            let mut input = Cursor::new(Vec::new());
            original.write_to(&mut input, format).unwrap();
            let input = input.into_inner();
            let expected = image::load_from_memory_with_format(&input, format)
                .unwrap()
                .into_rgb8();

            set_character_picture(&db, &character, &input).unwrap();
            set_persona_picture(&db, &persona, &input).unwrap();
            for stored in [
                character_picture(&db, &character).unwrap().unwrap(),
                persona_picture(&db, &persona).unwrap().unwrap(),
            ] {
                assert_eq!(image::guess_format(&stored).unwrap(), ImageFormat::Png);
                let decoded = image::load_from_memory(&stored).unwrap().into_rgb8();
                assert_eq!(decoded.dimensions(), (4, 2));
                assert_eq!(decoded, expected);
            }
        }

        let previous = persona_picture(&db, &persona).unwrap();
        assert!(set_persona_picture(&db, &persona, b"GIF89a").is_err());
        assert!(set_persona_picture(&db, &persona, b"\x89PNG\r\n\x1a\n").is_err());
        assert_eq!(persona_picture(&db, &persona).unwrap(), previous);
    }

    #[test]
    fn the_library_counts_each_session_linked_to_a_character_or_persona_once() {
        let (dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let zed = import_card(&db, "Zed", "", "");
        let me = import_persona(&db, "Me", "Mine.");
        sessions_store::create_chat(
            &mut db,
            &sessions_store::NewChat {
                character: &ada,
                persona: Some(&me),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
            &template(),
        )
        .expect("a solo session is created");
        let group = sessions_store::create_session(&mut db).expect("session is created");
        db.save_session(
            &group,
            &Session {
                characters: vec![
                    CharacterAttachment::new(ada.clone()),
                    CharacterAttachment::new(zed.clone()),
                ],
                ..Session::default()
            },
        )
        .expect("group is stored");
        let legacy = sessions_store::create_session(&mut db).expect("session is created");
        let raw = rusqlite::Connection::open(dir.path().join("data.db")).expect("opens");
        raw.execute(
            "UPDATE sessions SET character = ?1 WHERE id = ?2",
            [&zed, &legacy],
        )
        .expect("a session without attachment rows is stored");
        raw.execute(
            "UPDATE sessions SET character = ?1 WHERE id = ?2",
            [&"stale".to_owned(), &group],
        )
        .expect("a group keeps a legacy column its attachments override");
        import_card(&db, "Stale", "", "");

        let library = list_library(&db).expect("the Library lists");

        let counts = |entries: &[LibraryEntry]| -> Vec<(String, u32)> {
            entries
                .iter()
                .map(|entry| (entry.name.clone(), entry.chat_count))
                .collect()
        };
        assert_eq!(
            counts(&library.characters),
            [
                ("Ada".to_owned(), 2),
                ("Stale".to_owned(), 0),
                ("Zed".to_owned(), 2)
            ]
        );
        assert_eq!(counts(&library.personas), [("Me".to_owned(), 1)]);
        assert_eq!(library.personas[0].about.as_deref(), Some("Mine."));
        assert_eq!(library.personas[0].picture_key, None);
        set_persona_picture(
            &db,
            &me,
            include_bytes!("../../cli/tests/fixtures/ada-card.png"),
        )
        .expect("the persona picture is stored");
        assert_eq!(
            list_library(&db).expect("the Library lists").personas[0].picture_key,
            persona_picture_key(&db, &me).expect("the key is read")
        );
    }

    #[test]
    fn characters_are_listed_by_name() {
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
                    problem: None,
                },
                CharacterEntry {
                    slug: "zed".to_owned(),
                    name: "Zed".to_owned(),
                    problem: None,
                },
            ]
        );
    }

    #[test]
    fn personas_are_listed_by_name() {
        let (_dir, db) = database();
        import_persona(&db, "Me", "A curious person.");
        import_persona(&db, "Alt", "");

        let entries = list_personas(&db).expect("listing works");

        let shown: Vec<(&str, &str)> = entries
            .iter()
            .map(|e| (e.slug.as_str(), e.name.as_str()))
            .collect();
        assert_eq!(shown, [("alt", "Alt"), ("me", "Me")]);
    }

    #[test]
    fn an_unreadable_card_is_listed_as_unreadable_and_the_rest_still_list() {
        let (dir, db) = database();
        import_card(&db, "Ada", "A mathematician.", "");
        import_card(&db, "Broken", "", "");
        rusqlite::Connection::open(dir.path().join("data.db"))
            .expect("connection opens")
            .execute(
                "UPDATE characters SET alternate_greetings = 'not json' WHERE slug = 'broken'",
                [],
            )
            .expect("card is corrupted");

        let entries = list_characters(&db).expect("listing works");

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].slug, "ada");
        assert_eq!(entries[0].problem, None);
        assert_eq!(entries[1].slug, "broken");
        assert_eq!(entries[1].name, "Broken");
        let problem = entries[1]
            .problem
            .as_deref()
            .expect("a problem is reported");
        assert!(problem.contains("alternate_greetings"), "{problem}");
    }

    #[test]
    fn an_unreadable_persona_is_listed_as_unreadable_and_the_rest_still_list() {
        let (dir, db) = database();
        import_persona(&db, "Me", "Fine.");
        import_persona(&db, "Torn", "");
        rusqlite::Connection::open(dir.path().join("data.db"))
            .expect("connection opens")
            .execute(
                "UPDATE personas SET persona = x'ff' WHERE slug = 'torn'",
                [],
            )
            .expect("persona is corrupted");

        let entries = list_personas(&db).expect("listing works");

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].slug, "me");
        assert_eq!(entries[0].problem, None);
        assert_eq!(entries[1].slug, "torn");
        assert!(entries[1].problem.is_some());
    }

    #[test]
    fn the_greeting_and_the_prompt_follow_a_persona_chosen_after_the_chat_was_created() {
        let (_dir, mut db) = database();
        let card = import_card(&db, "Ada", "", "Good day, {{user}}.");
        let first = import_persona(&db, "Charles", "An inventor.");
        let second = import_persona(&db, "Babbage", "A tinkerer.");
        let id = sessions_store::create_chat(
            &mut db,
            &sessions_store::NewChat {
                character: &card,
                persona: Some(&first),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
            &template(),
        )
        .expect("session is created");

        set_session_persona(&db, &id, Some(&second)).expect("persona is changed");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(
            rendered_branch(&stored, Some(&db)).expect("branch renders")[0].content,
            "Good day, Babbage."
        );
        assert_eq!(stored.tree.branch_path()[0].content, "Good day, {{user}}.");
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
        let listed = sessions_store::list_sessions(&db, &DisplaySettings::new(&[], None))
            .expect("listing works");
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
