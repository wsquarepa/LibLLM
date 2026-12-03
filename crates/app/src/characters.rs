//! The characters and personas a session can use, and choosing them for a stored session. Every
//! operation is persisted before it returns.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::persona::{PersonaFile, PersonaId};
use adamantine_core::session::{Message, MessageTree, Role};
use adamantine_core::text::{error_chain, first_free_name, folded_name};
use adamantine_storage::DbError;
use adamantine_storage::db::{CharacterBinding, Database};

pub use adamantine_storage::db::LibraryEntry;

use crate::import::{ImportError, ImportItem, ImportKind, ImportSurface, read_file};
pub use crate::pictures::PictureError;
use crate::pictures::encode_png;
use crate::sessions_store::{SessionStoreError, open_session};

#[derive(Debug, thiserror::Error)]
pub enum CharacterImportError {
    #[error(transparent)]
    File(#[from] ImportError),
    #[error("failed to store character card {path}")]
    Storage {
        path: PathBuf,
        #[source]
        source: Box<DbError>,
    },
}

/// Reads a JSON or PNG file as a character card, with the file's bytes as the picture of a PNG
/// card. The checks are those of an import whose kind is chosen as Character card.
///
/// Errors as [`read_file`] does.
pub(crate) fn read_character_card(
    path: &Path,
) -> Result<(CharacterCard, Option<Vec<u8>>), ImportError> {
    let item = read_file(path, Some(ImportKind::CharacterCard), ImportSurface::Admc)?
        .into_items()
        .into_iter()
        .next();
    let Some(ImportItem::CharacterCard { card, picture, .. }) = item else {
        unreachable!("a file read as a character card yields one");
    };
    Ok((*card, picture))
}

/// Imports a JSON or PNG character card, returning its id and parsed card. A PNG
/// card's original picture is stored uncropped with the card in one database write.
///
/// Returns an error if the file or picture is invalid, or the card cannot be stored.
pub fn import_character(
    db: &Database,
    path: &Path,
) -> Result<(CharacterId, CharacterCard), CharacterImportError> {
    let (card, picture) = read_character_card(path)?;
    let id = db
        .insert_character_with_picture(&card, picture.as_deref())
        .map_err(|source| CharacterImportError::Storage {
            path: path.to_owned(),
            source: Box::new(source),
        })?;
    Ok((id, card))
}

/// Returns the card's About text if present. Errors for an unknown id or storage failure.
pub fn character_about(
    db: &Database,
    id: &CharacterId,
) -> Result<Option<String>, SessionStoreError> {
    Ok(db.load_character(id)?.about().map(str::to_owned))
}

/// Returns the character's optional, uncropped PNG bytes.
///
/// Errors for an unknown id or storage failure.
pub fn character_picture(
    db: &Database,
    id: &CharacterId,
) -> Result<Option<Vec<u8>>, SessionStoreError> {
    Ok(db.load_character_picture(id)?)
}

/// Returns the character picture's content key without loading its PNG bytes.
///
/// A missing character or picture returns `None`. A database read failure returns an error.
pub fn character_picture_key(
    db: &Database,
    id: &CharacterId,
) -> Result<Option<String>, SessionStoreError> {
    Ok(db.load_character_picture_key(id)?)
}

/// Returns uncropped PNG bytes for the given id and content key, if they still match.
///
/// A database read failure returns an error.
pub fn character_picture_for_key(
    db: &Database,
    id: &CharacterId,
    key: &str,
) -> Result<Option<Vec<u8>>, SessionStoreError> {
    Ok(db.load_character_picture_for_key(id, key)?)
}

/// Returns the persona's optional, uncropped PNG bytes.
///
/// Errors for an unknown id or storage failure.
pub fn persona_picture(
    db: &Database,
    id: &PersonaId,
) -> Result<Option<Vec<u8>>, SessionStoreError> {
    Ok(db.load_persona_picture(id)?)
}

/// Returns the persona picture's content key without loading its PNG bytes.
///
/// A missing persona or picture returns `None`. A database read failure returns an error.
pub fn persona_picture_key(
    db: &Database,
    id: &PersonaId,
) -> Result<Option<String>, SessionStoreError> {
    Ok(db.load_persona_picture_key(id)?)
}

/// Returns uncropped PNG bytes for the given id and content key, if they still match.
///
/// A database read failure returns an error.
pub fn persona_picture_for_key(
    db: &Database,
    id: &PersonaId,
    key: &str,
) -> Result<Option<Vec<u8>>, SessionStoreError> {
    Ok(db.load_persona_picture_for_key(id, key)?)
}

/// Stores PNG, JPEG, or WebP bytes as uncropped PNG for the character `id`.
///
/// Returns an error if the image cannot be converted or the character cannot be updated.
pub fn set_character_picture(
    db: &Database,
    id: &CharacterId,
    bytes: &[u8],
) -> Result<(), PictureError> {
    let png = encode_png(bytes)?;
    db.set_character_picture(id, &png)
        .map_err(SessionStoreError::from)?;
    Ok(())
}

/// Stores PNG, JPEG, or WebP bytes as uncropped PNG for the persona `id`.
///
/// Returns an error if the image cannot be converted or the persona cannot be updated.
pub fn set_persona_picture(
    db: &Database,
    id: &PersonaId,
    bytes: &[u8],
) -> Result<(), PictureError> {
    let png = encode_png(bytes)?;
    db.set_persona_picture(id, &png)
        .map_err(SessionStoreError::from)?;
    Ok(())
}

/// Re-encodes PNG, JPEG, or WebP bytes as the uncropped PNG a picture is stored as, for a
/// picture chosen into a draft that a later save stores.
///
/// Errors when the bytes are not such a picture or cannot be converted.
pub fn encode_picture(bytes: &[u8]) -> Result<Vec<u8>, PictureError> {
    encode_png(bytes)
}

/// Why a character card was not stored.
#[derive(Debug, thiserror::Error)]
pub enum CharacterSaveError {
    /// The name is empty or holds only whitespace.
    #[error("a character needs a name")]
    NameRequired,
    /// Another live card's name equals this one case-insensitively. `name` is that card's name
    /// as stored.
    #[error("a character named {name:?} already exists")]
    NameTaken { name: String },
    /// No live card has this id.
    #[error("character not found: {id}")]
    NotFound { id: CharacterId },
    #[error("failed to store character {id}")]
    Storage {
        id: CharacterId,
        #[source]
        source: DbError,
    },
    /// The database failed while storing a new character.
    #[error("failed to store the new character")]
    NotStored {
        #[source]
        source: DbError,
    },
}

/// Stores `card` as a new live card under a new UUID, and returns its id. `picture_png`, from
/// [`encode_picture`], is stored with it in the same write.
///
/// Errors with [`CharacterSaveError`] for a blank name, a name a live card has in any case, or a
/// storage failure; nothing is stored then.
pub fn create_character(
    db: &Database,
    card: &CharacterCard,
    picture_png: Option<&[u8]>,
) -> Result<CharacterId, CharacterSaveError> {
    db.insert_character_with_picture(card, picture_png)
        .map_err(|error| match error {
            DbError::BlankCharacterName => CharacterSaveError::NameRequired,
            DbError::CharacterNameInUse { name } => CharacterSaveError::NameTaken { name },
            source => CharacterSaveError::NotStored { source },
        })
}

/// An unsaved copy of a stored character: what the editor opens on, and a save stores.
#[derive(Debug, Clone)]
pub struct CharacterDuplicate {
    /// Every field of the source, named by [`copy_name`].
    pub card: CharacterCard,
    /// The source's uncropped PNG picture, if it has one.
    pub picture_png: Option<Vec<u8>>,
}

/// The first of "`source` (copy)", "`source` (copy 2)", "`source` (copy 3)" and so on that no
/// name in `taken` equals, ignoring case and surrounding whitespace as character and persona
/// names are.
pub fn copy_name<'a>(source: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: HashSet<String> = taken.into_iter().map(folded_name).collect();
    first_free_name(
        format!("{source} (copy)"),
        |number| format!("{source} (copy {number})"),
        |name| taken.contains(&folded_name(name)),
    )
}

/// Reads the live card `id` and its picture as an unsaved copy named against the live names.
/// Nothing is stored: a save of the copy does that, through [`create_character`].
///
/// Errors with [`SessionStoreError::CharacterNotFound`] for an unknown or deleted card, or
/// another [`SessionStoreError`] when the database cannot be read.
pub fn duplicate_character(
    db: &Database,
    id: &CharacterId,
) -> Result<CharacterDuplicate, SessionStoreError> {
    let source = require_character(db, id)?;
    let live = db.list_characters()?;
    let name = copy_name(&source.name, live.iter().map(|(_, name)| name.as_str()));
    Ok(CharacterDuplicate {
        card: CharacterCard { name, ..source },
        picture_png: db.load_character_picture(id)?,
    })
}

/// Overwrites every field of the live card `id` with `card`, in place, so that a changed name
/// renames it and every session keeps it, listed under the new name. `picture_png`, from
/// [`encode_picture`], replaces the picture in the same write; `None` keeps the stored one.
///
/// Errors with [`CharacterSaveError`] for a blank name, a name another live card has in any
/// case, an unknown or deleted card, or a storage failure; nothing changes then.
pub fn update_character(
    db: &mut Database,
    id: &CharacterId,
    card: &CharacterCard,
    picture_png: Option<&[u8]>,
) -> Result<(), CharacterSaveError> {
    match picture_png {
        Some(png) => db.replace_character(id, card, Some(png)),
        None => db.update_character(id, card),
    }
    .map_err(|error| match error {
        DbError::BlankCharacterName => CharacterSaveError::NameRequired,
        DbError::CharacterNameInUse { name } => CharacterSaveError::NameTaken { name },
        DbError::CharacterNotFound { id } => CharacterSaveError::NotFound { id },
        source => CharacterSaveError::Storage {
            id: id.clone(),
            source,
        },
    })
}

/// Why a persona was not stored.
#[derive(Debug, thiserror::Error)]
pub enum PersonaSaveError {
    /// The name is empty or holds only whitespace.
    #[error("a persona needs a name")]
    NameRequired,
    /// Another persona's name equals this one case-insensitively. `name` is that persona's name
    /// as stored.
    #[error("a persona named {name:?} already exists")]
    NameTaken { name: String },
    /// No persona has this id.
    #[error("persona not found: {id}")]
    NotFound { id: PersonaId },
    #[error("failed to store persona {id}")]
    Storage {
        id: PersonaId,
        #[source]
        source: DbError,
    },
    /// The database failed while storing a new persona.
    #[error("failed to store the new persona")]
    NotStored {
        #[source]
        source: DbError,
    },
}

/// Stores `persona` as a new persona under a new UUID, and returns its id. `picture_png`, from
/// [`encode_picture`], is stored with it in the same write.
///
/// Errors with [`PersonaSaveError`] for a blank name, a name another persona has in any case, or
/// a storage failure; nothing is stored then.
pub fn create_persona(
    db: &Database,
    persona: &PersonaFile,
    picture_png: Option<&[u8]>,
) -> Result<PersonaId, PersonaSaveError> {
    db.insert_persona_with_picture(persona, picture_png)
        .map_err(|error| match error {
            DbError::BlankPersonaName => PersonaSaveError::NameRequired,
            DbError::PersonaNameInUse { name } => PersonaSaveError::NameTaken { name },
            source => PersonaSaveError::NotStored { source },
        })
}

/// An unsaved copy of a stored persona: what the editor opens on, and a save stores.
#[derive(Debug, Clone)]
pub struct PersonaDuplicate {
    /// Every field of the source, named by [`copy_name`].
    pub persona: PersonaFile,
    /// The source's uncropped PNG picture, if it has one.
    pub picture_png: Option<Vec<u8>>,
}

/// Reads the persona `id` and its picture as an unsaved copy named against the stored names.
/// Nothing is stored: a save of the copy does that, through [`create_persona`].
///
/// Errors with [`SessionStoreError::PersonaNotFound`] for an unknown persona, or another
/// [`SessionStoreError`] when the database cannot be read.
pub fn duplicate_persona(
    db: &Database,
    id: &PersonaId,
) -> Result<PersonaDuplicate, SessionStoreError> {
    let source = require_persona(db, id)?;
    let stored = db.list_personas()?;
    let name = copy_name(&source.name, stored.iter().map(|(_, name)| name.as_str()));
    Ok(PersonaDuplicate {
        persona: PersonaFile { name, ..source },
        picture_png: db.load_persona_picture(id)?,
    })
}

/// Overwrites the name and text of the persona `id` with `persona`, in place, so that the
/// sessions and the default persona that name it keep it. `picture_png`, from
/// [`encode_picture`], replaces the picture in the same write; `None` keeps the stored one.
///
/// Errors with [`PersonaSaveError`] for a blank name, a name another persona has in any case, an
/// unknown persona, or a storage failure; nothing changes then.
pub fn update_persona(
    db: &Database,
    id: &PersonaId,
    persona: &PersonaFile,
    picture_png: Option<&[u8]>,
) -> Result<(), PersonaSaveError> {
    db.update_persona(id, persona, picture_png)
        .map_err(|error| match error {
            DbError::BlankPersonaName => PersonaSaveError::NameRequired,
            DbError::PersonaNameInUse { name } => PersonaSaveError::NameTaken { name },
            DbError::PersonaNotFound { id } => PersonaSaveError::NotFound { id },
            source => PersonaSaveError::Storage {
                id: id.clone(),
                source,
            },
        })
}

/// The authored objects the Library can browse.
pub struct LibraryEntries {
    pub characters: Vec<LibraryEntry<CharacterId>>,
    pub personas: Vec<LibraryEntry<PersonaId>>,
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
    /// The id a session stores.
    pub id: CharacterId,
    /// The name on the card.
    pub name: String,
    /// Why the card cannot be read, when it cannot. Such a card is listed but cannot be chosen.
    pub problem: Option<String>,
}

/// A stored persona as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaEntry {
    /// The id a session stores.
    pub id: PersonaId,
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
        .map(|(id, name)| match db.load_character(&id) {
            Ok(_) => CharacterEntry {
                id,
                name,
                problem: None,
            },
            Err(error) => {
                tracing::warn!(%id, error = %error_chain(&error), "characters.unreadable_card");
                CharacterEntry {
                    name,
                    id,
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
        .map(|(id, name)| match db.load_persona(&id) {
            Ok(_) => PersonaEntry {
                id,
                name,
                problem: None,
            },
            Err(error) => {
                tracing::warn!(%id, error = %error_chain(&error), "characters.unreadable_persona");
                PersonaEntry {
                    name,
                    id,
                    problem: Some(error_chain(&error)),
                }
            }
        })
        .collect())
}

/// Binds the stored session to the character `id`, or to none with `None`. The
/// session's listed name follows the card; its messages are left as they are.
///
/// Errors with [`SessionStoreError::NotFound`] for an unknown session,
/// [`SessionStoreError::CharacterNotFound`] for an unknown card, and
/// [`SessionStoreError::GroupSession`] for a group, which a single character would replace.
pub fn set_session_character(
    db: &mut Database,
    session_id: &str,
    id: Option<&CharacterId>,
) -> Result<(), SessionStoreError> {
    if open_session(db, session_id)?.is_group() {
        return Err(SessionStoreError::GroupSession {
            id: session_id.to_owned(),
        });
    }
    let binding = match id {
        Some(id) => Some(binding_for(id, &require_character(db, id)?)),
        None => None,
    };
    db.set_session_character(session_id, binding.as_ref())?;
    Ok(())
}

/// Gives the stored session the persona `id`, or none with `None`.
///
/// Errors with [`SessionStoreError::NotFound`] for an unknown session and
/// [`SessionStoreError::PersonaNotFound`] for an unknown persona.
pub fn set_session_persona(
    db: &Database,
    session_id: &str,
    id: Option<&PersonaId>,
) -> Result<(), SessionStoreError> {
    if let Some(id) = id {
        require_persona(db, id)?;
    }
    db.set_session_persona(session_id, id)?;
    Ok(())
}

/// Loads the live card `id`, or errors with [`SessionStoreError::CharacterNotFound`] for an
/// unknown or deleted one.
pub(crate) fn require_character(
    db: &Database,
    id: &CharacterId,
) -> Result<CharacterCard, SessionStoreError> {
    if !db.list_characters()?.iter().any(|(stored, _)| stored == id) {
        return Err(SessionStoreError::CharacterNotFound { id: id.clone() });
    }
    Ok(db.load_character(id)?)
}

/// Loads the persona `id`, or errors with [`SessionStoreError::PersonaNotFound`].
pub(crate) fn require_persona(
    db: &Database,
    id: &PersonaId,
) -> Result<PersonaFile, SessionStoreError> {
    if !db.list_personas()?.iter().any(|(stored, _)| stored == id) {
        return Err(SessionStoreError::PersonaNotFound { id: id.clone() });
    }
    Ok(db.load_persona(id)?)
}

pub(crate) fn binding_for(id: &CharacterId, card: &CharacterCard) -> CharacterBinding {
    CharacterBinding {
        id: id.clone(),
        name: card.name.clone(),
    }
}

/// Starts the empty `tree` with the card's greetings ([`CharacterCard::greetings`]) as sibling
/// first replies, in order, and opens it on the first of them: the first message, or the first
/// alternate greeting when the first message is blank. They are stored as written: `{{char}}`
/// and `{{user}}` are filled in when the chat is shown and when the prompt is built, so a
/// greeting follows a later change of persona.
pub(crate) fn start_with_greetings(tree: &mut MessageTree, card: &CharacterCard) {
    let mut first = None;
    for greeting in card.greetings() {
        let id = tree.push(None, Message::new(Role::Assistant, greeting.to_owned()));
        first.get_or_insert(id);
    }
    if first.is_some() {
        tree.set_head(first);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Cursor;

    use adamantine_core::group_chat::CharacterAttachment;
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
    ) -> CharacterId {
        let card = CharacterCard {
            name: name.to_owned(),
            description: description.to_owned(),
            first_mes: greeting.to_owned(),
            ..CharacterCard::default()
        };
        db.insert_character(&card).expect("card is stored")
    }

    pub(crate) fn import_persona(db: &Database, name: &str, text: &str) -> PersonaId {
        db.insert_persona(&PersonaFile {
            name: name.to_owned(),
            persona: text.to_owned(),
        })
        .expect("persona is stored")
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
        let stale = import_card(&db, "Stale", "", "");
        let raw = rusqlite::Connection::open(dir.path().join("data.db")).expect("opens");
        raw.execute(
            "UPDATE sessions SET character_id = ?1 WHERE id = ?2",
            [zed.to_string(), legacy],
        )
        .expect("a session without attachment rows is stored");
        raw.execute(
            "UPDATE sessions SET character_id = ?1 WHERE id = ?2",
            [stale.to_string(), group],
        )
        .expect("a group keeps a legacy column its attachments override");

        let library = list_library(&db).expect("the Library lists");

        fn counts<Id>(entries: &[LibraryEntry<Id>]) -> Vec<(String, u32)> {
            entries
                .iter()
                .map(|entry| (entry.name.clone(), entry.chat_count))
                .collect()
        }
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
        let zed = import_card(&db, "Zed", "Last\nin line", "");
        let ada = import_card(&db, "ada Lovelace", "A mathematician.", "");

        let entries = list_characters(&db).expect("listing works");

        assert_eq!(
            entries,
            [
                CharacterEntry {
                    id: ada,
                    name: "ada Lovelace".to_owned(),
                    problem: None,
                },
                CharacterEntry {
                    id: zed,
                    name: "Zed".to_owned(),
                    problem: None,
                },
            ]
        );
    }

    #[test]
    fn personas_are_listed_by_name() {
        let (_dir, db) = database();
        let me = import_persona(&db, "Me", "A curious person.");
        let alt = import_persona(&db, "alt", "");

        let entries = list_personas(&db).expect("listing works");

        let shown: Vec<(&PersonaId, &str)> =
            entries.iter().map(|e| (&e.id, e.name.as_str())).collect();
        assert_eq!(shown, [(&alt, "alt"), (&me, "Me")]);
    }

    #[test]
    fn an_unreadable_card_is_listed_as_unreadable_and_the_rest_still_list() {
        let (dir, db) = database();
        let ada = import_card(&db, "Ada", "A mathematician.", "");
        let broken = import_card(&db, "Broken", "", "");
        rusqlite::Connection::open(dir.path().join("data.db"))
            .expect("connection opens")
            .execute(
                "UPDATE characters SET alternate_greetings = 'not json' WHERE id = ?1",
                [broken.to_string()],
            )
            .expect("card is corrupted");

        let entries = list_characters(&db).expect("listing works");

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, ada);
        assert_eq!(entries[0].problem, None);
        assert_eq!(entries[1].id, broken);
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
        let me = import_persona(&db, "Me", "Fine.");
        let torn = import_persona(&db, "Torn", "");
        rusqlite::Connection::open(dir.path().join("data.db"))
            .expect("connection opens")
            .execute(
                "UPDATE personas SET persona = x'ff' WHERE id = ?1",
                [torn.to_string()],
            )
            .expect("persona is corrupted");

        let entries = list_personas(&db).expect("listing works");

        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, me);
        assert_eq!(entries[0].problem, None);
        assert_eq!(entries[1].id, torn);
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
        )
        .expect("session is created");

        set_session_persona(&db, &id, Some(&second)).expect("persona is changed");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(
            rendered_branch(&stored, &db).expect("branch renders")[0].content,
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
    fn choosing_a_character_is_stored_with_its_name_and_keeps_the_messages() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada Lovelace", "A mathematician.", "Hello!");
        let id = sessions_store::create_session(&mut db).expect("session is created");
        let mut with_message = Session::default();
        with_message
            .tree
            .push(None, Message::new(Role::User, "Hi".to_owned()));
        db.save_session(&id, &with_message)
            .expect("message is stored");

        set_session_character(&mut db, &id, Some(&ada)).expect("character is set");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.character, Some(ada));
        assert_eq!(stored.characters.len(), 1);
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
        set_session_character(&mut db, &id, Some(&slug)).expect("character is set");

        set_session_character(&mut db, &id, None).expect("character is cleared");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.character, None);
        assert!(stored.characters.is_empty());
    }

    #[test]
    fn an_unknown_character_is_refused_and_the_session_keeps_its_own() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "A mathematician.", "");
        let id = sessions_store::create_session(&mut db).expect("session is created");
        set_session_character(&mut db, &id, Some(&ada)).expect("character is set");
        let ghost = CharacterId::generate();

        let error = set_session_character(&mut db, &id, Some(&ghost))
            .expect_err("an unknown card is refused");

        assert!(matches!(error, SessionStoreError::CharacterNotFound { id } if id == ghost));
        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.character, Some(ada));
    }

    #[test]
    fn an_unknown_session_is_refused() {
        let (_dir, mut db) = database();
        let slug = import_card(&db, "Ada", "", "");

        let error = set_session_character(&mut db, "nope", Some(&slug))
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
                CharacterAttachment::new(import_card(&db, "A", "", "")),
                CharacterAttachment::new(import_card(&db, "B", "", "")),
            ],
            ..Session::default()
        };
        db.save_session(&id, &group).expect("group is stored");

        let error =
            set_session_character(&mut db, &id, Some(&slug)).expect_err("a group is refused");

        assert!(matches!(error, SessionStoreError::GroupSession { .. }));
        assert_eq!(open_session(&db, &id).expect("opens").characters.len(), 2);
    }

    #[test]
    fn choosing_a_persona_is_stored_and_can_be_cleared() {
        let (_dir, mut db) = database();
        let slug = import_persona(&db, "Me", "A curious person.");
        let id = sessions_store::create_session(&mut db).expect("session is created");

        set_session_persona(&db, &id, Some(&slug)).expect("persona is set");
        assert_eq!(open_session(&db, &id).expect("opens").persona, Some(slug));

        set_session_persona(&db, &id, None).expect("persona is cleared");
        assert_eq!(open_session(&db, &id).expect("opens").persona, None);
    }

    #[test]
    fn an_unknown_persona_is_refused_and_the_session_keeps_its_own() {
        let (_dir, mut db) = database();
        let me = import_persona(&db, "Me", "");
        let id = sessions_store::create_session(&mut db).expect("session is created");
        set_session_persona(&db, &id, Some(&me)).expect("persona is set");
        let ghost = PersonaId::generate();

        let error = set_session_persona(&db, &id, Some(&ghost)).expect_err("refused");

        assert!(matches!(error, SessionStoreError::PersonaNotFound { id } if id == ghost));
        assert_eq!(open_session(&db, &id).expect("opens").persona, Some(me));
    }

    #[test]
    fn an_update_refuses_a_blank_or_taken_name_and_keeps_the_picture_it_does_not_replace() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "Counts.", "");
        import_card(&db, "Bob", "", "");
        let original = png_of(1, 1);
        set_character_picture(&db, &ada, &original).expect("the picture is stored");
        let named = |name: &str| CharacterCard {
            name: name.to_owned(),
            description: "Writes programs.".to_owned(),
            ..CharacterCard::default()
        };

        for blank in ["", "  "] {
            let error = update_character(&mut db, &ada, &named(blank), None).expect_err("refused");
            assert!(
                matches!(error, CharacterSaveError::NameRequired),
                "{error:?}"
            );
        }
        let error = update_character(&mut db, &ada, &named(" bob "), None).expect_err("refused");
        assert!(
            matches!(&error, CharacterSaveError::NameTaken { name } if name == "Bob"),
            "{error:?}"
        );
        let ghost = CharacterId::generate();
        let error = update_character(&mut db, &ghost, &named("Ghost"), None).expect_err("refused");
        assert!(
            matches!(&error, CharacterSaveError::NotFound { id } if *id == ghost),
            "{error:?}"
        );
        assert_eq!(
            db.load_character(&ada).expect("read").description,
            "Counts."
        );

        update_character(&mut db, &ada, &named("ADA"), None).expect("its own name in any case");
        assert_eq!(db.load_character(&ada).expect("read").name, "ADA");
        assert_eq!(character_picture(&db, &ada).expect("read"), Some(original));

        let replacement = encode_picture(&png_of(3, 2)).expect("a PNG is a picture");
        update_character(&mut db, &ada, &named("Ada"), Some(&replacement)).expect("stored");
        assert_eq!(
            character_picture(&db, &ada).expect("read"),
            Some(replacement)
        );
        assert!(encode_picture(b"GIF89a").is_err());
    }

    #[test]
    fn a_copy_takes_the_first_copy_name_no_live_card_has_in_any_capitalisation() {
        assert_eq!(copy_name("Ada", []), "Ada (copy)");
        assert_eq!(copy_name("Ada", ["Bob (copy)"]), "Ada (copy)");
        assert_eq!(copy_name("Ada", ["ADA (Copy)"]), "Ada (copy 2)");
        assert_eq!(
            copy_name("Ada", ["Ada (copy)", "ada (COPY 2)", "Ada (copy 4)"]),
            "Ada (copy 3)"
        );
        assert_eq!(copy_name("Ada", ["Ada (copy 2)"]), "Ada (copy)");
    }

    #[test]
    fn a_duplicate_is_an_unsaved_copy_of_every_field_and_the_picture_under_a_free_name() {
        let (_dir, db) = database();
        let source = CharacterCard {
            name: "Ada".to_owned(),
            description: "Counts.".to_owned(),
            creator_notes: Some("A pioneer.".to_owned()),
            personality: "Curious".to_owned(),
            scenario: "A study".to_owned(),
            first_mes: "Good day.".to_owned(),
            mes_example: "<START>".to_owned(),
            system_prompt: "Be Ada.".to_owned(),
            post_history_instructions: "Stay in voice.".to_owned(),
            alternate_greetings: vec!["Hello.".to_owned(), "Well met.".to_owned()],
            author_note: Some(adamantine_core::author_note::AuthorNote {
                text: "Formal.".to_owned(),
                depth: 2,
                at_top: true,
            }),
        };
        let ada = db.insert_character(&source).expect("stored");
        let picture = png_of(2, 2);
        set_character_picture(&db, &ada, &picture).expect("the picture is stored");

        let first = duplicate_character(&db, &ada).expect("duplicated");

        assert_eq!(first.card.name, "Ada (copy)");
        assert_eq!(
            serde_json::to_value(CharacterCard {
                name: "Ada".to_owned(),
                ..first.card.clone()
            })
            .expect("serialized"),
            serde_json::to_value(&source).expect("serialized"),
            "every field but the name is copied"
        );
        assert_eq!(first.picture_png, Some(picture));
        assert_eq!(
            db.list_characters().expect("listed").len(),
            1,
            "a duplicate stores nothing until it is saved"
        );

        create_character(&db, &first.card, first.picture_png.as_deref()).expect("saved");
        let second = duplicate_character(&db, &ada).expect("duplicated");
        assert_eq!(second.card.name, "Ada (copy 2)");

        let renamed = CharacterCard {
            name: "ADA (COPY 2)".to_owned(),
            ..source.clone()
        };
        create_character(&db, &renamed, None).expect("saved");
        let third = duplicate_character(&db, &ada).expect("duplicated");
        assert_eq!(third.card.name, "Ada (copy 3)");

        let ghost = CharacterId::generate();
        assert!(matches!(
            duplicate_character(&db, &ghost),
            Err(SessionStoreError::CharacterNotFound { id }) if id == ghost
        ));
    }

    #[test]
    fn a_created_character_is_stored_with_its_picture_or_refused_for_its_name() {
        let (_dir, db) = database();
        import_card(&db, "Bob", "", "");
        let named = |name: &str| CharacterCard {
            name: name.to_owned(),
            description: "Writes programs.".to_owned(),
            ..CharacterCard::default()
        };
        let picture = encode_picture(&png_of(3, 2)).expect("a PNG is a picture");

        let ada = create_character(&db, &named("Ada"), Some(&picture)).expect("stored");

        assert_eq!(
            db.load_character(&ada).expect("read").description,
            "Writes programs."
        );
        assert_eq!(character_picture(&db, &ada).expect("read"), Some(picture));
        for blank in ["", "  "] {
            let error = create_character(&db, &named(blank), None).expect_err("refused");
            assert!(
                matches!(error, CharacterSaveError::NameRequired),
                "{error:?}"
            );
        }
        let error = create_character(&db, &named(" bob "), None).expect_err("refused");
        assert!(
            matches!(&error, CharacterSaveError::NameTaken { name } if name == "Bob"),
            "{error:?}"
        );
        assert_eq!(
            db.list_characters().expect("listed").len(),
            2,
            "a refused name stores nothing"
        );
    }

    fn written(name: &str, text: &str) -> PersonaFile {
        PersonaFile {
            name: name.to_owned(),
            persona: text.to_owned(),
        }
    }

    #[test]
    fn a_created_persona_is_stored_with_its_picture_or_refused_for_its_name() {
        let (_dir, db) = database();
        import_persona(&db, "Bob", "");
        let picture = encode_picture(&png_of(3, 2)).expect("a PNG is a picture");

        let ada = create_persona(&db, &written("Ada", "Counts."), Some(&picture)).expect("stored");

        assert_eq!(db.load_persona(&ada).expect("read").persona, "Counts.");
        assert_eq!(persona_picture(&db, &ada).expect("read"), Some(picture));
        for blank in ["", "  "] {
            let error = create_persona(&db, &written(blank, ""), None).expect_err("refused");
            assert!(matches!(error, PersonaSaveError::NameRequired), "{error:?}");
        }
        let error = create_persona(&db, &written(" bob ", ""), None).expect_err("refused");
        assert!(
            matches!(&error, PersonaSaveError::NameTaken { name } if name == "Bob"),
            "{error:?}"
        );
        assert_eq!(
            db.list_personas().expect("listed").len(),
            2,
            "a refused name stores nothing"
        );
    }

    #[test]
    fn a_persona_update_refuses_a_blank_taken_or_unknown_persona_and_keeps_the_picture_it_does_not_replace()
     {
        let (_dir, db) = database();
        let ada = import_persona(&db, "Ada", "Counts.");
        import_persona(&db, "Bob", "");
        let original = png_of(1, 1);
        set_persona_picture(&db, &ada, &original).expect("the picture is stored");

        for blank in ["", "  "] {
            let error = update_persona(&db, &ada, &written(blank, "x"), None).expect_err("refused");
            assert!(matches!(error, PersonaSaveError::NameRequired), "{error:?}");
        }
        let error = update_persona(&db, &ada, &written(" bob ", "x"), None).expect_err("refused");
        assert!(
            matches!(&error, PersonaSaveError::NameTaken { name } if name == "Bob"),
            "{error:?}"
        );
        let ghost = PersonaId::generate();
        let error = update_persona(&db, &ghost, &written("Ghost", ""), None).expect_err("refused");
        assert!(
            matches!(&error, PersonaSaveError::NotFound { id } if *id == ghost),
            "{error:?}"
        );
        assert_eq!(db.load_persona(&ada).expect("read").persona, "Counts.");

        update_persona(&db, &ada, &written("ADA", "Writes."), None)
            .expect("its own name in any case");
        assert_eq!(db.load_persona(&ada).expect("read").name, "ADA");
        assert_eq!(persona_picture(&db, &ada).expect("read"), Some(original));

        let replacement = encode_picture(&png_of(3, 2)).expect("a PNG is a picture");
        update_persona(&db, &ada, &written("Ada", "Writes."), Some(&replacement)).expect("stored");
        assert_eq!(persona_picture(&db, &ada).expect("read"), Some(replacement));
    }

    #[test]
    fn a_persona_duplicate_is_an_unsaved_copy_with_the_picture_under_a_free_name() {
        let (_dir, db) = database();
        let ada = import_persona(&db, "Ada", "Counts.");
        let picture = png_of(2, 2);
        set_persona_picture(&db, &ada, &picture).expect("the picture is stored");

        let first = duplicate_persona(&db, &ada).expect("duplicated");

        assert_eq!(first.persona.name, "Ada (copy)");
        assert_eq!(first.persona.persona, "Counts.");
        assert_eq!(first.picture_png, Some(picture));
        assert_eq!(
            db.list_personas().expect("listed").len(),
            1,
            "a duplicate stores nothing until it is saved"
        );

        create_persona(&db, &first.persona, first.picture_png.as_deref()).expect("saved");
        create_persona(&db, &written("ADA (COPY 2)", ""), None).expect("saved");
        let third = duplicate_persona(&db, &ada).expect("duplicated");
        assert_eq!(third.persona.name, "Ada (copy 3)");

        let ghost = PersonaId::generate();
        assert!(matches!(
            duplicate_persona(&db, &ghost),
            Err(SessionStoreError::PersonaNotFound { id }) if id == ghost
        ));
    }

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::new(width, height)
            .write_to(&mut png, ImageFormat::Png)
            .expect("the PNG is written");
        png.into_inner()
    }
}
