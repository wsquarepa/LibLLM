//! The Character card adapter: SillyTavern V1, V2 and V3 cards from JSON or a PNG's `ccv3` or `chara` chunk.

use std::collections::HashSet;
use std::io::Cursor;

use adamantine_core::character::{CharacterCard, CharacterId, extract_png_card, parse_card};
use adamantine_core::text::folded_name;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use image::{ImageFormat, ImageReader};
use uuid::Uuid;

use super::{FileContent, ImportError, ImportItem, ImportKind, StoredItem};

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
        let parsed = parse_card(file.text()?).map_err(card_error)?;
        return Ok(ImportItem::CharacterCard {
            card: Box::new(parsed.card),
            picture: None,
            dropped: parsed.dropped,
        });
    }
    let json = extract_png_card(file.bytes).map_err(card_error)?;
    let parsed = parse_card(&json).map_err(card_error)?;
    ImageReader::with_format(Cursor::new(file.bytes), ImageFormat::Png)
        .decode()
        .map_err(|source| ImportError::Picture {
            path: file.path.to_owned(),
            source,
        })?;
    Ok(ImportItem::CharacterCard {
        card: Box::new(parsed.card),
        picture: Some(file.bytes.to_vec()),
        dropped: parsed.dropped,
    })
}

/// The card's greeting count, whether it has a picture and what it drops, as
/// "3 greetings · picture" or "1 greeting · no picture · drops: tags, creator". A greeting is the
/// first message or an alternate greeting that is not empty.
pub(super) fn preview(card: &CharacterCard, has_picture: bool, dropped: &[String]) -> String {
    let greetings = std::iter::once(&card.first_mes)
        .chain(&card.alternate_greetings)
        .filter(|greeting| !greeting.is_empty())
        .count();
    let mut parts = vec![
        match greetings {
            1 => "1 greeting".to_owned(),
            count => format!("{count} greetings"),
        },
        if has_picture { "picture" } else { "no picture" }.to_owned(),
    ];
    if !dropped.is_empty() {
        parts.push(format!("drops: {}", dropped.join(", ")));
    }
    parts.join(" · ")
}

/// Names equal ignoring case and surrounding whitespace collide, as storage compares them.
pub(super) fn name_key(name: &str) -> String {
    folded_name(name)
}

/// The card this adapter stored `stored` under.
#[expect(
    clippy::expect_used,
    reason = "this adapter makes every card's key from its UUID"
)]
fn character_id(stored: &StoredItem) -> CharacterId {
    CharacterId::from_uuid(Uuid::parse_str(stored.key()).expect("a card is keyed by its UUID"))
}

fn stored_item(id: &CharacterId, name: String) -> StoredItem {
    StoredItem {
        kind: KIND,
        key: id.to_string(),
        name,
    }
}

/// The live card whose name equals `name` case-insensitively.
pub(super) fn find(db: &Database, name: &str) -> Result<Option<StoredItem>, DbError> {
    Ok(db
        .find_character(name)?
        .map(|(id, name)| stored_item(&id, name)))
}

pub(super) fn keys(db: &Database) -> Result<HashSet<String>, DbError> {
    Ok(db
        .list_characters()?
        .into_iter()
        .map(|(_, name)| folded_name(&name))
        .collect())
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

/// Stores the card under a new UUIDv4.
pub(super) fn insert(
    db: &Database,
    card: &CharacterCard,
    picture: Option<&[u8]>,
) -> Result<StoredItem, DbError> {
    let id = db.insert_character_with_picture(card, picture)?;
    Ok(stored_item(&id, card.name.trim().to_owned()))
}

/// Overwrites every field in place, keeping the UUID, so a JSON card replacing a card with a picture clears the picture.
pub(super) fn replace(
    db: &mut Database,
    stored: &StoredItem,
    card: &CharacterCard,
    picture: Option<&[u8]>,
) -> Result<(), DbError> {
    db.replace_character(&character_id(stored), card, picture)
}
