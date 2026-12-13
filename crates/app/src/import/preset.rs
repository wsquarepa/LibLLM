//! What the instruct, context and reasoning adapters share: reading a preset from a JSON object.
//! A story string with diagnostics is read as given, and stored so, as
//! [`crate::preset_store::create`] does.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::{FileContent, ImportError, ImportKind};
use crate::preset_store::GlobalPreset;

pub(super) const EXTENSIONS: &[&str] = &["json"];

pub(super) const SIZE_CAP: u64 = 1024 * 1024;

const NAME_KEY: &str = "name";

/// The preset `object` holds, its name trimmed, and named by the file stem when `object` has no
/// `name` or a null one, as a sampling preset is. Keys the preset does not have are ignored, and
/// keys it has that `object` lacks are empty.
///
/// Errors with [`ImportError::FileNameNotUtf8`] when a nameless preset's file stem is not UTF-8,
/// and with [`ImportError::InvalidPreset`] when a key holds the wrong kind of value.
pub(super) fn from_object<T: GlobalPreset + DeserializeOwned>(
    file: &FileContent<'_>,
    mut object: Map<String, Value>,
) -> Result<T, ImportError> {
    let name = match object.remove(NAME_KEY) {
        None | Some(Value::Null) => Value::String(file.name_from_stem()?),
        Some(Value::String(name)) => Value::String(name.trim().to_owned()),
        Some(other) => other,
    };
    object.insert(NAME_KEY.to_owned(), name);
    serde_json::from_value(Value::Object(object)).map_err(|source| ImportError::InvalidPreset {
        path: file.path.to_owned(),
        kind: ImportKind::Object(T::OBJECT),
        source: source.into(),
    })
}
