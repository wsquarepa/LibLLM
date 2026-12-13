//! The context preset adapter: SillyTavern's context template JSON.

use adamantine_core::preset::ContextPreset;

use super::{FileContent, ImportError, ImportObject, counted, preset};

/// A JSON object with a `story_string`.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object
        .as_ref()
        .is_some_and(|object| object.contains_key("story_string"))
}

/// "Context \u{b7} story string, N variables", the count of the distinct variables the story
/// string uses.
pub(super) fn preview(preset: &ContextPreset) -> String {
    format!(
        "Context \u{b7} story string, {}",
        counted(preset.variable_names().len(), "variable")
    )
}

/// Reads the preset from `object`, a file's top-level object or the master export's member.
pub(super) fn from_object(
    file: &FileContent<'_>,
    object: serde_json::Map<String, serde_json::Value>,
) -> Result<ImportObject, ImportError> {
    preset::from_object(file, object).map(ImportObject::Context)
}

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportObject, ImportError> {
    from_object(file, file.object()?)
}
