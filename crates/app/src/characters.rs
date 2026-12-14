//! The characters and personas a session can use, and choosing them for a stored session. Every
//! operation is persisted before it returns.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use adamantine_config::ConfigError;
use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::persona::{PersonaFile, PersonaId};
use adamantine_core::session::{Message, MessageTree, Role, Session};
use adamantine_core::text::{error_chain, first_free_name, folded_name};
use adamantine_storage::db::{CharacterBinding, Database, StoredPicture};
use adamantine_storage::{DbError, ObjectKind};
use uuid::Uuid;

pub use adamantine_storage::db::LibraryEntry;

use crate::import::{
    ImportError, ImportItem, ImportKind, ImportObject, ImportSurface, ReadAs, kinds_reading_file,
    read_file,
};
pub use crate::pictures::{PictureError, encode_picture};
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
/// card.
///
/// Errors as [`read_file`] does, and with [`ImportError::WrongKind`] when the file holds
/// something else.
pub(crate) fn read_character_card(
    path: &Path,
) -> Result<(CharacterCard, Option<Vec<u8>>), ImportError> {
    let wanted = ImportKind::Object(ObjectKind::Character);
    let read_as = if kinds_reading_file(path, ImportSurface::Admc).contains(&wanted) {
        ReadAs::DetectedOr(wanted)
    } else {
        // Refused with the extensions a card is read from, since no other kind can be chosen here.
        ReadAs::Chosen(wanted)
    };
    let item = read_file(path, read_as, ImportSurface::Admc)?
        .into_items()
        .into_iter()
        .next();
    match item {
        Some(ImportItem::Object(ImportObject::CharacterCard { card, picture, .. })) => {
            Ok((*card, picture))
        }
        Some(other) => Err(ImportError::WrongKind {
            path: path.to_owned(),
            found: other.kind(),
            wanted,
        }),
        None => unreachable!("a parsed file holds at least one item"),
    }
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

/// The id of a character or persona, which a save, a copy and the editor's read treat alike.
pub trait RoleId: Clone + std::fmt::Display + std::fmt::Debug {
    const KIND: ObjectKind;

    /// What the editor holds and a save stores: a character card or a persona file.
    type Document: Clone + std::fmt::Debug;

    fn from_uuid(id: Uuid) -> Self;

    fn name_mut(document: &mut Self::Document) -> &mut String;

    /// Every live one's id and name, ordered by name.
    fn list(db: &Database) -> Result<Vec<(Self, String)>, DbError>;

    /// Stores `document` as a new one with `picture_png` in the same write.
    fn insert(
        db: &Database,
        document: &Self::Document,
        picture_png: Option<&[u8]>,
    ) -> Result<Self, DbError>;

    /// Overwrites the stored one `self` with `document`, in place; a `picture_png` of `None`
    /// keeps the stored picture.
    fn update(
        &self,
        db: &mut Database,
        document: &Self::Document,
        picture_png: Option<&[u8]>,
    ) -> Result<(), DbError>;

    /// The live one's content. Errors with the not-found error of its kind for an unknown one, and
    /// for a deleted character.
    fn load(&self, db: &Database) -> Result<Self::Document, SessionStoreError>;

    fn load_picture(&self, db: &Database) -> Result<Option<Vec<u8>>, DbError>;
}

impl RoleId for CharacterId {
    const KIND: ObjectKind = ObjectKind::Character;
    type Document = CharacterCard;

    fn from_uuid(id: Uuid) -> Self {
        Self::from_uuid(id)
    }

    fn name_mut(card: &mut CharacterCard) -> &mut String {
        &mut card.name
    }

    fn list(db: &Database) -> Result<Vec<(Self, String)>, DbError> {
        db.list_characters()
    }

    fn insert(
        db: &Database,
        card: &CharacterCard,
        picture_png: Option<&[u8]>,
    ) -> Result<Self, DbError> {
        db.insert_character_with_picture(card, picture_png)
    }

    fn update(
        &self,
        db: &mut Database,
        card: &CharacterCard,
        picture_png: Option<&[u8]>,
    ) -> Result<(), DbError> {
        match picture_png {
            Some(png) => db.replace_character(self, card, Some(png)),
            None => db.update_character(self, card),
        }
    }

    fn load(&self, db: &Database) -> Result<CharacterCard, SessionStoreError> {
        require_character(db, self)
    }

    fn load_picture(&self, db: &Database) -> Result<Option<Vec<u8>>, DbError> {
        db.load_character_picture(self)
    }
}

impl RoleId for PersonaId {
    const KIND: ObjectKind = ObjectKind::Persona;
    type Document = PersonaFile;

    fn from_uuid(id: Uuid) -> Self {
        Self::from_uuid(id)
    }

    fn name_mut(persona: &mut PersonaFile) -> &mut String {
        &mut persona.name
    }

    fn list(db: &Database) -> Result<Vec<(Self, String)>, DbError> {
        db.list_personas()
    }

    fn insert(
        db: &Database,
        persona: &PersonaFile,
        picture_png: Option<&[u8]>,
    ) -> Result<Self, DbError> {
        db.insert_persona_with_picture(persona, picture_png)
    }

    fn update(
        &self,
        db: &mut Database,
        persona: &PersonaFile,
        picture_png: Option<&[u8]>,
    ) -> Result<(), DbError> {
        db.update_persona(self, persona, picture_png)
    }

    fn load(&self, db: &Database) -> Result<PersonaFile, SessionStoreError> {
        Ok(db.load_persona(self)?)
    }

    fn load_picture(&self, db: &Database) -> Result<Option<Vec<u8>>, DbError> {
        db.load_persona_picture(self)
    }
}

/// The refusal `error` is when a save of an `Id` object returns it: a blank name, a name in use,
/// or no such object. Any other error comes back as it was.
fn refusal<Id: RoleId>(error: DbError) -> Result<RoleSaveError<Id>, DbError> {
    match error {
        DbError::BlankName { kind } if kind == Id::KIND => Ok(RoleSaveError::NameRequired),
        DbError::NameInUse { kind, name } if kind == Id::KIND => {
            Ok(RoleSaveError::NameTaken { name })
        }
        DbError::NotFound { kind, id } if kind == Id::KIND => Ok(RoleSaveError::NotFound {
            id: Id::from_uuid(id),
        }),
        other => Err(other),
    }
}

/// Why a character card or persona was not stored.
#[derive(Debug, thiserror::Error)]
pub enum RoleSaveError<Id: RoleId> {
    /// The name is empty or holds only whitespace.
    #[error("a {} needs a name", Id::KIND)]
    NameRequired,
    /// Another one's name equals this one case-insensitively: a live card for a character.
    /// `name` is that one's name as stored.
    #[error("a {} named {name:?} already exists", Id::KIND)]
    NameTaken { name: String },
    /// None has this id; for a character, no live card.
    #[error(
        "this {} no longer exists, so the changes cannot be saved to it",
        Id::KIND
    )]
    NotFound { id: Id },
    #[error("failed to store {} {id}", Id::KIND)]
    Storage {
        id: Id,
        #[source]
        source: DbError,
    },
    /// The database failed while storing a new one.
    #[error("failed to store the new {}", Id::KIND)]
    NotStored {
        #[source]
        source: DbError,
    },
}

impl<Id: RoleId> RoleSaveError<Id> {
    /// The error a database write creating a new one returned.
    fn of_create(error: DbError) -> Self {
        refusal(error).unwrap_or_else(|source| Self::NotStored { source })
    }

    /// The error a database write changing the stored `id` returned.
    fn of_update(id: &Id, error: DbError) -> Self {
        refusal(error).unwrap_or_else(|source| Self::Storage {
            id: id.clone(),
            source,
        })
    }
}

/// Why a character card was not stored.
pub type CharacterSaveError = RoleSaveError<CharacterId>;

/// Why a persona was not stored.
pub type PersonaSaveError = RoleSaveError<PersonaId>;

/// A character or persona and its picture as the editor opens on them: a stored one, or an
/// unsaved copy of one that a save stores.
#[derive(Debug, Clone)]
pub struct RoleDraft<Document> {
    pub document: Document,
    /// The uncropped PNG picture, if it has one.
    pub picture_png: Option<Vec<u8>>,
}

/// What a save of a character or persona stored.
#[derive(Debug)]
pub struct SavedRole<Id> {
    /// The id it is stored under.
    pub id: Id,
    /// The picture the save stored, as it is stored, or `None` when the save kept the old one.
    pub picture: Option<StoredPicture>,
}

/// Stores `document` over the stored `id`, or as a new one when `id` is `None`. `picture_png`, from
/// [`encode_picture`], is stored in the same write; `None` keeps the stored picture of an update.
///
/// Errors with [`RoleSaveError`] for a blank name, a name another has in any case (for a
/// character, another live card), an unknown one (for a character, no live card), or a storage
/// failure; nothing changes then.
pub fn save<Id: RoleId>(
    db: &mut Database,
    id: Option<Id>,
    document: &Id::Document,
    picture_png: Option<Vec<u8>>,
) -> Result<SavedRole<Id>, RoleSaveError<Id>> {
    let picture = picture_png.map(StoredPicture::new);
    let written = picture.as_ref().map(|picture| picture.png.as_slice());
    let id = match id {
        Some(id) => {
            id.update(db, document, written)
                .map_err(|error| RoleSaveError::of_update(&id, error))?;
            id
        }
        None => Id::insert(db, document, written).map_err(RoleSaveError::of_create)?,
    };
    Ok(SavedRole { id, picture })
}

/// Reads the stored `id` and its picture for the editor to open on.
///
/// Errors with [`SessionStoreError::CharacterNotFound`] or [`SessionStoreError::PersonaNotFound`]
/// for an unknown one, and for a deleted character, or another [`SessionStoreError`] when the
/// database cannot be read.
pub fn to_edit<Id: RoleId>(
    db: &Database,
    id: &Id,
) -> Result<RoleDraft<Id::Document>, SessionStoreError> {
    Ok(RoleDraft {
        document: id.load(db)?,
        picture_png: id.load_picture(db)?,
    })
}

/// The first of "`source` (copy)", "`source` (copy 2)", "`source` (copy 3)" and so on that no
/// name in `taken` equals, ignoring case and surrounding whitespace as character and persona
/// names are.
fn copy_name<'a>(source: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: HashSet<String> = taken.into_iter().map(folded_name).collect();
    first_free_name(
        format!("{source} (copy)"),
        |number| format!("{source} (copy {number})"),
        |name| taken.contains(&folded_name(name)),
    )
}

/// Reads the stored `id` and its picture as an unsaved copy named "`name` (copy)", "`name` (copy 2)"
/// and so on, the first that no stored one has in any case. Nothing is stored: a save of the copy does that.
///
/// Errors as [`to_edit`] does.
pub fn duplicate<Id: RoleId>(
    db: &Database,
    id: &Id,
) -> Result<RoleDraft<Id::Document>, SessionStoreError> {
    let mut draft = to_edit(db, id)?;
    let stored = Id::list(db)?;
    let name = Id::name_mut(&mut draft.document);
    *name = copy_name(name, stored.iter().map(|(_, name)| name.as_str()));
    Ok(draft)
}

/// The authored objects the Library can browse.
#[derive(Clone)]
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
        format!("this session's {noun} {} {verb} deleted", quoted.join(", "))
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
    /// Whether `config.toml` names it the default persona for new sessions.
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
         the default persona for new sessions; if it does, choose another Default persona in \
         Settings › General, or remove default_persona from config.toml"
    )]
    DefaultUnknown(#[source] ConfigError),
    /// The persona is deleted, but `config.toml` still names it the default persona.
    #[error(
        "the persona was deleted, but config.toml could not be updated and still names it the \
         default persona for new sessions; choose another Default persona in Settings › General, \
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

    use adamantine_storage::db::{SessionChanges, Under};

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
    fn chosen_pictures_are_reencoded_as_uncropped_png() {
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

            let png = encode_picture(&input).unwrap();

            assert_eq!(image::guess_format(&png).unwrap(), ImageFormat::Png);
            assert_eq!(image::load_from_memory(&png).unwrap().into_rgb8(), expected);
        }

        assert!(encode_picture(b"GIF89a").is_err());
        assert!(encode_picture(b"\x89PNG\r\n\x1a\n").is_err());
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
        let stored = db
            .set_persona_picture(&me, include_bytes!("../../cli/tests/fixtures/ada-card.png"))
            .expect("the persona picture is stored");
        assert_eq!(
            list_library(&db).expect("the Library lists").personas[0]
                .picture_key
                .as_ref(),
            Some(&stored.key)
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
        let message = Message::new(Role::User, "Hi".to_owned());
        db.append_message(&id, Under::Head, &[], &message, &SessionChanges::default())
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

    fn written(name: &str, text: &str) -> PersonaFile {
        PersonaFile {
            name: name.to_owned(),
            persona: text.to_owned(),
        }
    }

    /// What a test needs besides [`RoleId`] to run one body for a character and for a persona.
    struct Probe<Id: RoleId> {
        /// A document whose name is the argument and whose every other field is filled.
        named: fn(&str) -> Id::Document,
        seed: fn(&Database, &str) -> Id,
        picture_key: fn(&Database, &Id) -> Option<String>,
    }

    fn character_probe() -> Probe<CharacterId> {
        Probe {
            named: |name| CharacterCard {
                name: name.to_owned(),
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
            },
            seed: |db, name| import_card(db, name, "", ""),
            picture_key: |db, id| db.load_character_picture_key(id).expect("the key is read"),
        }
    }

    fn persona_probe() -> Probe<PersonaId> {
        Probe {
            named: |name| written(name, "Writes programs."),
            seed: |db, name| import_persona(db, name, ""),
            picture_key: |db, id| db.load_persona_picture_key(id).expect("the key is read"),
        }
    }

    fn name_of<Id: RoleId>(mut document: Id::Document) -> String {
        std::mem::take(Id::name_mut(&mut document))
    }

    fn saving_refuses_a_bad_name_and_stores_the_picture_it_returns<Id>(probe: &Probe<Id>)
    where
        Id: RoleId + PartialEq,
        Id::Document: serde::Serialize,
    {
        let (_dir, mut db) = database();
        let ada = (probe.seed)(&db, "Ada");
        (probe.seed)(&db, "Bob");
        let original = png_of(1, 1);
        let stored = (probe.named)("Ada");
        save(&mut db, Some(ada.clone()), &stored, Some(original.clone()))
            .expect("the picture is stored");
        let offered = encode_picture(&png_of(2, 2)).expect("a PNG is a picture");

        for blank in ["", "  "] {
            for id in [Some(ada.clone()), None] {
                let error = save(&mut db, id, &(probe.named)(blank), Some(offered.clone()))
                    .expect_err("refused");
                assert!(matches!(error, RoleSaveError::NameRequired), "{error:?}");
            }
        }
        for id in [Some(ada.clone()), None] {
            let error = save(&mut db, id, &(probe.named)(" bob "), Some(offered.clone()))
                .expect_err("refused");
            assert!(
                matches!(&error, RoleSaveError::NameTaken { name } if name == "Bob"),
                "{error:?}"
            );
        }
        let ghost = Id::from_uuid(Uuid::new_v4());
        let error = save(
            &mut db,
            Some(ghost.clone()),
            &(probe.named)("Ghost"),
            Some(offered.clone()),
        )
        .expect_err("refused");
        assert!(
            matches!(&error, RoleSaveError::NotFound { id } if *id == ghost),
            "{error:?}"
        );
        assert_eq!(
            Id::list(&db).expect("listed").len(),
            2,
            "a refusal stores nothing"
        );
        assert_eq!(
            serde_json::to_value(ada.load(&db).expect("read")).expect("serialized"),
            serde_json::to_value(&stored).expect("serialized"),
            "a refused update leaves the document as it was"
        );
        assert_eq!(
            ada.load_picture(&db).expect("read"),
            Some(original.clone()),
            "and the picture it offered is not stored"
        );

        let saved = save(&mut db, Some(ada.clone()), &(probe.named)("ADA"), None)
            .expect("its own name in any case");
        assert_eq!(saved.id, ada);
        assert!(saved.picture.is_none());
        assert_eq!(name_of::<Id>(ada.load(&db).expect("read")), "ADA");
        assert_eq!(ada.load_picture(&db).expect("read"), Some(original));

        let replacement = encode_picture(&png_of(3, 2)).expect("a PNG is a picture");
        let saved = save(
            &mut db,
            Some(ada.clone()),
            &(probe.named)("Ada"),
            Some(replacement.clone()),
        )
        .expect("stored");
        let created = save(
            &mut db,
            None,
            &(probe.named)("Cy"),
            Some(replacement.clone()),
        )
        .expect("stored");
        for saved in [saved, created] {
            let picture = saved.picture.expect("the saved picture is returned");
            assert_eq!(picture.png, replacement);
            assert_eq!(
                (probe.picture_key)(&db, &saved.id),
                Some(picture.key),
                "the key returned is the key stored"
            );
            assert_eq!(
                saved.id.load_picture(&db).expect("read"),
                Some(replacement.clone())
            );
        }
    }

    #[test]
    fn a_save_refuses_a_bad_name_and_returns_the_picture_it_stored() {
        saving_refuses_a_bad_name_and_stores_the_picture_it_returns(&character_probe());
        saving_refuses_a_bad_name_and_stores_the_picture_it_returns(&persona_probe());
    }

    fn duplicating_copies_every_field_and_the_picture_under_a_free_name<Id>(probe: &Probe<Id>)
    where
        Id: RoleId + PartialEq,
        Id::Document: serde::Serialize,
    {
        let (_dir, mut db) = database();
        let source = (probe.named)("Ada");
        let picture = png_of(2, 2);
        let ada = save(&mut db, None, &source, Some(picture.clone()))
            .expect("stored")
            .id;

        let first = duplicate::<Id>(&db, &ada).expect("duplicated");

        let mut unnamed = first.document.clone();
        *Id::name_mut(&mut unnamed) = "Ada".to_owned();
        assert_eq!(name_of::<Id>(first.document.clone()), "Ada (copy)");
        assert_eq!(
            serde_json::to_value(&unnamed).expect("serialized"),
            serde_json::to_value(&source).expect("serialized"),
            "every field but the name is copied"
        );
        assert_eq!(first.picture_png, Some(picture));
        assert_eq!(
            Id::list(&db).expect("listed").len(),
            1,
            "a copy is stored by its save"
        );

        save::<Id>(&mut db, None, &first.document, first.picture_png).expect("saved");
        assert_eq!(
            name_of::<Id>(duplicate(&db, &ada).expect("duplicated").document),
            "Ada (copy 2)"
        );
        save::<Id>(&mut db, None, &(probe.named)("ADA (COPY 2)"), None).expect("saved");
        assert_eq!(
            name_of::<Id>(duplicate(&db, &ada).expect("duplicated").document),
            "Ada (copy 3)"
        );

        let ghost = Id::from_uuid(Uuid::new_v4());
        for result in [duplicate(&db, &ghost), to_edit(&db, &ghost)] {
            let error = result.expect_err("an unknown one is refused");
            assert!(
                matches!(
                    error,
                    SessionStoreError::CharacterNotFound { .. }
                        | SessionStoreError::PersonaNotFound { .. }
                ),
                "{error:?}"
            );
        }
    }

    #[test]
    fn a_duplicate_is_an_unsaved_copy_with_every_field_and_the_picture_under_a_free_name() {
        duplicating_copies_every_field_and_the_picture_under_a_free_name(&character_probe());
        duplicating_copies_every_field_and_the_picture_under_a_free_name(&persona_probe());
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

        let saved = |db: &mut Database, id, document: &_| {
            save::<CharacterId>(db, id, document, None)
                .map(drop)
                .map_err(|e| e.to_string())
        };
        let saved_persona = |db: &mut Database, id, document: &_| {
            save::<PersonaId>(db, id, document, None)
                .map(drop)
                .map_err(|e| e.to_string())
        };

        let refused = [
            saved(&mut db, None, &card(" ")),
            saved(&mut db, None, &card("BOB")),
            saved(&mut db, Some(character.clone()), &card("Ada")),
            to_edit(&db, &character)
                .map(drop)
                .map_err(|e| e.to_string()),
            saved_persona(&mut db, None, &written(" ", "")),
            saved_persona(&mut db, None, &written("BOB", "")),
            saved_persona(&mut db, Some(persona.clone()), &written("Ada", "")),
            to_edit(&db, &persona).map(drop).map_err(|e| e.to_string()),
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
            to_edit(&db, &ada),
            Err(SessionStoreError::CharacterNotFound { id }) if id == ada
        ));
        let renamed = CharacterCard {
            name: "Renamed".to_owned(),
            ..CharacterCard::default()
        };
        assert!(
            matches!(
                save(&mut db, Some(ada.clone()), &renamed, None),
                Err(CharacterSaveError::NotFound { id }) if id == ada
            ),
            "a deleted character cannot be renamed"
        );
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
            "this session's characters \"Ada\", \"Bob\" were deleted; choose another character to \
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
             it the default persona for new sessions; if it does, choose another Default persona in \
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
             the default persona for new sessions; choose another Default persona in Settings › \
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
