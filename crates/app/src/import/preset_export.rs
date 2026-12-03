//! The SillyTavern master export adapter: one JSON file holding a user's instruct, context,
//! system prompt and reasoning settings, which becomes one item per contained object. It is
//! detected by its keys only, since no single kind covers its items.

use adamantine_core::system_prompt::SystemPromptFile;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{
    FileContent, ImportError, ImportItem, ImportKind, context, instruct, reasoning,
};

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 1024 * 1024;

const INSTRUCT_KEY: &str = "instruct";
const CONTEXT_KEY: &str = "context";
const SYSTEM_PROMPT_KEY: &str = "sysprompt";
const REASONING_KEY: &str = "reasoning";

/// The keys of the objects an export holds, in the order its items are listed.
const MEMBER_KEYS: [&str; 4] = [INSTRUCT_KEY, CONTEXT_KEY, SYSTEM_PROMPT_KEY, REASONING_KEY];

fn member<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a Map<String, Value>> {
    object.get(key).and_then(Value::as_object)
}

/// A JSON object with at least one of `instruct`, `context`, `sysprompt` and `reasoning` whose
/// value is an object.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object.as_ref().is_some_and(|object| {
        MEMBER_KEYS
            .iter()
            .any(|key| member(object, key).is_some())
    })
}

/// The `sysprompt` object of an export.
#[derive(Deserialize)]
struct SystemPromptMember {
    name: Option<String>,
    #[serde(default)]
    content: String,
}

fn system_prompt(
    file: &FileContent<'_>,
    object: &Map<String, Value>,
) -> Result<ImportItem, ImportError> {
    let member: SystemPromptMember = serde_json::from_value(Value::Object(object.clone()))
        .map_err(|source| ImportError::InvalidPreset {
            path: file.path.to_owned(),
            kind: ImportKind::SystemPrompt,
            source: source.into(),
        })?;
    let name = match member.name {
        Some(name) => name.trim().to_owned(),
        None => file.name_from_stem()?,
    };
    Ok(ImportItem::ExportedSystemPrompt(SystemPromptFile {
        name,
        content: member.content,
    }))
}

/// One item per object of the export that is one of its four keys, in the order `instruct`,
/// `context`, `sysprompt`, `reasoning`. Other keys, and those four holding anything but an
/// object, are ignored.
///
/// Errors when the file is not UTF-8 or not a JSON object, or with
/// [`ImportError::InvalidPreset`] when one of the objects holds the wrong kind of value.
pub(super) fn parse(file: &FileContent<'_>) -> Result<Vec<ImportItem>, ImportError> {
    let object = file.object()?;
    MEMBER_KEYS
        .iter()
        .filter_map(|key| member(&object, key).map(|member| (*key, member)))
        .map(|(key, member)| match key {
            INSTRUCT_KEY => instruct::from_object(file, member.clone()),
            CONTEXT_KEY => context::from_object(file, member.clone()),
            REASONING_KEY => reasoning::from_object(file, member.clone()),
            _ => system_prompt(file, member),
        })
        .collect()
}
