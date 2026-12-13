//! The Persona adapter: a text file whose stem names the persona.

use adamantine_core::persona::PersonaFile;

use super::{FileContent, ImportError, ImportObject};

pub(super) const EXTENSIONS: &[&str] = &["txt"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportObject, ImportError> {
    Ok(ImportObject::Persona(PersonaFile {
        name: file.name_from_stem()?,
        persona: file.text()?.to_owned(),
    }))
}
