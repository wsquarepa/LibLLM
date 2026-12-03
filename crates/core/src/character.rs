//! Character card types and SillyTavern-compatible import/export.

use std::collections::BTreeSet;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::redact::JsonError;

/// Errors from character card parsing and PNG extraction.
#[derive(Debug, thiserror::Error)]
pub enum CharacterError {
    #[error("failed to parse character card JSON")]
    Json(#[source] JsonError),

    #[error("character card has no name")]
    NoName,

    #[error("not a valid PNG file")]
    InvalidPng,

    #[error("the {chunk} tEXt chunk's value is not valid UTF-8: {error}")]
    CharaUtf8 {
        /// The keyword of the chunk the card was read from: `ccv3` or `chara`.
        chunk: &'static str,
        error: std::str::Utf8Error,
    },

    #[error("failed to base64-decode character card from PNG: {0}")]
    CharaBase64(base64::DecodeError),

    #[error("decoded character card is not valid UTF-8: {0}")]
    CardUtf8(std::string::FromUtf8Error),

    #[error("PNG file does not contain a 'chara' tEXt chunk")]
    NoCharaChunk,
}

impl From<serde_json::Error> for CharacterError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error.into())
    }
}

/// The kind name [`crate::identity::migrated_id`] derives a Character card's UUID from when the
/// migration keys a slug-keyed card by UUID.
pub const CHARACTER_KIND: &str = "character";

/// The identity of a stored Character card: the UUID sessions, their casts and message speakers
/// refer to it by. It serializes as the hyphenated UUID string. It is never a display name; a
/// name given at an input boundary is resolved to an id by looking it up in storage.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CharacterId(Uuid);

impl CharacterId {
    /// A new, random id (UUIDv4) for a card that is not stored yet.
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

impl std::fmt::Display for CharacterId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A character card following the SillyTavern V2 spec, with optional V1 fallback fields.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CharacterCard {
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_notes: Option<String>,
    pub personality: String,
    pub scenario: String,
    pub first_mes: String,
    pub mes_example: String,
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default)]
    pub post_history_instructions: String,
    #[serde(default)]
    pub alternate_greetings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_note: Option<crate::author_note::AuthorNote>,
}

impl CharacterCard {
    /// The human-facing About text from the card's creator notes, if it contains text.
    pub fn about(&self) -> Option<&str> {
        self.creator_notes
            .as_deref()
            .filter(|notes| !notes.trim().is_empty())
    }

    /// The greetings a new chat with the card starts from, in order: the first message, then
    /// each alternate greeting, leaving out blank ones.
    pub fn greetings(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.first_mes.as_str())
            .chain(self.alternate_greetings.iter().map(String::as_str))
            .filter(|greeting| !greeting.trim().is_empty())
    }
}

/// Card fields the model has no place for. A card that holds one of them loses it on import.
#[derive(Deserialize)]
struct RawUnkept {
    tags: Option<Value>,
    creator: Option<Value>,
    character_version: Option<Value>,
    creator_notes_multilingual: Option<Value>,
    source: Option<Value>,
    creation_date: Option<Value>,
    modification_date: Option<Value>,
    character_book: Option<Value>,
}

/// The human names of the unkept fields in the order they are reported: tags, the creator
/// metadata other than About (V2's `creator` and `character_version`, V3's multilingual notes,
/// sources and dates), and the character book.
const UNKEPT_FIELDS: [&str; 8] = [
    "tags",
    "creator",
    "character version",
    "multilingual creator notes",
    "source",
    "creation date",
    "modification date",
    "character book",
];

impl RawUnkept {
    /// Whether each of [`UNKEPT_FIELDS`] is held, in its order.
    fn held(&self) -> [bool; UNKEPT_FIELDS.len()] {
        [
            &self.tags,
            &self.creator,
            &self.character_version,
            &self.creator_notes_multilingual,
            &self.source,
            &self.creation_date,
            &self.modification_date,
            &self.character_book,
        ]
        .map(|value| value.as_ref().is_some_and(holds))
    }
}

/// Whether a card field carries anything: not null, an empty string, an empty list or an empty object.
fn holds(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

#[derive(Deserialize)]
struct RawCard {
    name: Option<String>,
    description: Option<String>,
    creator_notes: Option<String>,
    personality: Option<String>,
    scenario: Option<String>,
    first_mes: Option<String>,
    mes_example: Option<String>,
    #[serde(flatten)]
    unkept: RawUnkept,
    data: Option<RawCardData>,
}

#[derive(Deserialize)]
struct RawCardData {
    name: Option<String>,
    description: Option<String>,
    creator_notes: Option<String>,
    personality: Option<String>,
    scenario: Option<String>,
    first_mes: Option<String>,
    mes_example: Option<String>,
    system_prompt: Option<String>,
    post_history_instructions: Option<String>,
    alternate_greetings: Option<Vec<String>>,
    extensions: Option<RawCardExtensions>,
    #[serde(flatten)]
    unkept: RawUnkept,
}

#[derive(Deserialize)]
struct RawCardExtensions {
    depth_prompt: Option<RawDepthPrompt>,
    #[serde(flatten)]
    unkept: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
struct RawDepthPrompt {
    prompt: Option<String>,
    depth: Option<u32>,
    #[serde(rename = "role")]
    _role: Option<String>,
}

/// A parsed card and the recognised fields it held that the card does not keep.
#[derive(Debug, Clone)]
pub struct ParsedCard {
    pub card: CharacterCard,
    /// The fields dropped, each once: the human names of tags, creator metadata other than About
    /// and the character book in a fixed order, then the JSON keys of `extensions` other than
    /// `depth_prompt` in alphabetical order. A field that is absent, null or empty is not listed.
    pub dropped: Vec<String>,
}

/// The unkept fields `raw` holds, from its `data` object and its top level alike.
fn dropped_fields(raw: &RawCard) -> Vec<String> {
    let held: Vec<[bool; UNKEPT_FIELDS.len()]> = raw
        .data
        .iter()
        .map(|data| &data.unkept)
        .chain([&raw.unkept])
        .map(RawUnkept::held)
        .collect();
    let mut dropped: Vec<String> = UNKEPT_FIELDS
        .into_iter()
        .enumerate()
        .filter(|(position, _)| held.iter().any(|level| level[*position]))
        .map(|(_, field)| field.to_owned())
        .collect();
    let extension_keys: BTreeSet<&String> = raw
        .data
        .iter()
        .filter_map(|data| data.extensions.as_ref())
        .flat_map(|extensions| &extensions.unkept)
        .filter(|(key, value)| holds(value) && !dropped.contains(key))
        .map(|(key, _)| key)
        .collect();
    dropped.extend(extension_keys.into_iter().cloned());
    dropped
}

/// Parses a character card from JSON like [`parse_card`], without its dropped fields.
pub fn parse_card_json(json_str: &str) -> Result<CharacterCard, CharacterError> {
    parse_card(json_str).map(|parsed| parsed.card)
}

/// Parses a character card from JSON, accepting V1 (top-level fields), V2 and V3 (`data` object) formats.
///
/// Fields in `data` take precedence over top-level fields. Returns an error if the
/// card has no name or the JSON is malformed.
pub fn parse_card(json_str: &str) -> Result<ParsedCard, CharacterError> {
    let raw: RawCard = serde_json::from_str(json_str)?;
    let dropped = dropped_fields(&raw);

    let data = raw.data.as_ref();
    let pick = |data_field: Option<&str>, top_field: Option<&str>| -> String {
        data_field
            .filter(|s| !s.is_empty())
            .or(top_field.filter(|s| !s.is_empty()))
            .unwrap_or("")
            .to_owned()
    };

    let name = pick(data.and_then(|d| d.name.as_deref()), raw.name.as_deref());
    if name.is_empty() {
        return Err(CharacterError::NoName);
    }

    let card = CharacterCard {
        name,
        description: pick(
            data.and_then(|d| d.description.as_deref()),
            raw.description.as_deref(),
        ),
        creator_notes: data
            .and_then(|d| d.creator_notes.clone())
            .or(raw.creator_notes),
        personality: pick(
            data.and_then(|d| d.personality.as_deref()),
            raw.personality.as_deref(),
        ),
        scenario: pick(
            data.and_then(|d| d.scenario.as_deref()),
            raw.scenario.as_deref(),
        ),
        first_mes: pick(
            data.and_then(|d| d.first_mes.as_deref()),
            raw.first_mes.as_deref(),
        ),
        mes_example: pick(
            data.and_then(|d| d.mes_example.as_deref()),
            raw.mes_example.as_deref(),
        ),
        system_prompt: data
            .and_then(|d| d.system_prompt.as_deref())
            .unwrap_or("")
            .to_owned(),
        post_history_instructions: data
            .and_then(|d| d.post_history_instructions.as_deref())
            .unwrap_or("")
            .to_owned(),
        alternate_greetings: data
            .and_then(|d| d.alternate_greetings.clone())
            .unwrap_or_default(),
        author_note: raw
            .data
            .and_then(|d| d.extensions)
            .and_then(|e| e.depth_prompt)
            .and_then(|dp| {
                crate::author_note::AuthorNote::from_row_parts(
                    dp.prompt,
                    dp.depth.unwrap_or(crate::author_note::DEFAULT_DEPTH),
                    false,
                )
            }),
    };
    Ok(ParsedCard { card, dropped })
}

const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

const V3_KEYWORD: &str = "ccv3";
const V2_KEYWORD: &str = "chara";

/// Extracts a base64-encoded character card JSON from a PNG `tEXt` chunk with keyword "ccv3" (a V3 card),
/// else "chara" (a V1 or V2 card).
///
/// Returns the decoded JSON string, or an error if the PNG has neither chunk. A `ccv3` chunk that
/// does not decode is an error, never a reason to read `chara` instead.
pub fn extract_png_card(png_bytes: &[u8]) -> Result<String, CharacterError> {
    if png_bytes.len() < 8 || png_bytes[..8] != PNG_SIGNATURE {
        return Err(CharacterError::InvalidPng);
    }

    let mut v3: Option<&[u8]> = None;
    let mut v2: Option<&[u8]> = None;
    let mut offset = 8;
    while offset + 12 <= png_bytes.len() {
        let length = u32::from_be_bytes([
            png_bytes[offset],
            png_bytes[offset + 1],
            png_bytes[offset + 2],
            png_bytes[offset + 3],
        ]) as usize;
        let chunk_type = &png_bytes[offset + 4..offset + 8];
        let data_start = offset + 8;
        if length > png_bytes.len() - data_start - 4 {
            break;
        }
        let data_end = data_start + length;

        if chunk_type == b"tEXt" {
            let data = &png_bytes[data_start..data_end];
            if let Some(null_pos) = data.iter().position(|&b| b == 0) {
                let (keyword, text) = (&data[..null_pos], &data[null_pos + 1..]);
                if keyword == V3_KEYWORD.as_bytes() {
                    v3.get_or_insert(text);
                } else if keyword == V2_KEYWORD.as_bytes() {
                    v2.get_or_insert(text);
                }
            }
        }

        offset = data_end + 4;
    }

    let (chunk, b64_bytes) = v3
        .map(|text| (V3_KEYWORD, text))
        .or(v2.map(|text| (V2_KEYWORD, text)))
        .ok_or(CharacterError::NoCharaChunk)?;
    let b64_str = std::str::from_utf8(b64_bytes)
        .map_err(|error| CharacterError::CharaUtf8 { chunk, error })?;
    let decoded = STANDARD
        .decode(b64_str)
        .map_err(CharacterError::CharaBase64)?;
    String::from_utf8(decoded).map_err(CharacterError::CardUtf8)
}

/// Converts a display name to a lowercase URL-safe slug (e.g. "Hello World" -> "hello-world").
pub fn slugify(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<&str>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_creator_notes_supply_about_separately_from_definition() {
        let card = parse_card_json(
            r#"{"data":{"name":"Ada","description":"Definition","creator_notes":"About Ada"}}"#,
        )
        .unwrap();
        assert_eq!(card.about(), Some("About Ada"));
        assert_eq!(card.description, "Definition");

        for json in [
            r#"{"data":{"name":"Ada","creator_notes":""}}"#,
            r#"{"data":{"name":"Ada","creator_notes":" \n "}}"#,
            r#"{"name":"Ada"}"#,
        ] {
            assert_eq!(parse_card_json(json).unwrap().about(), None);
        }
    }

    #[test]
    fn parse_old_format() {
        let json = r#"{
            "name": "Alice",
            "description": "A curious adventurer",
            "personality": "Bold and inquisitive",
            "scenario": "Lost in a forest",
            "first_mes": "Where am I?",
            "mes_example": "<START>\n{{user}}: Hello\n{{char}}: Hi there!"
        }"#;

        let card = parse_card_json(json).unwrap();
        assert_eq!(card.name, "Alice");
        assert_eq!(card.description, "A curious adventurer");
        assert_eq!(card.personality, "Bold and inquisitive");
        assert_eq!(card.scenario, "Lost in a forest");
        assert_eq!(card.first_mes, "Where am I?");
    }

    #[test]
    fn parse_new_format() {
        let json = r#"{
            "data": {
                "name": "Alice",
                "description": "A curious adventurer",
                "personality": "Bold and inquisitive",
                "scenario": "Lost in a forest",
                "first_mes": "Where am I?"
            }
        }"#;

        let card = parse_card_json(json).unwrap();
        assert_eq!(card.name, "Alice");
        assert_eq!(card.description, "A curious adventurer");
        assert_eq!(card.personality, "Bold and inquisitive");
    }

    #[test]
    fn slugify_rules() {
        assert_eq!(slugify("Hello World"), "hello-world");
        assert_eq!(slugify("foo--bar"), "foo-bar");
        assert_eq!(slugify("  spaces  "), "spaces");
        assert_eq!(slugify("CamelCase"), "camelcase");
        assert_eq!(slugify("special!@#chars"), "special-chars");
    }

    #[test]
    fn missing_fields_default() {
        let json = r#"{ "name": "Minimal", "description": "Just a desc" }"#;
        let card = parse_card_json(json).unwrap();

        assert_eq!(card.name, "Minimal");
        assert_eq!(card.description, "Just a desc");
        assert!(card.personality.is_empty());
        assert!(card.scenario.is_empty());
        assert!(card.first_mes.is_empty());
        assert!(card.mes_example.is_empty());
        assert!(card.system_prompt.is_empty());
        assert!(card.post_history_instructions.is_empty());
        assert!(card.alternate_greetings.is_empty());
    }

    #[test]
    fn parse_empty_name_errors() {
        let json = r#"{"name": "", "description": "x"}"#;
        let result = parse_card_json(json);
        assert!(result.is_err(), "empty name should return an error");
    }

    #[test]
    fn data_fields_override_top_level() {
        let json = r#"{
            "name": "TopLevel",
            "description": "top desc",
            "data": {
                "name": "DataLevel",
                "description": "data desc"
            }
        }"#;

        let card = parse_card_json(json).unwrap();
        assert_eq!(card.name, "DataLevel");
        assert_eq!(card.description, "data desc");
    }

    #[test]
    fn parses_depth_prompt_extension() {
        let json = r#"{
            "data": {
                "name": "Aria",
                "description": "x",
                "extensions": {
                    "depth_prompt": {
                        "prompt": "Stay in scene.",
                        "depth": 6,
                        "role": "system"
                    }
                }
            }
        }"#;
        let card = parse_card_json(json).unwrap();
        let note = card.author_note.expect("author_note should be Some");
        assert_eq!(note.text, "Stay in scene.");
        assert_eq!(note.depth, 6);
        assert!(!note.at_top);
    }

    #[test]
    fn empty_depth_prompt_yields_none() {
        let json = r#"{
            "data": {
                "name": "Aria",
                "description": "x",
                "extensions": {
                    "depth_prompt": { "prompt": "", "depth": 4 }
                }
            }
        }"#;
        let card = parse_card_json(json).unwrap();
        assert!(card.author_note.is_none());
    }

    #[test]
    fn depth_prompt_missing_depth_defaults_to_four() {
        let json = r#"{
            "data": {
                "name": "Aria",
                "description": "x",
                "extensions": {
                    "depth_prompt": { "prompt": "steer" }
                }
            }
        }"#;
        let card = parse_card_json(json).unwrap();
        let note = card.author_note.expect("author_note should be Some");
        assert_eq!(note.depth, 4);
    }

    #[test]
    fn no_extensions_block_yields_none() {
        let json = r#"{
            "data": { "name": "Aria", "description": "x" }
        }"#;
        let card = parse_card_json(json).unwrap();
        assert!(card.author_note.is_none());
    }

    #[test]
    fn unknown_role_value_is_accepted_and_ignored() {
        let json = r#"{
            "data": {
                "name": "Aria",
                "description": "x",
                "extensions": {
                    "depth_prompt": {
                        "prompt": "p",
                        "depth": 2,
                        "role": "user"
                    }
                }
            }
        }"#;
        let card = parse_card_json(json).unwrap();
        let note = card.author_note.expect("author_note should be Some");
        assert_eq!(note.text, "p");
        assert_eq!(note.depth, 2);
    }

    /// A PNG of tEXt chunks, each holding `(keyword, text)` verbatim.
    fn png_with_text_chunks(chunks: &[(&str, impl AsRef<[u8]>)]) -> Vec<u8> {
        let mut png = PNG_SIGNATURE.to_vec();
        for (keyword, text) in chunks {
            let mut data = keyword.as_bytes().to_vec();
            data.push(0);
            data.extend(text.as_ref());
            png.extend((data.len() as u32).to_be_bytes());
            png.extend(b"tEXt");
            png.extend(&data);
            png.extend([0; 4]);
        }
        png
    }

    #[test]
    fn a_ccv3_chunk_wins_over_chara_whatever_their_order() {
        let v3 = r#"{"spec":"chara_card_v3","data":{"name":"Ada V3"}}"#;
        let v2 = r#"{"spec":"chara_card_v2","data":{"name":"Ada V2"}}"#;

        let (v2, v3) = (STANDARD.encode(v2), STANDARD.encode(v3));
        for chunks in [
            [("chara", &v2), ("ccv3", &v3)],
            [("ccv3", &v3), ("chara", &v2)],
        ] {
            let chunks = chunks.map(|(keyword, text)| (keyword, text.as_str()));
            let json = extract_png_card(&png_with_text_chunks(&chunks)).unwrap();
            assert_eq!(parse_card_json(&json).unwrap().name, "Ada V3");
        }
    }

    #[test]
    fn a_chara_only_png_still_reads_and_one_with_neither_chunk_is_refused() {
        let v2 = r#"{"data":{"name":"Ada V2"}}"#;
        let encoded = STANDARD.encode(v2);
        let json = extract_png_card(&png_with_text_chunks(&[("chara", &encoded)])).unwrap();
        assert_eq!(json, v2);

        let error = extract_png_card(&png_with_text_chunks(&[("Comment", &encoded)])).unwrap_err();
        assert!(matches!(error, CharacterError::NoCharaChunk), "{error:?}");
    }

    #[test]
    fn a_broken_ccv3_chunk_is_refused_rather_than_falling_back_to_chara() {
        let chara = STANDARD.encode(r#"{"name":"Ada"}"#);
        let png = png_with_text_chunks(&[("chara", chara.as_str()), ("ccv3", "not base64!")]);

        let error = extract_png_card(&png).unwrap_err();
        assert!(matches!(error, CharacterError::CharaBase64(_)), "{error:?}");
    }

    #[test]
    fn a_non_utf8_chunk_is_named_in_the_refusal() {
        let not_utf8: &[u8] = &[0xff, 0xfe];
        for keyword in ["ccv3", "chara"] {
            let error =
                extract_png_card(&png_with_text_chunks(&[(keyword, not_utf8)])).unwrap_err();
            assert!(
                error
                    .to_string()
                    .starts_with(&format!("the {keyword} tEXt chunk")),
                "{error}"
            );
        }
    }

    #[test]
    fn a_v3_card_reads_through_its_data_object_like_v2() {
        let card = parse_card_json(
            r#"{"spec":"chara_card_v3","spec_version":"3.0","data":{"name":"Ada",
                "description":"d","first_mes":"Hi","alternate_greetings":["Hey"],
                "creator_notes":"About Ada"}}"#,
        )
        .unwrap();
        assert_eq!(card.name, "Ada");
        assert_eq!(card.alternate_greetings, ["Hey"]);
        assert_eq!(card.about(), Some("About Ada"));
    }

    fn dropped(json: &str) -> Vec<String> {
        parse_card(json).unwrap().dropped
    }

    #[test]
    fn dropped_fields_name_what_the_card_holds_that_is_not_kept() {
        let json = r#"{"spec":"chara_card_v3","data":{"name":"Ada","creator_notes":"About",
            "tags":["a"],"creator":"Someone","character_version":"1.2",
            "character_book":{"entries":[]},
            "extensions":{"talkativeness":"0.5","depth_prompt":{"prompt":"p","depth":4},
                "fav":true}}}"#;
        assert_eq!(
            dropped(json),
            [
                "tags",
                "creator",
                "character version",
                "character book",
                "fav",
                "talkativeness"
            ]
        );
    }

    #[test]
    fn v3_creator_metadata_other_than_about_is_named_as_dropped() {
        let json = r#"{"spec":"chara_card_v3","data":{"name":"Ada","creator_notes":"About",
            "creator_notes_multilingual":{"fr":"Notes"},"source":["https://example.com"],
            "creation_date":1700000000,"modification_date":1700000001}}"#;
        assert_eq!(
            dropped(json),
            [
                "multilingual creator notes",
                "source",
                "creation date",
                "modification date"
            ]
        );
    }

    #[test]
    fn dropped_fields_ignore_what_is_absent_empty_or_kept() {
        for json in [
            r#"{"name":"Ada"}"#,
            r#"{"data":{"name":"Ada","tags":[],"creator":"","character_version":"",
                "character_book":null,"extensions":{"depth_prompt":{"prompt":"p"},"world":""}}}"#,
        ] {
            assert_eq!(dropped(json), Vec::<String>::new(), "{json}");
        }
    }

    #[test]
    fn a_field_held_at_both_levels_is_named_once() {
        let json = r#"{"name":"Ada","tags":["a"],"data":{"name":"Ada","tags":["a"]}}"#;
        assert_eq!(dropped(json), ["tags"]);
    }

    #[test]
    fn an_extension_key_named_like_an_unkept_field_is_named_once() {
        let json = r#"{"data":{"name":"Ada","tags":["a"],"extensions":{"tags":["b"]}}}"#;
        assert_eq!(dropped(json), ["tags"]);
    }
}
