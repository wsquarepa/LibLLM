//! The one-time import of the preset files that the database replaced: reading them, and deciding
//! which row each becomes.

use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::identity::migrated_id;
use crate::redact::JsonError;

use super::{
    ContextPreset, InstructPreset, NamedPreset, OFF_REASONING_PRESET_ID, RAW_INSTRUCT_PRESET_ID,
    ReasoningPreset, Stored,
};

/// The parsed preset files of a data directory, each named by its file stem, which was the
/// identity the file had.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PresetFiles {
    pub instruct: Vec<InstructPreset>,
    pub context: Vec<ContextPreset>,
    pub reasoning: Vec<ReasoningPreset>,
}

/// Why a preset file cannot be imported. The message is shown to the user beside the path.
#[derive(Debug, thiserror::Error)]
pub enum PresetFileError {
    #[error("the file name is not valid UTF-8")]
    NameNotUtf8,
    #[error("the file cannot be read")]
    Read(#[source] io::Error),
    #[error("the file is not a valid preset")]
    Parse(#[source] JsonError),
}

/// A preset file that cannot be imported, and why.
#[derive(Debug)]
pub struct RejectedPresetFile {
    pub path: PathBuf,
    pub reason: PresetFileError,
}

/// What reading the preset folders found.
#[derive(Debug, Default)]
pub struct PresetScan {
    pub files: PresetFiles,
    /// The files `files` was parsed from.
    pub imported: Vec<PathBuf>,
    pub rejected: Vec<RejectedPresetFile>,
}

#[derive(Debug, thiserror::Error)]
#[error("failed to list the preset folder {}", .path.display())]
pub struct PresetScanError {
    path: PathBuf,
    #[source]
    source: io::Error,
}

const INSTRUCT_FOLDER: &str = "instruct";
const CONTEXT_FOLDER: &str = "template";
const REASONING_FOLDER: &str = "reasoning";

/// The folders of the preset directory that held preset files.
pub const PRESET_FOLDERS: [&str; 3] = [INSTRUCT_FOLDER, CONTEXT_FOLDER, REASONING_FOLDER];

/// Reads every `*.json` file of the [`PRESET_FOLDERS`] inside `presets_dir` (context presets are
/// in `template`), in file name order. A file that cannot be read or parsed is
/// reported in [`PresetScan::rejected`]. A missing folder holds no presets.
///
/// Errors when a folder exists but cannot be listed, so that its files are not passed over.
pub fn scan_preset_files(presets_dir: &Path) -> Result<PresetScan, PresetScanError> {
    let mut scan = PresetScan::default();
    let instruct = scan_folder(&presets_dir.join(INSTRUCT_FOLDER), &mut scan)?;
    let context = scan_folder(&presets_dir.join(CONTEXT_FOLDER), &mut scan)?;
    let reasoning = scan_folder(&presets_dir.join(REASONING_FOLDER), &mut scan)?;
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

fn read_preset_file<T: DeserializeOwned + NamedPreset>(path: &Path) -> Result<T, PresetFileError> {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or(PresetFileError::NameNotUtf8)?;
    let contents = std::fs::read_to_string(path).map_err(PresetFileError::Read)?;
    let mut preset: T =
        serde_json::from_str(&contents).map_err(|source| PresetFileError::Parse(source.into()))?;
    preset.set_name(stem.to_owned());
    Ok(preset)
}

/// Raw and Off stood for "no template" and "no reasoning split" before the library held them as
/// rows, and a file of either name was never read in their place.
const NEVER_REPLACED: [Uuid; 2] = [RAW_INSTRUCT_PRESET_ID, OFF_REASONING_PRESET_ID];

/// The rows a preset table starts with. A file whose name matches a built-in's, in any case,
/// replaces that row's content and leaves its name and identity, because such a file stood in for
/// the built-in. A file named like Raw or Off never did, so it becomes a new row renamed
/// `<name> (imported)`, or `<name> (imported N)` with the first free `N` from 2. Every other file
/// becomes a new row. A new row's UUID is [`migrated_id`] of the kind and the file's stem, its
/// name as read, so importing the same files into a restored older backup yields the same UUIDs
/// (ADR-0018).
pub fn imported_rows<T: NamedPreset>(
    built_ins: Vec<Stored<T>>,
    mut files: Vec<T>,
) -> Vec<Stored<T>> {
    // Exact names go first, so a differently cased twin cannot take the built-in from them.
    files.sort_by_key(|file| !built_ins.iter().any(|row| row.preset.name() == file.name()));
    let mut replaceable: Vec<usize> = (0..built_ins.len())
        .filter(|&row| !NEVER_REPLACED.contains(&built_ins[row].id))
        .collect();
    let reserved: Vec<String> = built_ins
        .iter()
        .filter(|row| NEVER_REPLACED.contains(&row.id))
        .map(|row| row.preset.name().to_lowercase())
        .collect();
    let (to_rename, files): (Vec<T>, Vec<T>) = files
        .into_iter()
        .partition(|file| reserved.contains(&file.name().to_lowercase()));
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
                id: migrated_id(T::KIND.as_str(), file.name()),
                preset: file,
            }),
        }
    }
    // These go last, so that no name they are given can be one a file already has.
    for mut file in to_rename {
        let id = migrated_id(T::KIND.as_str(), file.name());
        file.set_name(free_imported_name(&rows, file.name()));
        rows.push(Stored { id, preset: file });
    }
    rows
}

/// The first of `<name> (imported)`, `<name> (imported 2)` and so on that no row has in any case.
fn free_imported_name<T: NamedPreset>(rows: &[Stored<T>], name: &str) -> String {
    let mut candidate = format!("{name} (imported)");
    let mut number = 1;
    while rows
        .iter()
        .any(|row| row.preset.name().to_lowercase() == candidate.to_lowercase())
    {
        number += 1;
        candidate = format!("{name} (imported {number})");
    }
    candidate
}

#[cfg(test)]
mod tests {
    use uuid::{Uuid, uuid};

    use super::*;
    use crate::preset::{
        InstructPreset, ReasoningPreset, Stored, builtin_instruct_presets,
        builtin_reasoning_presets,
    };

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

    const BUILT_IN_ID: Uuid = Uuid::from_u128(1);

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
        for (file, expected) in scan.rejected.iter().zip(["line 1", "name"]) {
            assert!(matches!(file.reason, PresetFileError::Parse(_)), "{file:?}");
            assert_eq!(file.reason.to_string(), "the file is not a valid preset");
            let chain = crate::text::error_chain(&file.reason);
            assert!(chain.contains(expected), "{chain}");
            let source = std::error::Error::source(&file.reason).unwrap();
            assert!(source.is::<JsonError>(), "{file:?}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_rejected_with_the_io_error_as_its_source() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("instruct/Folder.json")).unwrap();

        let scan = scan_preset_files(dir.path()).unwrap();

        let [file] = scan.rejected.as_slice() else {
            panic!("expected one rejected file, got {:?}", scan.rejected);
        };
        assert!(matches!(file.reason, PresetFileError::Read(_)), "{file:?}");
        assert_eq!(file.reason.to_string(), "the file cannot be read");
        let source = std::error::Error::source(&file.reason).unwrap();
        assert!(source.is::<io::Error>(), "{file:?}");
    }

    #[test]
    fn missing_folders_hold_no_presets() {
        let dir = tempfile::tempdir().unwrap();

        let scan = scan_preset_files(&dir.path().join("presets")).unwrap();

        assert_eq!(scan.files, PresetFiles::default());
        assert!(scan.imported.is_empty());
        assert!(scan.rejected.is_empty(), "{:?}", scan.rejected);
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
            id: BUILT_IN_ID,
            preset: reasoning("DeepSeek", "built-in"),
        };

        let rows = imported_rows(
            vec![built_in],
            vec![reasoning("deepseek", "mine"), reasoning("Other", "other")],
        );

        assert_eq!(
            names_and_prefixes(&rows),
            [("DeepSeek", "mine"), ("Other", "other")]
        );
        assert_eq!(
            [rows[0].id, rows[1].id],
            [BUILT_IN_ID, uuid!("8375d684-a964-54aa-8047-132cbb1d0dad")]
        );
    }

    #[test]
    fn a_file_named_like_raw_or_off_is_imported_beside_the_built_in() {
        let raw = InstructPreset {
            name: "raw".to_owned(),
            input_sequence: "<mine>".to_owned(),
            ..InstructPreset::default()
        };

        let instruct = imported_rows(builtin_instruct_presets(), vec![raw.clone()]);
        let reasoning = imported_rows(builtin_reasoning_presets(), vec![reasoning("OFF", "mine")]);

        let built_in_count = builtin_instruct_presets().len();
        assert_eq!(&instruct[..built_in_count], builtin_instruct_presets());
        assert_eq!(
            instruct[built_in_count].preset,
            InstructPreset {
                name: "raw (imported)".to_owned(),
                ..raw
            }
        );
        let built_in_count = builtin_reasoning_presets().len();
        assert_eq!(&reasoning[..built_in_count], builtin_reasoning_presets());
        assert_eq!(
            names_and_prefixes(&reasoning[built_in_count..]),
            [("OFF (imported)", "mine")]
        );
        assert_eq!(
            [instruct.last().unwrap().id, reasoning.last().unwrap().id],
            [
                uuid!("a30cf4b6-1b5b-59fa-a9fa-537f7833dc02"),
                uuid!("976627fc-6043-555d-b358-e15e26dccc47")
            ]
        );
    }

    #[test]
    fn a_sentinel_named_file_takes_the_next_free_imported_name() {
        let files = vec![
            reasoning("Off", "first"),
            reasoning("off (Imported)", "a file of that name"),
            reasoning("OFF", "second"),
            reasoning("Off (imported 3)", "another"),
            reasoning("off", "third"),
        ];

        let rows = imported_rows(builtin_reasoning_presets(), files);

        assert_eq!(
            names_and_prefixes(&rows[builtin_reasoning_presets().len()..]),
            [
                ("off (Imported)", "a file of that name"),
                ("Off (imported 3)", "another"),
                ("Off (imported 2)", "first"),
                ("OFF (imported 4)", "second"),
                ("off (imported 5)", "third"),
            ]
        );
    }

    #[test]
    fn a_name_that_is_a_sentinel_of_another_kind_is_an_ordinary_name() {
        let off = InstructPreset {
            name: "Off".to_owned(),
            ..InstructPreset::default()
        };

        let rows = imported_rows(builtin_instruct_presets(), vec![off]);

        assert_eq!(rows.last().unwrap().preset.name, "Off");
    }

    #[test]
    fn the_exactly_named_file_takes_the_built_in_from_a_differently_cased_one() {
        let built_in = Stored {
            id: BUILT_IN_ID,
            preset: reasoning("DeepSeek", "built-in"),
        };

        let rows = imported_rows(
            vec![built_in],
            vec![
                reasoning("DEEPSEEK", "shouted"),
                reasoning("DeepSeek", "exact"),
            ],
        );

        assert_eq!(
            names_and_prefixes(&rows),
            [("DeepSeek", "exact"), ("DEEPSEEK", "shouted")]
        );
        assert_eq!(
            [rows[0].id, rows[1].id],
            [BUILT_IN_ID, uuid!("fefe7437-23dc-5607-a913-fc6bd56c29c2")]
        );
    }
}
