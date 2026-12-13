//! The System prompt adapter: a text file whose stem names the prompt.

use adamantine_core::system_prompt::SystemPromptFile;

use super::{FileContent, ImportError, ImportObject};

pub(super) const EXTENSIONS: &[&str] = &["txt"];

pub(super) const SIZE_CAP: u64 = 10 * 1024 * 1024;

pub(super) fn parse(file: &FileContent<'_>) -> Result<ImportObject, ImportError> {
    Ok(ImportObject::SystemPrompt(SystemPromptFile {
        name: file.name_from_stem()?,
        content: file.text()?.to_owned(),
    }))
}
