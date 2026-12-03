//! `admc import`: parses `--type` and prints a result per item of the shared import engine.

use std::path::{Path, PathBuf};

use adamantine_app::import::{ImportError, ImportKind, ItemResult, import_without_overwrite};
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use anyhow::Result;

/// Maps a `--type` value or alias to the kind it forces.
pub fn parse_import_kind(kind: &str) -> Result<ImportKind> {
    match kind {
        "character" | "char" => Ok(ImportKind::CharacterCard),
        "worldbook" | "wb" | "book" => Ok(ImportKind::WorldBook),
        "persona" => Ok(ImportKind::Persona),
        "prompt" | "system-prompt" => Ok(ImportKind::SystemPrompt),
        "instruct" => Ok(ImportKind::Instruct),
        "context" => Ok(ImportKind::Context),
        "reasoning" => Ok(ImportKind::Reasoning),
        "sampling" => Ok(ImportKind::Sampling),
        "macro" => Ok(ImportKind::Macro),
        _ => anyhow::bail!(
            "Unknown import type: {kind}. Use: character, char, worldbook, wb, book, persona, \
             prompt, system-prompt, instruct, context, reasoning, sampling, macro"
        ),
    }
}

/// The `--type` value that forces `kind`. A theme has none, since `admc` does not import themes.
fn type_name(kind: ImportKind) -> Option<&'static str> {
    match kind {
        ImportKind::CharacterCard => Some("character"),
        ImportKind::WorldBook => Some("worldbook"),
        ImportKind::Persona => Some("persona"),
        ImportKind::SystemPrompt => Some("prompt"),
        ImportKind::Instruct => Some("instruct"),
        ImportKind::Context => Some("context"),
        ImportKind::Reasoning => Some("reasoning"),
        ImportKind::Sampling => Some("sampling"),
        ImportKind::Macro => Some("macro"),
        ImportKind::Theme => None,
    }
}

fn success_label(kind: ImportKind) -> &'static str {
    match kind {
        ImportKind::CharacterCard => "character",
        ImportKind::WorldBook => "worldbook",
        ImportKind::Persona => "persona",
        ImportKind::SystemPrompt => "system prompt",
        ImportKind::Instruct => "instruct preset",
        ImportKind::Context => "context preset",
        ImportKind::Reasoning => "reasoning preset",
        ImportKind::Sampling => "sampling preset",
        ImportKind::Macro => "macro",
        ImportKind::Theme => "theme",
    }
}

fn file_error_message(error: &ImportError) -> String {
    match error {
        ImportError::KindNotDetected { path, candidates } => format!(
            "{}: could not detect the content type. Use --type with one of: {}",
            path.display(),
            candidates
                .iter()
                .filter_map(|kind| type_name(*kind))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => error_chain(other),
    }
}

/// Prints each item's result to stderr and returns how many failed.
fn report_items(path: &Path, results: &[ItemResult]) -> usize {
    let mut failed = 0;
    for result in results {
        match &result.outcome {
            Ok(stored) => eprintln!(
                "Imported {}: \"{}\" ({})",
                success_label(result.kind),
                result.name,
                stored.key()
            ),
            Err(error) => {
                eprintln!("Error: {}: {}", path.display(), error_chain(error));
                failed += 1;
            }
        }
    }
    failed
}

/// Imports every file, never overwriting a stored item, and errors when any item failed.
pub fn handle_import_command(files: &[PathBuf], kind: Option<&str>, db: &Database) -> Result<()> {
    if files.is_empty() {
        anyhow::bail!("No files specified. Usage: admc import <file>...");
    }
    let forced = kind.map(parse_import_kind).transpose()?;

    tracing::info!(
        phase = "start",
        file_count = files.len(),
        explicit_kind = forced.is_some(),
        "import.run"
    );

    let mut success_count = 0usize;
    let mut error_count = 0usize;
    for file in files {
        match import_without_overwrite(db, file, forced) {
            Ok(results) => {
                let failed = report_items(file, &results);
                error_count += failed;
                success_count += results.len() - failed;
            }
            Err(error) => {
                eprintln!("Error: {}", file_error_message(&error));
                error_count += 1;
            }
        }
    }

    tracing::info!(
        phase = "complete",
        file_count = files.len(),
        success_count = success_count,
        error_count = error_count,
        result = if error_count > 0 { "error" } else { "ok" },
        "import.run"
    );

    if error_count > 0 {
        anyhow::bail!("Some imports failed.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_import_kind_accepts_every_alias() {
        let aliases = [
            ("character", ImportKind::CharacterCard),
            ("char", ImportKind::CharacterCard),
            ("worldbook", ImportKind::WorldBook),
            ("wb", ImportKind::WorldBook),
            ("book", ImportKind::WorldBook),
            ("persona", ImportKind::Persona),
            ("prompt", ImportKind::SystemPrompt),
            ("system-prompt", ImportKind::SystemPrompt),
            ("instruct", ImportKind::Instruct),
            ("context", ImportKind::Context),
            ("reasoning", ImportKind::Reasoning),
            ("sampling", ImportKind::Sampling),
            ("macro", ImportKind::Macro),
        ];
        for (alias, kind) in aliases {
            assert_eq!(parse_import_kind(alias).unwrap(), kind, "{alias}");
        }
    }

    #[test]
    fn parse_import_kind_invalid() {
        assert!(parse_import_kind("invalid").is_err());
        assert!(parse_import_kind("").is_err());
    }
}
