//! The operations on the stored instruct, context and reasoning presets, through the app crate's
//! public API on a real database and `config.toml` in a temporary data directory.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::{Path, PathBuf};

use adamantine_app::preset_store::{self, Origin, PresetDeleteError, PresetEntry};
use adamantine_core::config::Config;
use adamantine_core::preset::{
    DEFAULT_INSTRUCT_PRESET_ID, InstructPreset, RAW_INSTRUCT_PRESET_ID, StopSequence,
};
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use tempfile::TempDir;
use uuid::Uuid;

const CHATML_ID: Uuid = uuid::uuid!("89255468-b0b4-4283-a3ea-8a7fc743456d");

struct DataDir {
    dir: TempDir,
    db: Database,
}

impl DataDir {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("data.db"), None).unwrap();
        Self { dir, db }
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("config.toml")
    }

    fn choose_instruct(&self, id: Uuid) {
        let config = Config {
            instruct_preset: Some(id.to_string()),
            ..Config::default()
        };
        adamantine_config::save_at(&self.config_path(), &config).unwrap();
    }

    fn config(&self) -> Config {
        adamantine_config::load_at(&self.config_path()).unwrap()
    }

    fn entries(&self) -> Vec<PresetEntry<InstructPreset>> {
        preset_store::list(&self.db, &self.config()).unwrap()
    }

    fn entry(&self, id: Uuid) -> PresetEntry<InstructPreset> {
        self.entries()
            .into_iter()
            .find(|entry| entry.id == id)
            .unwrap()
    }

    fn create(&self, name: &str) -> Uuid {
        preset_store::create(&self.db, &named(name)).unwrap()
    }

    fn name(&self, id: Uuid) -> String {
        preset_store::get::<InstructPreset>(&self.db, id)
            .unwrap()
            .preset
            .name
    }
}

fn named(name: &str) -> InstructPreset {
    InstructPreset {
        name: name.to_owned(),
        ..InstructPreset::default()
    }
}

/// Every field set to a distinct value, the overrides 3.x dropped included.
fn full_preset(name: &str) -> InstructPreset {
    InstructPreset {
        name: name.to_owned(),
        input_sequence: "<in>".to_owned(),
        output_sequence: "<out>".to_owned(),
        system_sequence: "<sys>".to_owned(),
        input_suffix: "</in>\n".to_owned(),
        output_suffix: "</out>\n".to_owned(),
        system_suffix: "</sys>\n".to_owned(),
        first_input_sequence: "<first-in>".to_owned(),
        last_input_sequence: "<last-in>".to_owned(),
        first_output_sequence: "<first-out>".to_owned(),
        last_output_sequence: "<last-out>".to_owned(),
        separator_sequence: "\n---\n".to_owned(),
        stop_sequence: StopSequence::Multiple(vec!["</s>".to_owned(), "a, b".to_owned()]),
        system_same_as_user: true,
        sequences_as_stop_strings: true,
    }
}

fn names(entries: &[PresetEntry<InstructPreset>]) -> Vec<&str> {
    entries
        .iter()
        .map(|entry| entry.preset.name.as_str())
        .collect()
}

fn assert_name_in_use<T: std::fmt::Debug>(result: Result<T, DbError>, taken: &str) {
    assert!(
        matches!(
            &result,
            Err(DbError::PresetNameInUse { kind: "instruct", name }) if name == taken
        ),
        "{result:?}"
    );
}

fn assert_locked<T: std::fmt::Debug>(result: Result<T, DbError>) {
    assert!(
        matches!(
            &result,
            Err(DbError::LockedPreset { kind: "instruct", name }) if name == "Raw"
        ),
        "{result:?}"
    );
}

#[test]
fn the_list_is_sorted_by_name_and_marks_the_default_the_built_ins_and_the_locked_preset() {
    let data = DataDir::new();
    let mine = data.create("aardvark");
    data.choose_instruct(CHATML_ID);
    preset_store::save(&data.db, CHATML_ID, &full_preset("ChatML")).unwrap();

    let entries = data.entries();

    assert_eq!(
        names(&entries),
        [
            "aardvark",
            "Alpaca",
            "ChatML",
            "Llama 3 Instruct",
            "Mistral V3-Tekken",
            "Phi",
            "Raw"
        ]
    );
    let flags = |id| {
        let entry = data.entry(id);
        (entry.origin, entry.default, entry.locked)
    };
    assert_eq!(flags(mine), (Origin::Authored, false, false));
    assert_eq!(flags(CHATML_ID), (Origin::EditedBuiltIn, true, false));
    assert_eq!(
        flags(DEFAULT_INSTRUCT_PRESET_ID),
        (Origin::BuiltIn, false, false)
    );
    assert_eq!(
        flags(RAW_INSTRUCT_PRESET_ID),
        (Origin::BuiltIn, false, true)
    );
}

#[test]
fn the_default_badge_falls_back_to_mistral_when_the_config_names_no_preset() {
    let data = DataDir::new();
    data.choose_instruct(Uuid::new_v4());

    let defaults: Vec<Uuid> = data
        .entries()
        .into_iter()
        .filter(|entry| entry.default)
        .map(|entry| entry.id)
        .collect();

    assert_eq!(defaults, [DEFAULT_INSTRUCT_PRESET_ID]);
}

#[test]
fn a_built_in_saved_unchanged_is_not_edited_whatever_form_its_stop_sequence_takes() {
    let data = DataDir::new();
    let mut chatml = preset_store::get::<InstructPreset>(&data.db, CHATML_ID)
        .unwrap()
        .preset;
    chatml.stop_sequence = StopSequence::Multiple(chatml.stop_sequence.as_vec());

    preset_store::save(&data.db, CHATML_ID, &chatml).unwrap();

    assert_eq!(data.entry(CHATML_ID).origin, Origin::BuiltIn);
}

#[test]
fn a_new_preset_stores_every_field_under_its_trimmed_name() {
    let data = DataDir::new();

    let id = preset_store::create(&data.db, &full_preset("  Spaced  ")).unwrap();

    let stored = preset_store::get::<InstructPreset>(&data.db, id).unwrap();
    assert_eq!(stored.preset, full_preset("Spaced"));
    assert_eq!(
        stored.preset.stop_sequence.as_vec(),
        ["</s>", "a, b"],
        "a stop sequence keeps its comma"
    );
}

#[test]
fn a_name_must_be_given_and_unique_regardless_of_case() {
    let data = DataDir::new();
    let mine = data.create("Mine");

    for blank in ["", "  \t "] {
        let result = preset_store::create(&data.db, &named(blank));
        assert!(
            matches!(result, Err(DbError::BlankPresetName { kind: "instruct" })),
            "{result:?}"
        );
    }
    assert_name_in_use(preset_store::create(&data.db, &named("chatml")), "chatml");
    assert_name_in_use(
        preset_store::save(&data.db, mine, &named(" MISTRAL v3-tekken ")),
        "MISTRAL v3-tekken",
    );
    assert_name_in_use(
        preset_store::rename::<InstructPreset>(&data.db, mine, "phi"),
        "phi",
    );
    assert_eq!(data.name(mine), "Mine");
}

#[test]
fn saving_replaces_every_field_and_renaming_changes_only_the_name() {
    let data = DataDir::new();
    let id = data.create("Draft");

    preset_store::save(&data.db, id, &full_preset("Final")).unwrap();
    preset_store::rename::<InstructPreset>(&data.db, id, " Renamed ").unwrap();

    let stored = preset_store::get::<InstructPreset>(&data.db, id).unwrap();
    assert_eq!(stored.preset, full_preset("Renamed"));
    let missing = preset_store::save(&data.db, Uuid::new_v4(), &named("Other"));
    assert!(
        matches!(
            missing,
            Err(DbError::PresetNotFound {
                kind: "instruct",
                ..
            })
        ),
        "{missing:?}"
    );
}

#[test]
fn the_built_in_default_can_be_edited_and_renamed_but_raw_is_locked() {
    let data = DataDir::new();

    preset_store::rename::<InstructPreset>(&data.db, DEFAULT_INSTRUCT_PRESET_ID, "Mistral (mine)")
        .unwrap();
    assert_eq!(data.name(DEFAULT_INSTRUCT_PRESET_ID), "Mistral (mine)");
    assert_eq!(
        data.entry(DEFAULT_INSTRUCT_PRESET_ID).origin,
        Origin::EditedBuiltIn
    );

    assert_locked(preset_store::save(
        &data.db,
        RAW_INSTRUCT_PRESET_ID,
        &full_preset("Raw"),
    ));
    assert_locked(preset_store::rename::<InstructPreset>(
        &data.db,
        RAW_INSTRUCT_PRESET_ID,
        "Plain",
    ));
    assert_eq!(
        preset_store::get::<InstructPreset>(&data.db, RAW_INSTRUCT_PRESET_ID)
            .unwrap()
            .preset,
        InstructPreset::raw()
    );
}

#[test]
fn duplicating_stores_a_copy_at_once_under_the_first_free_copy_name() {
    let data = DataDir::new();
    data.create("chatml COPY");

    let first = preset_store::duplicate::<InstructPreset>(&data.db, CHATML_ID).unwrap();
    let raw = preset_store::duplicate::<InstructPreset>(&data.db, RAW_INSTRUCT_PRESET_ID).unwrap();

    assert_eq!(data.name(first), "ChatML copy 2");
    let original = preset_store::get::<InstructPreset>(&data.db, CHATML_ID)
        .unwrap()
        .preset;
    let copy = preset_store::get::<InstructPreset>(&data.db, first)
        .unwrap()
        .preset;
    assert_eq!(
        copy,
        InstructPreset {
            name: "ChatML copy 2".to_owned(),
            ..original
        }
    );
    assert_eq!(data.name(raw), "Raw copy");
    let entry = data.entry(raw);
    assert_eq!((entry.origin, entry.locked), (Origin::Authored, false));
    preset_store::save(&data.db, raw, &full_preset("Raw copy")).unwrap();
}

fn delete(data: &mut DataDir, id: Uuid) -> Result<(), PresetDeleteError> {
    let path = data.config_path();
    preset_store::delete::<InstructPreset>(&mut data.db, &path, id)
}

fn assert_kept(result: Result<(), PresetDeleteError>, kept: &str) {
    assert!(
        matches!(
            &result,
            Err(PresetDeleteError::Database(DbError::KeptPreset { kind: "instruct", name }))
                if name == kept
        ),
        "{result:?}"
    );
}

#[test]
fn mistral_and_raw_cannot_be_deleted_but_other_built_ins_can() {
    let mut data = DataDir::new();

    assert_kept(
        delete(&mut data, DEFAULT_INSTRUCT_PRESET_ID),
        "Mistral V3-Tekken",
    );
    assert_kept(delete(&mut data, RAW_INSTRUCT_PRESET_ID), "Raw");
    delete(&mut data, CHATML_ID).unwrap();

    assert!(!data.entries().iter().any(|entry| entry.id == CHATML_ID));
    assert_eq!(data.entries().len(), 5);
}

#[test]
fn deleting_the_settings_default_points_the_config_at_mistral() {
    let mut data = DataDir::new();
    let mine = data.create("Mine");
    data.choose_instruct(mine);

    delete(&mut data, mine).unwrap();

    assert_eq!(
        data.config().instruct_preset,
        Some(DEFAULT_INSTRUCT_PRESET_ID.to_string())
    );
}

#[test]
fn deleting_another_preset_leaves_the_config_as_it_was() {
    let mut data = DataDir::new();
    let mine = data.create("Mine");
    data.choose_instruct(CHATML_ID);
    let before = std::fs::read_to_string(data.config_path()).unwrap();

    delete(&mut data, mine).unwrap();

    assert_eq!(std::fs::read_to_string(data.config_path()).unwrap(), before);
}

#[test]
fn a_delete_whose_config_cannot_be_rewritten_keeps_the_preset() {
    let mut data = DataDir::new();
    let mine = data.create("Mine");
    std::fs::write(data.config_path(), "instruct_preset = [unclosed").unwrap();

    let result = delete(&mut data, mine);

    assert!(
        matches!(result, Err(PresetDeleteError::Config(_))),
        "{result:?}"
    );
    assert_eq!(data.name(mine), "Mine");
}

#[test]
fn a_delete_without_a_config_file_writes_none() {
    let mut data = DataDir::new();
    let mine = data.create("Mine");

    delete(&mut data, mine).unwrap();

    assert!(!Path::new(&data.config_path()).exists());
}
