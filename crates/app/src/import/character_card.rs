//! The Character card adapter: SillyTavern V1 and V2 cards from JSON or a PNG's `chara` chunk.

use std::collections::HashSet;
use std::io::Cursor;
use std::path::Path;

use adamantine_core::character::{CharacterCard, CharacterId, extract_png_card, parse_card_json};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use image::{ImageFormat, ImageReader};

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem, slug_key};

const KIND: ImportKind = ImportKind::CharacterCard;

pub(super) const EXTENSIONS: &[&str] = &["json", "png"];

const JSON_SIZE_CAP: u64 = 10 * 1024 * 1024;
const PNG_SIZE_CAP: u64 = 50 * 1024 * 1024;

/// Top-level fields of a V1 card. Any one of them marks a JSON object as a card.
const V1_CARD_FIELDS: [&str; 5] = [
    "description",
    "personality",
    "scenario",
    "first_mes",
    "mes_example",
];

pub(super) fn size_cap(extension: &str) -> u64 {
    match extension {
        "png" => PNG_SIZE_CAP,
        _ => JSON_SIZE_CAP,
    }
}

/// A PNG is a card by extension. A JSON object is one when it has a `spec` field, a `data`
/// object, or a V1 card field.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    if file.extension == "png" {
        return true;
    }
    file.json_object.as_ref().is_some_and(|object| {
        object.contains_key("spec")
            || object.get("data").is_some_and(|data| data.is_object())
            || V1_CARD_FIELDS
                .iter()
                .any(|field| object.contains_key(*field))
    })
}

/// Parses the card, keeping a PNG card's file bytes as its picture once they decode as PNG.
pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportItem, ImportError> {
    let card_error = |source| ImportError::Card {
        path: file.path.to_owned(),
        source,
    };
    if file.extension != "png" {
        let card = parse_card_json(file.text()?).map_err(card_error)?;
        return Ok(ImportItem::CharacterCard {
            card: Box::new(card),
            picture: None,
        });
    }
    let json = extract_png_card(file.bytes).map_err(card_error)?;
    let card = parse_card_json(&json).map_err(card_error)?;
    ImageReader::with_format(Cursor::new(file.bytes), ImageFormat::Png)
        .decode()
        .map_err(|source| ImportError::Picture {
            path: file.path.to_owned(),
            source,
        })?;
    Ok(ImportItem::CharacterCard {
        card: Box::new(card),
        picture: Some(file.bytes.to_vec()),
    })
}

/// The card's greeting count: its first message and every alternate greeting that is not
/// empty, as "0 greetings", "1 greeting" or "3 greetings".
pub(super) fn preview(card: &CharacterCard) -> String {
    let greetings = std::iter::once(&card.first_mes)
        .chain(&card.alternate_greetings)
        .filter(|greeting| !greeting.is_empty())
        .count();
    match greetings {
        1 => "1 greeting".to_owned(),
        count => format!("{count} greetings"),
    }
}

pub(super) fn validate_name(path: &Path, name: &str) -> Result<(), ImportError> {
    slug_key::validate_key(path, KIND, name, &name_key(name))
}

/// The key a name is stored and compared under: the slug of the card it names, so names
/// differing only in case, punctuation or spacing share one.
pub(super) fn name_key(name: &str) -> String {
    CharacterId::from_name(name).into_slug()
}

/// The card stored under `stored`'s key.
fn character_id(stored: &StoredItem) -> CharacterId {
    CharacterId::from_slug(stored.key())
}

fn stored_keys(db: &Database) -> Result<Vec<(String, String)>, DbError> {
    Ok(db
        .list_characters()?
        .into_iter()
        .map(|(id, name)| (id.into_slug(), name))
        .collect())
}

pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    Ok(slug_key::find(KIND, stored_keys(db)?, &name_key(name)))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(stored_keys(db)?.into_iter().map(|(key, _)| key).collect())
}

pub(super) fn names(db: &Database) -> Result<Vec<String>, DbError> {
    Ok(db
        .list_characters()?
        .into_iter()
        .map(|(_, name)| name)
        .collect())
}

/// The sessions the character leads or is in the cast of.
pub(super) fn session_count(db: &Database, stored: &StoredItem) -> Result<usize, DbError> {
    db.count_sessions_with_character(&character_id(stored))
}

pub(super) fn insert(
    db: &Database,
    card: &CharacterCard,
    picture: Option<&[u8]>,
) -> Result<StoredItem, DbError> {
    let id = CharacterId::from_name(&card.name);
    db.insert_character_with_picture(&id, card, picture)?;
    Ok(StoredItem {
        kind: KIND,
        key: id.into_slug(),
        name: card.name.clone(),
    })
}

/// Overwrites every field, so a JSON card replacing a card with a picture clears the picture.
pub(super) fn replace(
    db: &mut Database,
    stored: &StoredItem,
    card: &CharacterCard,
    picture: Option<&[u8]>,
) -> Result<(), DbError> {
    db.replace_character(&character_id(stored), card, picture)
}
