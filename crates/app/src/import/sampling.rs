//! The sampling preset adapter: one flat JSON object of a name and the sampling parameters.
//! Unlike the global preset kinds, every session links to one sampling preset, so replacing one
//! changes what those sessions send.

use adamantine_core::sampling::{SamplingOverrides, SamplingParams};
use adamantine_storage::ObjectKind;
use serde::Deserialize;

use super::{FileContent, ImportError, ImportKind, ImportObject};
use crate::sampling_presets::SamplingDocument;

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 1024 * 1024;

/// The sampling keys besides `temperature`, one of which a sampling file must hold.
const OTHER_KEYS: [&str; 6] = [
    "top_k",
    "top_p",
    "min_p",
    "repeat_last_n",
    "repeat_penalty",
    "max_tokens",
];

/// A JSON object with a `temperature` and at least one other sampling key, but without the first
/// message of a V1 card, which can carry such keys too.
pub(super) fn signature_matches(file: &FileContent<'_>) -> bool {
    file.json_object.as_ref().is_some_and(|object| {
        object.contains_key("temperature")
            && OTHER_KEYS.iter().any(|key| object.contains_key(*key))
            && !object.contains_key("first_mes")
    })
}

/// What the file holds: every key may be missing.
#[derive(Deserialize)]
struct SamplingFile {
    name: Option<String>,
    #[serde(flatten)]
    parameters: SamplingOverrides,
}

/// Reads the preset, naming it by the file stem when the file has no name. A parameter the file
/// lacks takes its value from [`SamplingParams::default`].
///
/// Errors with [`ImportError::InvalidPreset`] when a key holds the wrong kind of value, for
/// example a fractional `top_k`.
pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportObject, ImportError> {
    let object = file.object()?;
    let sampling: SamplingFile = serde_json::from_value(serde_json::Value::Object(object))
        .map_err(|source| ImportError::InvalidPreset {
            path: file.path.to_owned(),
            kind: ImportKind::Object(ObjectKind::SamplingPreset),
            source: source.into(),
        })?;
    let name = match sampling.name {
        Some(name) => name.trim().to_owned(),
        None => file.name_from_stem()?,
    };
    Ok(ImportObject::Sampling(SamplingDocument {
        name,
        params: SamplingParams::default().with_overrides(&sampling.parameters),
    }))
}

/// "Sampling · temperature T, top-p P".
pub(super) fn preview(preset: &SamplingDocument) -> String {
    format!(
        "Sampling \u{b7} temperature {}, top-p {}",
        preset.params.temperature, preset.params.top_p
    )
}
