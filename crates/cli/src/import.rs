//! `admc import`: parses `--type` and prints a result per item of the shared import engine.

use std::path::{Path, PathBuf};

use adamantine_app::import::{ImportError, ImportKind, ItemResult, import_without_overwrite};
use adamantine_core::preset::PresetKind;
use adamantine_core::text::error_chain;
use adamantine_storage::ObjectKind;
use adamantine_storage::db::Database;
use anyhow::Result;

/// Maps a `--type` value or alias to the kind it forces.
pub fn parse_import_kind(kind: &str) -> Result<ObjectKind> {
    match kind {
        "character" | "char" => Ok(ObjectKind::Character),
        "worldbook" | "wb" | "book" => Ok(ObjectKind::Worldbook),
        "persona" => Ok(ObjectKind::Persona),
        "prompt" | "system-prompt" => Ok(ObjectKind::SystemPrompt),
        "instruct" => Ok(ObjectKind::Preset(PresetKind::Instruct)),
        "context" => Ok(ObjectKind::Preset(PresetKind::Context)),
        "reasoning" => Ok(ObjectKind::Preset(PresetKind::Reasoning)),
        "sampling" => Ok(ObjectKind::SamplingPreset),
        "macro" => Ok(ObjectKind::Macro),
        _ => anyhow::bail!(
            "Unknown import type: {kind}. Use: character, char, worldbook, wb, book, persona, \
             prompt, system-prompt, instruct, context, reasoning, sampling, macro"
        ),
    }
}

/// The `--type` value that forces `kind`. A theme has none, since `admc` does not import themes.
fn type_name(kind: ImportKind) -> Option<&'static str> {
    let ImportKind::Object(kind) = kind else {
        return None;
    };
    Some(match kind {
        ObjectKind::Character => "character",
        ObjectKind::Worldbook => "worldbook",
        ObjectKind::Persona => "persona",
        ObjectKind::SystemPrompt => "prompt",
        ObjectKind::Preset(kind) => kind.as_str(),
        ObjectKind::SamplingPreset => "sampling",
        ObjectKind::Macro => "macro",
    })
}

/// `kind` as a line about a stored item names it.
fn success_label(kind: ObjectKind) -> String {
    match kind {
        ObjectKind::Worldbook => "worldbook".to_owned(),
        _ => kind.to_string(),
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
            Ok(id) => {
                eprintln!(
                    "Imported {}: \"{}\" ({id})",
                    success_label(id.kind()),
                    result.name,
                );
                // On a line of its own, so that the line of an item ends with its id.
                if let Some(left_out) = &result.left_out {
                    eprintln!("  {left_out}");
                }
            }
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
            ("character", ObjectKind::Character),
            ("char", ObjectKind::Character),
            ("worldbook", ObjectKind::Worldbook),
            ("wb", ObjectKind::Worldbook),
            ("book", ObjectKind::Worldbook),
            ("persona", ObjectKind::Persona),
            ("prompt", ObjectKind::SystemPrompt),
            ("system-prompt", ObjectKind::SystemPrompt),
            ("instruct", ObjectKind::Preset(PresetKind::Instruct)),
            ("context", ObjectKind::Preset(PresetKind::Context)),
            ("reasoning", ObjectKind::Preset(PresetKind::Reasoning)),
            ("sampling", ObjectKind::SamplingPreset),
            ("macro", ObjectKind::Macro),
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
