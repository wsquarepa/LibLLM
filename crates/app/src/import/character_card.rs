//! The Character card adapter: SillyTavern V1, V2 and V3 cards from JSON or a PNG's `ccv3` or `chara` chunk.

use std::io::Cursor;

use adamantine_core::character::{CharacterCard, extract_png_card, parse_card};
use image::{ImageFormat, ImageReader};

use super::{FileContent, ImportError, ImportObject};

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
pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportObject, ImportError> {
    let card_error = |source| ImportError::Card {
        path: file.path.to_owned(),
        source,
    };
    if file.extension != "png" {
        let parsed = parse_card(file.text()?).map_err(card_error)?;
        return Ok(ImportObject::CharacterCard {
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
    Ok(ImportObject::CharacterCard {
        card: Box::new(parsed.card),
        picture: Some(file.bytes.to_vec()),
        dropped: parsed.dropped,
    })
}

/// The card's greeting count, whether it has a picture and what it drops, as
/// "3 greetings · picture" or "1 greeting · no picture · drops: tags, creator", counting the
/// greetings a new chat with the card starts from.
pub(super) fn preview(card: &CharacterCard, has_picture: bool, dropped: &[String]) -> String {
    let greetings = card.greetings().count();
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
