//! Character card types and SillyTavern-compatible import/export.

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

/// Errors from character card parsing, PNG extraction, and file import.
#[derive(Debug, thiserror::Error)]
pub enum CharacterError {
    #[error("failed to parse character card JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error("character card has no name")]
    NoName,

    #[error("not a valid PNG file")]
    InvalidPng,

    #[error("chara tEXt value is not valid UTF-8: {0}")]
    CharaUtf8(std::str::Utf8Error),

    #[error("failed to base64-decode character card from PNG: {0}")]
    CharaBase64(base64::DecodeError),

    #[error("decoded character card is not valid UTF-8: {0}")]
    CardUtf8(std::string::FromUtf8Error),

    #[error("PNG file does not contain a 'chara' tEXt chunk")]
    NoCharaChunk,

    #[error("unsupported character card format: .{ext} (expected .json or .png)")]
    UnsupportedFormat { ext: String },

    #[error("character card exceeds {limit_mb} MB limit ({bytes} bytes)")]
    FileTooLarge { limit_mb: u64, bytes: u64 },

    #[error("failed to read file metadata: {path}: {source}")]
    ReadMetadata {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to read character card: {path}: {source}")]
    ReadFile {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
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
}

#[derive(Deserialize)]
struct RawCardExtensions {
    depth_prompt: Option<RawDepthPrompt>,
}

#[derive(Deserialize)]
struct RawDepthPrompt {
    prompt: Option<String>,
    depth: Option<u32>,
    #[serde(rename = "role")]
    _role: Option<String>,
}

/// Parses a character card from JSON, accepting both V1 (top-level fields) and V2 (`data` object) formats.
///
/// Fields in `data` take precedence over top-level fields. Returns an error if the
/// card has no name or the JSON is malformed.
pub fn parse_card_json(json_str: &str) -> Result<CharacterCard, CharacterError> {
    let raw: RawCard = serde_json::from_str(json_str)?;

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

    Ok(CharacterCard {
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
    })
}

const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Extracts a base64-encoded character card JSON from a PNG `tEXt` chunk with keyword "chara".
///
/// Returns the decoded JSON string, or an error if the PNG has no `chara` chunk.
pub fn extract_png_card(png_bytes: &[u8]) -> Result<String, CharacterError> {
    if png_bytes.len() < 8 || png_bytes[..8] != PNG_SIGNATURE {
        return Err(CharacterError::InvalidPng);
    }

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
                let keyword = std::str::from_utf8(&data[..null_pos]).unwrap_or("");
                if keyword == "chara" {
                    let b64_bytes = &data[null_pos + 1..];
                    let b64_str =
                        std::str::from_utf8(b64_bytes).map_err(CharacterError::CharaUtf8)?;
                    let decoded = STANDARD
                        .decode(b64_str)
                        .map_err(CharacterError::CharaBase64)?;
                    let json = String::from_utf8(decoded).map_err(CharacterError::CardUtf8)?;
                    return Ok(json);
                }
            }
        }

        offset = data_end + 4;
    }

    Err(CharacterError::NoCharaChunk)
}

const MAX_JSON_CARD_BYTES: u64 = 10 * 1024 * 1024;
const MAX_PNG_CARD_BYTES: u64 = 50 * 1024 * 1024;

/// Imports a character card from a `.json` or `.png` file on disk.
///
/// Enforces size limits (10 MB for JSON, 50 MB for PNG) and delegates to
/// `parse_card_json` or `extract_png_card` accordingly.
pub fn import_card(source: &Path) -> Result<CharacterCard, CharacterError> {
    import_card_with_picture(source).map(|(card, _)| card)
}

/// Loads a JSON or PNG card and returns the original file bytes as the picture for a PNG card.
///
/// Returns an error for unreadable, oversized or unsupported files, or malformed card metadata.
pub fn import_card_with_picture(
    source: &Path,
) -> Result<(CharacterCard, Option<Vec<u8>>), CharacterError> {
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();

    let file_size = source
        .metadata()
        .map_err(|e| CharacterError::ReadMetadata {
            path: source.to_path_buf(),
            source: e,
        })?
        .len();

    match ext.as_str() {
        "json" => {
            if file_size > MAX_JSON_CARD_BYTES {
                return Err(CharacterError::FileTooLarge {
                    limit_mb: MAX_JSON_CARD_BYTES / (1024 * 1024),
                    bytes: file_size,
                });
            }
            let contents =
                std::fs::read_to_string(source).map_err(|e| CharacterError::ReadFile {
                    path: source.to_path_buf(),
                    source: e,
                })?;
            Ok((parse_card_json(&contents)?, None))
        }
        "png" => {
            if file_size > MAX_PNG_CARD_BYTES {
                return Err(CharacterError::FileTooLarge {
                    limit_mb: MAX_PNG_CARD_BYTES / (1024 * 1024),
                    bytes: file_size,
                });
            }
            let bytes = std::fs::read(source).map_err(|e| CharacterError::ReadFile {
                path: source.to_path_buf(),
                source: e,
            })?;
            let json = extract_png_card(&bytes)?;
            Ok((parse_card_json(&json)?, Some(bytes)))
        }
        _ => Err(CharacterError::UnsupportedFormat { ext }),
    }
}

/// Assembles a system prompt from a character card's fields, optionally rendered through a context template.
///
/// Without a template, concatenates non-empty fields in a fixed order. With a template,
/// renders the story string using `ContextVars` populated from the card.
pub fn build_system_prompt(
    card: &CharacterCard,
    template: Option<&crate::preset::ContextPreset>,
) -> String {
    if let Some(tpl) = template {
        let vars = crate::preset::ContextVars {
            system: card.system_prompt.clone(),
            description: if card.description.is_empty() {
                String::new()
            } else {
                format!("You are {}.\n{}", card.name, card.description)
            },
            personality: card.personality.clone(),
            scenario: card.scenario.clone(),
            persona: String::new(),
            wi_before: String::new(),
            wi_after: String::new(),
            mes_examples: card.mes_example.clone(),
            characters_block: String::new(),
            roster_block: String::new(),
            active_speaker: String::new(),
            other_speakers: String::new(),
        };
        return tpl.render_story_string(&vars);
    }

    let mut parts: Vec<String> = Vec::new();

    if !card.system_prompt.is_empty() {
        parts.push(card.system_prompt.clone());
    }

    parts.push(format!("You are {}.", card.name));

    if !card.description.is_empty() {
        parts.push(card.description.clone());
    }

    if !card.personality.is_empty() {
        parts.push(format!("Personality: {}", card.personality));
    }

    if !card.scenario.is_empty() {
        parts.push(format!("Scenario: {}", card.scenario));
    }

    if !card.mes_example.is_empty() {
        parts.push(format!("Example dialogue:\n{}", card.mes_example));
    }

    parts.join("\n\n")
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

    fn full_character() -> CharacterCard {
        CharacterCard {
            name: "TestChar".to_string(),
            description: "A test character for integration tests.".to_string(),
            creator_notes: None,
            personality: "Helpful and precise.".to_string(),
            scenario: "In a testing environment.".to_string(),
            first_mes: "Hello, I am TestChar.".to_string(),
            mes_example: "<START>\n{{user}}: Hi\n{{char}}: Hello!".to_string(),
            system_prompt: "You are TestChar.".to_string(),
            post_history_instructions: "Stay in character.".to_string(),
            alternate_greetings: vec!["Greetings!".to_string()],
            author_note: None,
        }
    }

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
    fn build_system_prompt_without_template() {
        let card = full_character();
        let prompt = build_system_prompt(&card, None);

        assert!(
            prompt.contains(&card.description),
            "prompt should contain description"
        );
        assert!(
            prompt.contains(&card.personality),
            "prompt should contain personality"
        );
        assert!(
            prompt.contains(&card.scenario),
            "prompt should contain scenario"
        );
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
    fn build_system_prompt_with_template_preset() {
        let card = full_character();
        let dir = tempfile::TempDir::new().unwrap();
        let preset = crate::preset::resolve_template_preset("Default", dir.path());
        let result = build_system_prompt(&card, Some(&preset));

        assert!(!result.is_empty(), "rendered prompt should not be empty");
        assert!(
            result.contains(&card.name) || result.contains(&card.description),
            "rendered prompt should contain character info"
        );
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
}
