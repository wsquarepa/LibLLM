//! The SillyTavern master export adapter: one JSON file holding a user's instruct, context,
//! system prompt and reasoning settings, which becomes one item per contained object. It is
//! detected by its keys only, since no single kind covers its items.

use adamantine_core::system_prompt::SystemPromptFile;
use adamantine_storage::ObjectKind;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{FileContent, ImportError, ImportKind, ImportObject, context, instruct, reasoning};

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 1024 * 1024;

/// An object an export holds.
#[derive(Clone, Copy)]
enum Member {
    Instruct,
    Context,
    SystemPrompt,
    Reasoning,
}

impl Member {
    /// Every member, in the order an export's items are listed.
    const ALL: [Self; 4] = [
        Self::Instruct,
        Self::Context,
        Self::SystemPrompt,
        Self::Reasoning,
    ];

    /// The key the export holds the member under.
    fn key(self) -> &'static str {
        match self {
            Self::Instruct => "instruct",
            Self::Context => "context",
            Self::SystemPrompt => "sysprompt",
            Self::Reasoning => "reasoning",
        }
    }
}

fn member<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a Map<String, Value>> {
    object.get(key).and_then(Value::as_object)
}

/// A JSON object with at least one of `instruct`, `context`, `sysprompt` and `reasoning` whose
/// value is an object.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object.as_ref().is_some_and(|object| {
        Member::ALL
            .iter()
            .any(|kind| member(object, kind.key()).is_some())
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
) -> Result<ImportObject, ImportError> {
    let member: SystemPromptMember = serde_json::from_value(Value::Object(object.clone()))
        .map_err(|source| ImportError::InvalidPreset {
            path: file.path.to_owned(),
            kind: ImportKind::Object(ObjectKind::SystemPrompt),
            source: source.into(),
        })?;
    let name = match member.name {
        Some(name) => name.trim().to_owned(),
        None => file.name_from_stem()?,
    };
    Ok(ImportObject::ExportedSystemPrompt(SystemPromptFile {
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
pub(super) fn parse(file: &FileContent<'_>) -> Result<Vec<ImportObject>, ImportError> {
    let object = file.object()?;
    Member::ALL
        .into_iter()
        .filter_map(|kind| member(&object, kind.key()).map(|member| (kind, member)))
        .map(|(kind, member)| match kind {
            Member::Instruct => instruct::from_object(file, member.clone()),
            Member::Context => context::from_object(file, member.clone()),
            Member::SystemPrompt => system_prompt(file, member),
            Member::Reasoning => reasoning::from_object(file, member.clone()),
        })
        .collect()
}
