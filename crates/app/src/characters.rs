//! The characters and personas a session can use, and choosing them for a stored session. Every
//! operation is persisted before it returns.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use adamantine_config::ConfigError;
use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::persona::{PersonaFile, PersonaId};
use adamantine_core::session::{Message, MessageTree, Role, Session};
use adamantine_core::text::{error_chain, first_free_name, folded_name};
use adamantine_storage::DbError;
use adamantine_storage::db::{CharacterBinding, Database};

pub use adamantine_storage::db::LibraryEntry;

use crate::import::{ImportError, ImportItem, ImportKind, ImportSurface, read_file};
pub use crate::pictures::PictureError;
use crate::pictures::encode_png;
use crate::sessions_store::{ChatRole, SessionStoreError, open_session};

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

/// The id of a character or persona, which a save of either refuses alike.
pub trait RoleId: Clone + std::fmt::Display + std::fmt::Debug {
    /// What the user calls an object of this kind: `character` or `persona`.
    const NOUN: &'static str;

    /// The refusal `error` is when a save of this kind returns it: a blank name, a name in use,
    /// or no such object. Any other error comes back as it was.
    fn refusal(error: DbError) -> Result<RoleSaveError<Self>, DbError>;
}

impl RoleId for CharacterId {
    const NOUN: &'static str = "character";

    fn refusal(error: DbError) -> Result<RoleSaveError<Self>, DbError> {
        match error {
            DbError::BlankCharacterName => Ok(RoleSaveError::NameRequired),
            DbError::CharacterNameInUse { name } => Ok(RoleSaveError::NameTaken { name }),
            DbError::CharacterNotFound { id } => Ok(RoleSaveError::NotFound { id }),
            other => Err(other),
        }
    }
}

impl RoleId for PersonaId {
    const NOUN: &'static str = "persona";

    fn refusal(error: DbError) -> Result<RoleSaveError<Self>, DbError> {
        match error {
            DbError::BlankPersonaName => Ok(RoleSaveError::NameRequired),
            DbError::PersonaNameInUse { name } => Ok(RoleSaveError::NameTaken { name }),
            DbError::PersonaNotFound { id } => Ok(RoleSaveError::NotFound { id }),
            other => Err(other),
        }
    }
}

/// Why a character card or persona was not stored.
#[derive(Debug, thiserror::Error)]
pub enum RoleSaveError<Id: RoleId> {
    /// The name is empty or holds only whitespace.
    #[error("a {} needs a name", Id::NOUN)]
    NameRequired,
    /// Another one's name equals this one case-insensitively: a live card for a character.
    /// `name` is that one's name as stored.
    #[error("a {} named {name:?} already exists", Id::NOUN)]
    NameTaken { name: String },
    /// None has this id; for a character, no live card.
    #[error(
        "this {} no longer exists, so the changes cannot be saved to it",
        Id::NOUN
    )]
    NotFound { id: Id },
    #[error("failed to store {} {id}", Id::NOUN)]
    Storage {
        id: Id,
        #[source]
        source: DbError,
    },
    /// The database failed while storing a new one.
    #[error("failed to store the new {}", Id::NOUN)]
    NotStored {
        #[source]
        source: DbError,
    },
}

impl<Id: RoleId> RoleSaveError<Id> {
    /// The error a database write creating a new one returned.
    fn of_create(error: DbError) -> Self {
        Id::refusal(error).unwrap_or_else(|source| Self::NotStored { source })
    }

    /// The error a database write changing the stored `id` returned.
    fn of_update(id: &Id, error: DbError) -> Self {
        Id::refusal(error).unwrap_or_else(|source| Self::Storage {
            id: id.clone(),
            source,
        })
    }
}

/// Why a character card was not stored.
pub type CharacterSaveError = RoleSaveError<CharacterId>;

/// Why a persona was not stored.
pub type PersonaSaveError = RoleSaveError<PersonaId>;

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
        .map_err(CharacterSaveError::of_create)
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
    .map_err(|error| CharacterSaveError::of_update(id, error))
}

/// Stores `card` over the live card `id`, or as a new card when `id` is `None`, and returns the
/// id it is stored under. `picture_png` is as [`update_character`] and [`create_character`] take
/// it.
///
/// Errors as [`update_character`] or [`create_character`] does; nothing changes then.
pub fn save_character(
    db: &mut Database,
    id: Option<CharacterId>,
    card: &CharacterCard,
    picture_png: Option<&[u8]>,
) -> Result<CharacterId, CharacterSaveError> {
    match id {
        Some(id) => {
            update_character(db, &id, card, picture_png)?;
            Ok(id)
        }
        None => create_character(db, card, picture_png),
    }
}

/// Reads the live card `id` for the editor to open on.
///
/// Errors with [`SessionStoreError::CharacterNotFound`] for an unknown or deleted card, or
/// another [`SessionStoreError`] when the database cannot be read.
pub fn character_to_edit(
    db: &Database,
    id: &CharacterId,
) -> Result<CharacterCard, SessionStoreError> {
    require_character(db, id)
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
        .map_err(PersonaSaveError::of_create)
}

/// A persona and its picture as the editor opens on them: a stored persona, or an unsaved copy
/// of one that a save stores.
#[derive(Debug, Clone)]
pub struct PersonaDraft {
    /// Every field of the persona; a copy's name is made by [`copy_name`].
    pub persona: PersonaFile,
    /// The persona's uncropped PNG picture, if it has one.
    pub picture_png: Option<Vec<u8>>,
}

/// Reads the persona `id` and its picture as an unsaved copy named against the stored names.
/// Nothing is stored: a save of the copy does that, through [`create_persona`].
///
/// Errors with [`SessionStoreError::PersonaNotFound`] for an unknown persona, or another
/// [`SessionStoreError`] when the database cannot be read.
pub fn duplicate_persona(db: &Database, id: &PersonaId) -> Result<PersonaDraft, SessionStoreError> {
    let source = db.load_persona(id)?;
    let stored = db.list_personas()?;
    let name = copy_name(&source.name, stored.iter().map(|(_, name)| name.as_str()));
    Ok(PersonaDraft {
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
        .map_err(|error| PersonaSaveError::of_update(id, error))
}

/// Reads the persona `id` and its picture for the editor to open on.
///
/// Errors with [`SessionStoreError::PersonaNotFound`] for an unknown persona, or another
/// [`SessionStoreError`] when the database cannot be read.
pub fn persona_to_edit(db: &Database, id: &PersonaId) -> Result<PersonaDraft, SessionStoreError> {
    Ok(PersonaDraft {
        persona: db.load_persona(id)?,
        picture_png: db.load_persona_picture(id)?,
    })
}

/// Stores `persona` over the persona `id`, or as a new persona when `id` is `None`, and returns
/// the id it is stored under. `picture_png` is as [`update_persona`] and [`create_persona`] take
/// it.
///
/// Errors as [`update_persona`] or [`create_persona`] does; nothing changes then.
pub fn save_persona(
    db: &Database,
    id: Option<PersonaId>,
    persona: &PersonaFile,
    picture_png: Option<&[u8]>,
) -> Result<PersonaId, PersonaSaveError> {
    match id {
        Some(id) => {
            update_persona(db, &id, persona, picture_png)?;
            Ok(id)
        }
        None => create_persona(db, persona, picture_png),
    }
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

/// Every stored persona's id and name, ordered by name, without reading the personas.
pub fn persona_names(db: &Database) -> Result<Vec<(PersonaId, String)>, SessionStoreError> {
    Ok(db.list_personas()?)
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

/// The names of a session's characters when every one of them is a deleted character, which
/// leaves the session nobody to answer as: sending in it is refused until another character is
/// chosen for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletedCast {
    /// The deleted characters' names, in attaching order.
    pub names: Vec<String>,
}

impl DeletedCast {
    /// The sentence naming the deleted characters, without a remedy, which differs between
    /// the desktop app and `admc`.
    pub fn deletion(&self) -> String {
        let quoted: Vec<String> = self.names.iter().map(|name| format!("{name:?}")).collect();
        let (noun, verb) = match quoted.len() {
            1 => ("character", "was"),
            _ => ("characters", "were"),
        };
        format!("this chat's {noun} {} {verb} deleted", quoted.join(", "))
    }
}

impl std::fmt::Display for DeletedCast {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}; choose another character to continue it",
            self.deletion()
        )
    }
}

/// The session's characters when every one of them is a deleted character, or `None` when it
/// has a live one or none at all. Errors when a character cannot be read.
pub fn deleted_cast(session: &Session, db: &Database) -> Result<Option<DeletedCast>, DbError> {
    if session.characters.is_empty() {
        return Ok(None);
    }
    let mut names = Vec::with_capacity(session.characters.len());
    for attached in &session.characters {
        let resolved = db.resolve_character(&attached.id)?;
        if !resolved.deleted {
            return Ok(None);
        }
        names.push(resolved.name);
    }
    Ok(Some(DeletedCast { names }))
}

/// A live card as a confirmation of its deletion names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterUsage {
    pub name: String,
    /// How many chats have it as their character or in their cast.
    pub chats: usize,
}

/// The live card `id`'s name and how many chats use it. Errors with
/// [`SessionStoreError::CharacterNotFound`] for an unknown or deleted card.
pub fn character_usage(
    db: &Database,
    id: &CharacterId,
) -> Result<CharacterUsage, SessionStoreError> {
    let resolved = db.resolve_character(id)?;
    if resolved.deleted {
        return Err(SessionStoreError::CharacterNotFound { id: id.clone() });
    }
    Ok(CharacterUsage {
        name: resolved.name,
        chats: db.count_sessions_with_character(id)?,
    })
}

/// Makes the live card `id` a deleted character: its content and picture are removed for good,
/// and its UUID and name stay so that the chats that used it keep their messages, named. It
/// leaves every list, picker and name lookup, and its name is free for another card. It leaves
/// every group cast, and a group left with one member becomes that member's one-character chat;
/// a one-character chat keeps it and refuses to send (see [`deleted_cast`]) until another card
/// is chosen. Returns how many chats used it.
///
/// Errors with [`SessionStoreError::CharacterNotFound`] for an unknown or deleted card, and
/// [`SessionStoreError::Storage`] when it cannot be stored; nothing changes then.
pub fn delete_character(db: &mut Database, id: &CharacterId) -> Result<usize, SessionStoreError> {
    let chats = db.delete_character(id)?;
    tracing::info!(%id, chats, "characters.delete");
    Ok(chats)
}

/// A persona as a confirmation of its deletion names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaUsage {
    pub name: String,
    /// How many chats use it.
    pub chats: usize,
    /// Whether `config.toml` names it the default persona for new chats.
    pub is_default: bool,
}

/// What deleting a persona changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaDeletion {
    /// How many chats used it, which go on without a persona.
    pub chats: usize,
    /// Whether it was the default persona, which `config.toml` no longer names.
    pub default_cleared: bool,
}

/// Why a persona's usage could not be read, or the persona could not be deleted.
#[derive(Debug, thiserror::Error)]
pub enum PersonaDeleteError {
    #[error(transparent)]
    Storage(#[from] SessionStoreError),
    #[error("config.toml could not be read to see whether the persona is the default")]
    ConfigUnreadable(#[source] ConfigError),
    /// The persona is deleted, but `config.toml` could not be read to see whether it names it
    /// the default persona.
    #[error(
        "the persona was deleted, but config.toml could not be read to see whether it names it \
         the default persona for new chats; if it does, choose another Default persona in \
         Settings › General, or remove default_persona from config.toml"
    )]
    DefaultUnknown(#[source] ConfigError),
    /// The persona is deleted, but `config.toml` still names it the default persona.
    #[error(
        "the persona was deleted, but config.toml could not be updated and still names it the \
         default persona for new chats; choose another Default persona in Settings › General, \
         or remove default_persona from config.toml"
    )]
    DefaultNotCleared(#[source] ConfigError),
}

/// The persona `id`'s name, how many chats use it, and whether the config at `config_path`
/// names it the default. Errors with [`SessionStoreError::PersonaNotFound`] for an unknown
/// persona and [`PersonaDeleteError::ConfigUnreadable`] when the config cannot be read.
pub fn persona_usage(
    db: &Database,
    config_path: &Path,
    id: &PersonaId,
) -> Result<PersonaUsage, PersonaDeleteError> {
    let persona = db.load_persona(id).map_err(SessionStoreError::from)?;
    let config =
        adamantine_config::load_at(config_path).map_err(PersonaDeleteError::ConfigUnreadable)?;
    Ok(PersonaUsage {
        name: persona.name,
        chats: db
            .count_sessions_with_persona(id)
            .map_err(SessionStoreError::from)?,
        is_default: config.default_persona.as_ref() == Some(id),
    })
}

/// Deletes the persona `id`: every chat that used it goes on without a persona, and when the
/// config at `config_path` names it the default persona, the config stops naming one. The
/// config is written once the database has committed, so a failed write leaves a default that
/// names no stored persona, which a new chat reports.
///
/// Errors with [`SessionStoreError::PersonaNotFound`] for an unknown persona and
/// [`SessionStoreError::Storage`] when it cannot be deleted; nothing changes then. Once the
/// persona is deleted, errors with [`PersonaDeleteError::DefaultUnknown`] when the config cannot
/// be read and [`PersonaDeleteError::DefaultNotCleared`] when it names the persona but cannot be
/// written.
pub fn delete_persona(
    db: &mut Database,
    config_path: &Path,
    id: &PersonaId,
) -> Result<PersonaDeletion, PersonaDeleteError> {
    let chats = db.delete_persona(id).map_err(SessionStoreError::from)?;
    let default_cleared = clear_default_persona(config_path, id)?;
    tracing::info!(%id, chats, default_cleared, "characters.delete_persona");
    Ok(PersonaDeletion {
        chats,
        default_cleared,
    })
}

/// Stops the config at `config_path` naming `id` the default persona, writing it only when it
/// does. Whether it did.
fn clear_default_persona(config_path: &Path, id: &PersonaId) -> Result<bool, PersonaDeleteError> {
    let mut config =
        adamantine_config::edit_at(config_path).map_err(PersonaDeleteError::DefaultUnknown)?;
    if config.default_persona.as_ref() != Some(id) {
        return Ok(false);
    }
    config.default_persona = None;
    config
        .save()
        .map_err(PersonaDeleteError::DefaultNotCleared)?;
    Ok(true)
}

/// Gives the stored session the live card `id` in place of its deleted characters. A chat's
/// character is chosen when it is created and cannot be changed while it exists, because every
/// turn is built from the character's current card and the history carries no speaker names, so
/// a switch would relabel every past reply. The session's listed name follows the card; its
/// messages are left as they are. A group whose members are all deleted characters becomes a
/// one-character session.
///
/// A chat created without a character has none to replace and so stays without one.
///
/// Errors with [`SessionStoreError::NotFound`] for an unknown session,
/// [`SessionStoreError::RoleLocked`] when the session has no character or a live one,
/// [`SessionStoreError::CharacterNotFound`] for an unknown or deleted card, and
/// [`SessionStoreError::Storage`] when it cannot be stored; nothing changes then.
pub fn replace_deleted_character(
    db: &mut Database,
    session_id: &str,
    id: &CharacterId,
) -> Result<(), SessionStoreError> {
    let session = open_session(db, session_id)?;
    if deleted_cast(&session, db)?.is_none() {
        return Err(SessionStoreError::RoleLocked {
            id: session_id.to_owned(),
            role: ChatRole::Character,
        });
    }
    bind_character(db, session_id, id)
}

/// Binds the stored session to the character `id`, whatever it had.
pub(crate) fn bind_character(
    db: &mut Database,
    session_id: &str,
    id: &CharacterId,
) -> Result<(), SessionStoreError> {
    let binding = binding_for(id, &require_character(db, id)?);
    db.set_session_character(session_id, Some(&binding))?;
    Ok(())
}

/// Loads the live card `id`, or errors with [`SessionStoreError::CharacterNotFound`] for an
/// unknown or deleted one.
pub(crate) fn require_character(
    db: &Database,
    id: &CharacterId,
) -> Result<CharacterCard, SessionStoreError> {
    if db.resolve_character(id)?.deleted {
        return Err(SessionStoreError::CharacterNotFound { id: id.clone() });
    }
    Ok(db.load_character(id)?)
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

    use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
    use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
    use adamantine_core::session::generate_session_id;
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
        let (_dir, mut db) = database();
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
        db.insert_session(
            "group",
            &Session {
                characters: vec![
                    CharacterAttachment::new(ada.clone()),
                    CharacterAttachment::new(zed.clone()),
                ],
                ..Session::default()
            },
            None,
        )
        .expect("group is stored");
        import_card(&db, "Unused", "", "");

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
                ("Unused".to_owned(), 0),
                ("Zed".to_owned(), 1)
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
    fn the_greeting_and_the_prompt_name_the_chats_persona() {
        let (_dir, mut db) = database();
        let card = import_card(&db, "Ada", "", "Good day, {{user}}.");
        let persona = import_persona(&db, "Babbage", "A tinkerer.");
        let id = sessions_store::create_chat(
            &mut db,
            &sessions_store::NewChat {
                character: &card,
                persona: Some(&persona),
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");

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

    /// A one-character chat whose character was deleted, with a message in it.
    fn chat_that_lost_its_character(db: &mut Database, lost: &CharacterId) -> String {
        let id = sessions_store::create_chat(
            db,
            &sessions_store::NewChat {
                character: lost,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");
        let mut tree = MessageTree::new();
        tree.push(None, Message::new(Role::User, "Hi".to_owned()));
        db.append_nodes(&id, tree.nodes())
            .expect("message is stored");
        delete_character(db, lost).expect("card is deleted");
        id
    }

    #[test]
    fn a_deleted_character_is_replaced_by_a_live_card_named_in_the_listing_and_keeps_the_messages()
    {
        let (_dir, mut db) = database();
        let lost = import_card(&db, "Grace", "", "");
        let ada = import_card(&db, "Ada Lovelace", "A mathematician.", "Hello!");
        let id = chat_that_lost_its_character(&mut db, &lost);

        replace_deleted_character(&mut db, &id, &ada).expect("the character is replaced");

        let stored = open_session(&db, &id).expect("session opens");
        assert_eq!(stored.character(), Some(&ada));
        assert_eq!(stored.characters.len(), 1);
        assert_eq!(stored.tree.node_count(), 1);
        let listed = sessions_store::list_sessions(&db, &DisplaySettings::new(&[], None))
            .expect("listing works");
        assert_eq!(listed[0].name, "Ada Lovelace");
        assert_eq!(listed[0].character.as_deref(), Some("Ada Lovelace"));
    }

    #[test]
    fn a_character_that_still_exists_is_locked_to_its_chat() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "A mathematician.", "");
        let bob = import_card(&db, "Bob", "", "");
        let id = sessions_store::create_chat(
            &mut db,
            &sessions_store::NewChat {
                character: &ada,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("session is created");

        let error =
            replace_deleted_character(&mut db, &id, &bob).expect_err("a live character is locked");

        assert!(matches!(
            error,
            SessionStoreError::RoleLocked { id: locked, role: ChatRole::Character } if locked == id
        ));
        assert_eq!(
            open_session(&db, &id).expect("opens").character(),
            Some(&ada)
        );
    }

    #[test]
    fn a_chat_created_without_a_character_stays_without_one() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let id = sessions_store::create_session(&mut db).expect("session is created");

        let error =
            replace_deleted_character(&mut db, &id, &ada).expect_err("there is nothing to replace");

        assert!(matches!(
            error,
            SessionStoreError::RoleLocked {
                role: ChatRole::Character,
                ..
            }
        ));
        assert_eq!(open_session(&db, &id).expect("opens").character(), None);
    }

    #[test]
    fn an_unknown_replacement_is_refused_and_the_chat_keeps_its_deleted_character() {
        let (_dir, mut db) = database();
        let lost = import_card(&db, "Grace", "", "");
        let id = chat_that_lost_its_character(&mut db, &lost);
        let ghost = CharacterId::generate();

        let error = replace_deleted_character(&mut db, &id, &ghost)
            .expect_err("an unknown card is refused");

        assert!(matches!(error, SessionStoreError::CharacterNotFound { id } if id == ghost));
        assert_eq!(
            open_session(&db, &id).expect("opens").character(),
            Some(&lost)
        );
    }

    #[test]
    fn an_unknown_session_is_refused() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");

        let error = replace_deleted_character(&mut db, "nope", &ada)
            .expect_err("an unknown session is refused");

        assert!(matches!(error, SessionStoreError::NotFound { id } if id == "nope"));
    }

    #[test]
    fn a_group_with_a_live_member_is_not_replaced_by_one_character() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let group = Session {
            characters: vec![
                CharacterAttachment::new(import_card(&db, "A", "", "")),
                CharacterAttachment::new(import_card(&db, "B", "", "")),
            ],
            ..Session::default()
        };
        db.insert_session("group", &group, None)
            .expect("group is stored");

        let error =
            replace_deleted_character(&mut db, "group", &ada).expect_err("a group is refused");

        assert!(matches!(error, SessionStoreError::RoleLocked { .. }));
        assert_eq!(
            open_session(&db, "group").expect("opens").characters.len(),
            2
        );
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

    /// Stores a group of `cast`, with one reply spoken by each member, and returns its id.
    fn store_group(db: &mut Database, cast: &[&CharacterId]) -> String {
        let id = generate_session_id();
        let mut session = Session {
            characters: cast
                .iter()
                .map(|member| CharacterAttachment::new((*member).clone()))
                .collect(),
            ..Session::default()
        };
        for member in cast {
            let mut reply = Message::new(Role::Assistant, "Hello.".to_owned());
            reply.speaker = Some((*member).clone());
            let head = session.tree.head();
            session.tree.push(head, reply);
        }
        db.insert_session(&id, &session, None)
            .expect("group is stored");
        id
    }

    fn listed_name(db: &Database, id: &str) -> String {
        sessions_store::list_sessions(db, &DisplaySettings::new(&[], None))
            .expect("listing works")
            .into_iter()
            .find(|summary| summary.id == id)
            .expect("the session is listed")
            .name
    }

    fn speakers(session: &Session) -> Vec<Option<CharacterId>> {
        session
            .tree
            .nodes()
            .iter()
            .map(|node| node.message.speaker.clone())
            .collect()
    }

    #[test]
    fn a_deleted_member_leaves_every_cast_and_a_group_left_with_one_becomes_its_chat() {
        let (_dir, mut db) = database();
        let [ada, bob, cy] = ["Ada", "Bob", "Cy"].map(|name| import_card(&db, name, "", ""));
        let trio = store_group(&mut db, &[&ada, &bob, &cy]);
        let pair = store_group(&mut db, &[&ada, &bob]);
        db.replace_session_cast(&pair, ChatMode::default(), None, |cast| {
            let mut cast = cast.to_vec();
            for member in &mut cast {
                member.talkativeness = 0.0;
                member.action_points = 7.0;
            }
            cast
        })
        .expect("the pair is tuned");
        let solo = sessions_store::create_chat(
            &mut db,
            &sessions_store::NewChat {
                character: &ada,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("a solo session is created");
        assert_eq!(
            character_usage(&db, &ada).expect("usage is read"),
            CharacterUsage {
                name: "Ada".to_owned(),
                chats: 3
            }
        );

        assert_eq!(delete_character(&mut db, &ada).expect("deleted"), 3);

        let trio_session = open_session(&db, &trio).expect("opens");
        let cast: Vec<_> = trio_session.characters.iter().map(|c| &c.id).collect();
        assert_eq!(cast, [&bob, &cy]);
        assert_eq!(
            speakers(&trio_session),
            [Some(ada.clone()), Some(bob.clone()), Some(cy.clone())],
            "the messages keep their speaker"
        );
        assert_eq!(db.load_character_name(&ada).expect("named"), "Ada");
        assert_eq!(listed_name(&db, &trio), "Bob, Cy");
        assert!(deleted_cast(&trio_session, &db).expect("read").is_none());

        let pair_session = open_session(&db, &pair).expect("opens");
        assert!(!pair_session.is_group());
        assert_eq!(pair_session.character(), Some(&bob));
        let fresh = CharacterAttachment::new(bob.clone());
        let [left] = pair_session.characters.as_slice() else {
            panic!("one member is left: {:?}", pair_session.characters);
        };
        assert_eq!(
            (&left.id, left.talkativeness, left.action_points),
            (&fresh.id, fresh.talkativeness, fresh.action_points),
            "the one member left is what a new one-character session stores"
        );
        assert_eq!(listed_name(&db, &pair), "Bob");
        assert!(deleted_cast(&pair_session, &db).expect("read").is_none());

        let solo_session = open_session(&db, &solo).expect("opens");
        assert_eq!(solo_session.character(), Some(&ada));
        assert_eq!(listed_name(&db, &solo), "Ada");
        assert_eq!(
            deleted_cast(&solo_session, &db).expect("read"),
            Some(DeletedCast {
                names: vec!["Ada".to_owned()]
            })
        );
        assert!(
            deleted_cast(&Session::default(), &db)
                .expect("read")
                .is_none(),
            "a session without a character is never refused"
        );
        assert!(matches!(
            character_usage(&db, &ada),
            Err(SessionStoreError::CharacterNotFound { .. })
        ));
        assert!(matches!(
            delete_character(&mut db, &ada),
            Err(SessionStoreError::CharacterNotFound { .. })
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
    fn a_refused_save_or_read_says_why_in_the_words_of_its_role() {
        let (_dir, mut db) = database();
        import_card(&db, "Bob", "", "");
        import_persona(&db, "Bob", "");
        let card = |name: &str| CharacterCard {
            name: name.to_owned(),
            ..CharacterCard::default()
        };
        let (character, persona) = (CharacterId::generate(), PersonaId::generate());

        let refused = [
            create_character(&db, &card(" "), None)
                .map(drop)
                .map_err(|e| e.to_string()),
            create_character(&db, &card("BOB"), None)
                .map(drop)
                .map_err(|e| e.to_string()),
            update_character(&mut db, &character, &card("Ada"), None).map_err(|e| e.to_string()),
            character_to_edit(&db, &character)
                .map(drop)
                .map_err(|e| e.to_string()),
            create_persona(&db, &written(" ", ""), None)
                .map(drop)
                .map_err(|e| e.to_string()),
            create_persona(&db, &written("BOB", ""), None)
                .map(drop)
                .map_err(|e| e.to_string()),
            update_persona(&db, &persona, &written("Ada", ""), None).map_err(|e| e.to_string()),
            persona_to_edit(&db, &persona)
                .map(drop)
                .map_err(|e| e.to_string()),
        ];

        assert_eq!(
            refused.map(Result::unwrap_err),
            [
                "a character needs a name".to_owned(),
                r#"a character named "Bob" already exists"#.to_owned(),
                "this character no longer exists, so the changes cannot be saved to it".to_owned(),
                format!("character not found: {character}"),
                "a persona needs a name".to_owned(),
                r#"a persona named "Bob" already exists"#.to_owned(),
                "this persona no longer exists, so the changes cannot be saved to it".to_owned(),
                format!("persona not found: {persona}"),
            ]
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

        let stored = persona_to_edit(&db, &ada).expect("read for the editor");
        assert_eq!(stored.persona.name, "Ada");
        assert_eq!(stored.picture_png.as_ref(), Some(&picture));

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
        assert!(matches!(
            persona_to_edit(&db, &ghost),
            Err(SessionStoreError::PersonaNotFound { id }) if id == ghost
        ));
    }

    #[test]
    fn a_deleted_name_is_gone_from_every_list_and_free_for_a_new_card() {
        let (_dir, mut db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let chat = sessions_store::create_chat(
            &mut db,
            &sessions_store::NewChat {
                character: &ada,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("a solo session is created");

        delete_character(&mut db, &ada).expect("deleted");

        assert!(matches!(
            character_to_edit(&db, &ada),
            Err(SessionStoreError::CharacterNotFound { id }) if id == ada
        ));
        assert!(list_characters(&db).expect("listed").is_empty());
        assert!(list_library(&db).expect("listed").characters.is_empty());
        assert_eq!(db.find_character("ADA").expect("looked up"), None);
        let again = import_card(&db, "ada", "Back again.", "");
        assert_eq!(
            db.find_character("Ada").expect("looked up"),
            Some((again.clone(), "ada".to_owned()))
        );
        assert_eq!(
            list_library(&db).expect("listed").characters[0].chat_count,
            0,
            "the new card is in none of the old card's chats"
        );
        assert_eq!(
            open_session(&db, &chat).expect("opens").character(),
            Some(&ada)
        );
    }

    #[test]
    fn a_group_with_only_deleted_members_refuses_to_send_and_takes_a_new_character() {
        let (dir, mut db) = database();
        let [ada, bob, cy] = ["Ada", "Bob", "Cy"].map(|name| import_card(&db, name, "", ""));
        let lost = store_group(&mut db, &[&ada, &bob]);
        // Only the upgrade leaves a group with no live member, so it is made by hand.
        rusqlite::Connection::open(dir.path().join("data.db"))
            .expect("connection opens")
            .execute(
                "UPDATE characters SET deleted_at = 'then' WHERE id IN (?1, ?2)",
                [ada.to_string(), bob.to_string()],
            )
            .expect("both members are deleted");
        let session = open_session(&db, &lost).expect("opens");

        assert_eq!(
            deleted_cast(&session, &db).expect("read"),
            Some(DeletedCast {
                names: vec!["Ada".to_owned(), "Bob".to_owned()]
            })
        );
        assert_eq!(
            DeletedCast {
                names: vec!["Ada".to_owned(), "Bob".to_owned()]
            }
            .to_string(),
            "this chat's characters \"Ada\", \"Bob\" were deleted; choose another character to \
             continue it"
        );

        replace_deleted_character(&mut db, &lost, &cy).expect("a live card is chosen");

        let session = open_session(&db, &lost).expect("opens");
        assert_eq!(session.character(), Some(&cy));
        assert!(deleted_cast(&session, &db).expect("read").is_none());
        assert_eq!(speakers(&session), [Some(ada), Some(bob)]);
    }

    #[test]
    fn deleting_a_persona_clears_it_from_its_chats_and_from_the_default() {
        let (dir, mut db) = database();
        let config_path = dir.path().join("config.toml");
        let ada = import_card(&db, "Ada", "", "");
        let [me, other] = ["Me", "Other"].map(|name| import_persona(&db, name, ""));
        adamantine_config::save_at(
            &config_path,
            &adamantine_core::config::Config {
                default_persona: Some(me.clone()),
                ..adamantine_core::config::Config::default()
            },
        )
        .expect("config is saved");
        let chats: Vec<String> = [&me, &me, &other]
            .into_iter()
            .map(|persona| {
                sessions_store::create_chat(
                    &mut db,
                    &sessions_store::NewChat {
                        character: &ada,
                        persona: Some(persona),
                        sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
                    },
                )
                .expect("a chat is created")
            })
            .collect();
        assert_eq!(
            persona_usage(&db, &config_path, &me).expect("usage is read"),
            PersonaUsage {
                name: "Me".to_owned(),
                chats: 2,
                is_default: true
            }
        );
        assert!(
            !persona_usage(&db, &config_path, &other)
                .expect("usage is read")
                .is_default
        );

        assert_eq!(
            delete_persona(&mut db, &config_path, &other).expect("deleted"),
            PersonaDeletion {
                chats: 1,
                default_cleared: false
            }
        );
        assert_eq!(
            adamantine_config::load_at(&config_path)
                .expect("config loads")
                .default_persona,
            Some(me.clone()),
            "another persona's deletion leaves the default"
        );
        assert_eq!(
            delete_persona(&mut db, &config_path, &me).expect("deleted"),
            PersonaDeletion {
                chats: 2,
                default_cleared: true
            }
        );

        for chat in &chats {
            assert_eq!(open_session(&db, chat).expect("opens").persona, None);
        }
        assert_eq!(
            adamantine_config::load_at(&config_path)
                .expect("config loads")
                .default_persona,
            None
        );
        assert!(list_personas(&db).expect("listed").is_empty());
        assert!(matches!(
            delete_persona(&mut db, &config_path, &me),
            Err(PersonaDeleteError::Storage(
                SessionStoreError::PersonaNotFound { .. }
            ))
        ));
    }

    #[test]
    fn a_persona_deleted_with_an_unreadable_config_says_the_default_is_unknown() {
        let (dir, mut db) = database();
        let config_path = dir.path().join("config.toml");
        let me = import_persona(&db, "Me", "");
        std::fs::write(&config_path, "default_persona = = 'broken'\n").expect("config is written");

        let error = delete_persona(&mut db, &config_path, &me).expect_err("the config is unread");

        assert!(matches!(error, PersonaDeleteError::DefaultUnknown(_)));
        assert_eq!(
            error.to_string(),
            "the persona was deleted, but config.toml could not be read to see whether it names \
             it the default persona for new chats; if it does, choose another Default persona in \
             Settings › General, or remove default_persona from config.toml"
        );
        assert!(list_personas(&db).expect("listed").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_default_persona_that_cannot_be_cleared_names_the_remedy() {
        use std::os::unix::fs::PermissionsExt;

        let (_dir, mut db) = database();
        let config_dir = tempfile::tempdir().expect("config directory");
        let config_path = config_dir.path().join("config.toml");
        let me = import_persona(&db, "Me", "");
        adamantine_config::save_at(
            &config_path,
            &adamantine_core::config::Config {
                default_persona: Some(me.clone()),
                ..adamantine_core::config::Config::default()
            },
        )
        .expect("config is saved");
        let read_only = std::fs::Permissions::from_mode(0o500);
        std::fs::set_permissions(config_dir.path(), read_only).expect("directory is read-only");

        let deleted = delete_persona(&mut db, &config_path, &me);
        std::fs::set_permissions(config_dir.path(), std::fs::Permissions::from_mode(0o700))
            .expect("directory is writable again");

        let error = deleted.expect_err("the config is not written");
        assert!(matches!(error, PersonaDeleteError::DefaultNotCleared(_)));
        assert_eq!(
            error.to_string(),
            "the persona was deleted, but config.toml could not be updated and still names it \
             the default persona for new chats; choose another Default persona in Settings › \
             General, or remove default_persona from config.toml"
        );
        assert_eq!(
            adamantine_config::load_at(&config_path)
                .expect("config loads")
                .default_persona,
            Some(me)
        );
        assert!(list_personas(&db).expect("listed").is_empty());
    }

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::new(width, height)
            .write_to(&mut png, ImageFormat::Png)
            .expect("the PNG is written");
        png.into_inner()
    }
}
