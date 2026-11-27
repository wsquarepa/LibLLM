//! The one-time import of the preset files that the database replaced: reading them, and deciding
//! which row each becomes.

use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use uuid::Uuid;

use super::{ContextPreset, InstructPreset, NamedPreset, ReasoningPreset, Stored};

/// The parsed preset files of a data directory, each named by its file stem, which was the
/// identity the file had.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PresetFiles {
    pub instruct: Vec<InstructPreset>,
    pub context: Vec<ContextPreset>,
    pub reasoning: Vec<ReasoningPreset>,
}

/// A preset file that cannot be imported, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedPresetFile {
    pub path: PathBuf,
    pub reason: String,
}

/// What reading the preset folders found.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PresetScan {
    pub files: PresetFiles,
    /// The files `files` was parsed from.
    pub imported: Vec<PathBuf>,
    pub rejected: Vec<RejectedPresetFile>,
}

#[derive(Debug, thiserror::Error)]
#[error("failed to list the preset folder {}: {source}", .path.display())]
pub struct PresetScanError {
    path: PathBuf,
    #[source]
    source: io::Error,
}

/// Reads every `*.json` file of the `instruct`, `template` (context presets) and `reasoning`
/// folders inside `presets_dir`, in file name order. A file that cannot be read or parsed is
/// reported in [`PresetScan::rejected`]. A missing folder holds no presets.
///
/// Errors when a folder exists but cannot be listed, so that its files are not passed over.
pub fn scan_preset_files(presets_dir: &Path) -> Result<PresetScan, PresetScanError> {
    let mut scan = PresetScan::default();
    let instruct = scan_folder(&presets_dir.join("instruct"), &mut scan)?;
    let context = scan_folder(&presets_dir.join("template"), &mut scan)?;
    let reasoning = scan_folder(&presets_dir.join("reasoning"), &mut scan)?;
    scan.files = PresetFiles {
        instruct,
        context,
        reasoning,
    };
    Ok(scan)
}

fn scan_folder<T: DeserializeOwned + NamedPreset>(
    folder: &Path,
    scan: &mut PresetScan,
) -> Result<Vec<T>, PresetScanError> {
    let mut presets = Vec::new();
    for path in json_files(folder).map_err(|source| PresetScanError {
        path: folder.to_path_buf(),
        source,
    })? {
        match read_preset_file(&path) {
            Ok(preset) => {
                presets.push(preset);
                scan.imported.push(path);
            }
            Err(reason) => scan.rejected.push(RejectedPresetFile { path, reason }),
        }
    }
    Ok(presets)
}

fn json_files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn read_preset_file<T: DeserializeOwned + NamedPreset>(path: &Path) -> Result<T, String> {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| "the file name is not valid UTF-8".to_owned())?;
    let contents = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let mut preset: T = serde_json::from_str(&contents).map_err(|error| error.to_string())?;
    preset.set_name(stem.to_owned());
    Ok(preset)
}

/// The rows a preset table starts with. A file whose name matches a built-in's, in any case,
/// replaces that row's content and leaves its name and identity, because such a file stood in for
/// the built-in. Every other file becomes a new row under a new UUID.
pub fn imported_rows<T: NamedPreset>(
    built_ins: Vec<Stored<T>>,
    mut files: Vec<T>,
) -> Vec<Stored<T>> {
    // Exact names go first, so a differently cased twin cannot take the built-in from them.
    files.sort_by_key(|file| !built_ins.iter().any(|row| row.preset.name() == file.name()));
    let mut replaceable: Vec<usize> = (0..built_ins.len()).collect();
    let mut rows = built_ins;
    for mut file in files {
        let name = file.name().to_lowercase();
        let found = replaceable
            .iter()
            .position(|&row| rows[row].preset.name().to_lowercase() == name);
        match found {
            Some(slot) => {
                let row = replaceable.remove(slot);
                file.set_name(rows[row].preset.name().to_owned());
                rows[row].preset = file;
            }
            None => rows.push(Stored {
                id: Uuid::new_v4(),
                preset: file,
            }),
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::preset::{ReasoningPreset, Stored};

    fn write(root: &Path, folder: &str, file: &str, contents: &str) {
        let folder = root.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(file), contents).unwrap();
    }

    fn reasoning(name: &str, prefix: &str) -> ReasoningPreset {
        ReasoningPreset {
            name: name.to_owned(),
            prefix: prefix.to_owned(),
            ..ReasoningPreset::default()
        }
    }

    fn names_and_prefixes(rows: &[Stored<ReasoningPreset>]) -> Vec<(&str, &str)> {
        rows.iter()
            .map(|row| (row.preset.name.as_str(), row.preset.prefix.as_str()))
            .collect()
    }

    #[test]
    fn each_folder_is_read_into_its_kind_and_named_by_file_stem() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "instruct", "My One.json", r#"{"name":"inner"}"#);
        write(dir.path(), "template", "Story.json", r#"{"name":"inner"}"#);
        write(dir.path(), "reasoning", "Think.json", r#"{"name":"inner"}"#);
        write(dir.path(), "instruct", "notes.txt", "not a preset");

        let scan = scan_preset_files(dir.path()).unwrap();

        assert_eq!(scan.files.instruct.len(), 1);
        assert_eq!(scan.files.instruct[0].name, "My One");
        assert_eq!(scan.files.context[0].name, "Story");
        assert_eq!(scan.files.reasoning[0].name, "Think");
        assert_eq!(
            scan.imported,
            [
                dir.path().join("instruct/My One.json"),
                dir.path().join("template/Story.json"),
                dir.path().join("reasoning/Think.json"),
            ]
        );
        assert!(scan.rejected.is_empty(), "{:?}", scan.rejected);
    }

    #[test]
    fn a_file_that_does_not_parse_is_rejected_with_its_path_and_reason() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "instruct", "Broken.json", "{ not json");
        write(dir.path(), "instruct", "Nameless.json", r#"{"wrap":true}"#);

        let scan = scan_preset_files(dir.path()).unwrap();

        assert!(scan.files.instruct.is_empty());
        assert!(scan.imported.is_empty());
        let rejected: Vec<_> = scan.rejected.iter().map(|file| &file.path).collect();
        assert_eq!(
            rejected,
            [
                &dir.path().join("instruct/Broken.json"),
                &dir.path().join("instruct/Nameless.json"),
            ]
        );
        assert!(
            scan.rejected[0].reason.contains("line 1"),
            "{:?}",
            scan.rejected
        );
        assert!(
            scan.rejected[1].reason.contains("name"),
            "{:?}",
            scan.rejected
        );
    }

    #[test]
    fn missing_folders_hold_no_presets() {
        let dir = tempfile::tempdir().unwrap();

        let scan = scan_preset_files(&dir.path().join("presets")).unwrap();

        assert_eq!(scan, PresetScan::default());
    }

    #[test]
    fn a_folder_that_cannot_be_listed_is_an_error_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("instruct"), "a file, not a folder").unwrap();

        let error = scan_preset_files(dir.path()).unwrap_err();

        assert!(
            error
                .to_string()
                .contains(&dir.path().join("instruct").display().to_string()),
            "{error}"
        );
    }

    #[test]
    fn a_file_named_like_a_built_in_replaces_its_content_and_keeps_its_identity() {
        let built_in = Stored {
            id: Uuid::new_v4(),
            preset: reasoning("DeepSeek", "built-in"),
        };

        let rows = imported_rows(
            vec![built_in.clone()],
            vec![reasoning("deepseek", "mine"), reasoning("Other", "other")],
        );

        assert_eq!(
            names_and_prefixes(&rows),
            [("DeepSeek", "mine"), ("Other", "other")]
        );
        assert_eq!(rows[0].id, built_in.id);
        assert_ne!(rows[1].id, built_in.id);
    }

    #[test]
    fn the_exactly_named_file_takes_the_built_in_from_a_differently_cased_one() {
        let built_in = Stored {
            id: Uuid::new_v4(),
            preset: reasoning("DeepSeek", "built-in"),
        };

        let rows = imported_rows(
            vec![built_in.clone()],
            vec![
                reasoning("DEEPSEEK", "shouted"),
                reasoning("DeepSeek", "exact"),
            ],
        );

        assert_eq!(
            names_and_prefixes(&rows),
            [("DeepSeek", "exact"), ("DEEPSEEK", "shouted")]
        );
        assert_eq!(rows[0].id, built_in.id);
    }
}
