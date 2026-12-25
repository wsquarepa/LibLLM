//! The operations on the stored instruct, context and reasoning presets, through the app crate's
//! public API on a real database and `config.toml` in a temporary data directory.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::{Path, PathBuf};

use adamantine_app::preset_store::{
    self, NameTaken, Origin, PresetDeleteError, PresetEntry, PresetRestoreError, PresetSaveError,
    SettingsDefault,
};
use adamantine_core::config::Config;
use adamantine_core::preset::{
    ContextPreset, DEEPSEEK_REASONING_PRESET_ID, DEFAULT_CONTEXT_PRESET_ID,
    DEFAULT_INSTRUCT_PRESET_ID, Diagnostic, InstructPreset, NamedPreset, OFF_REASONING_PRESET_ID,
    PresetKind, RAW_INSTRUCT_PRESET_ID, ReasoningPreset, Severity, StopSequence, blocks_save,
    builtin_context_presets, builtin_instruct_presets, builtin_reasoning_presets,
};
use adamantine_storage::db::Database;
use adamantine_storage::{DbError, ObjectKind};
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
        preset_store::list(&self.db).unwrap()
    }

    fn settings_default(&self) -> Uuid {
        let stored = self.entries().into_iter().map(|entry| entry.id);
        preset_store::settings_default(PresetKind::Instruct, stored, &self.config())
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
        self.db
            .get_preset::<InstructPreset>(id)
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

/// The database refusal a save ended in, for a save whose content has no errors.
fn database<T>(result: Result<T, PresetSaveError>) -> Result<T, DbError> {
    result.map_err(|error| match error {
        PresetSaveError::Database(error) => error,
        blocked @ PresetSaveError::Blocked { .. } => panic!("unexpected {blocked:?}"),
    })
}

fn assert_name_in_use<T: std::fmt::Debug>(result: Result<T, DbError>, taken: &str) {
    assert!(
        matches!(
            &result,
            Err(DbError::NameInUse { kind: ObjectKind::Preset(PresetKind::Instruct), name }) if name == taken
        ),
        "{result:?}"
    );
}

fn assert_locked<T: std::fmt::Debug>(result: Result<T, DbError>) {
    assert!(
        matches!(
            &result,
            Err(DbError::LockedPreset { kind: PresetKind::Instruct, name }) if name == "Raw"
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
        (entry.origin, entry.locked)
    };
    assert_eq!(flags(mine), (Origin::Authored, false));
    assert_eq!(flags(CHATML_ID), (Origin::EditedBuiltIn, false));
    assert_eq!(flags(DEFAULT_INSTRUCT_PRESET_ID), (Origin::BuiltIn, false));
    assert_eq!(flags(RAW_INSTRUCT_PRESET_ID), (Origin::BuiltIn, true));
    assert_eq!(data.settings_default(), CHATML_ID);
}

#[test]
fn the_settings_default_is_mistral_when_the_config_names_no_stored_preset() {
    let data = DataDir::new();
    data.choose_instruct(Uuid::new_v4());

    assert_eq!(data.settings_default(), DEFAULT_INSTRUCT_PRESET_ID);
}

#[test]
fn a_built_in_saved_unchanged_is_not_edited_whatever_form_its_stop_sequence_takes() {
    let data = DataDir::new();
    let mut chatml = data
        .db
        .get_preset::<InstructPreset>(CHATML_ID)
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

    let stored = data.db.get_preset::<InstructPreset>(id).unwrap();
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
            matches!(
                result,
                Err(DbError::BlankName {
                    kind: ObjectKind::Preset(PresetKind::Instruct)
                })
            ),
            "{result:?}"
        );
    }
    assert_name_in_use(preset_store::create(&data.db, &named("chatml")), "chatml");
    assert_name_in_use(
        database(preset_store::save(
            &data.db,
            mine,
            &named(" MISTRAL v3-tekken "),
        )),
        "MISTRAL v3-tekken",
    );
    assert_name_in_use(data.db.rename_preset::<InstructPreset>(mine, "phi"), "phi");
    assert_eq!(data.name(mine), "Mine");
}

#[test]
fn saving_replaces_every_field_and_renaming_changes_only_the_name() {
    let data = DataDir::new();
    let id = data.create("Draft");

    preset_store::save(&data.db, id, &full_preset("Final")).unwrap();
    data.db
        .rename_preset::<InstructPreset>(id, " Renamed ")
        .unwrap();

    let stored = data.db.get_preset::<InstructPreset>(id).unwrap();
    assert_eq!(stored.preset, full_preset("Renamed"));
    let missing = database(preset_store::save(
        &data.db,
        Uuid::new_v4(),
        &named("Other"),
    ));
    assert!(
        matches!(
            missing,
            Err(DbError::NotFound {
                kind: ObjectKind::Preset(PresetKind::Instruct),
                ..
            })
        ),
        "{missing:?}"
    );
}

#[test]
fn the_built_in_default_can_be_edited_and_renamed_but_raw_is_locked() {
    let data = DataDir::new();

    data.db
        .rename_preset::<InstructPreset>(DEFAULT_INSTRUCT_PRESET_ID, "Mistral (mine)")
        .unwrap();
    assert_eq!(data.name(DEFAULT_INSTRUCT_PRESET_ID), "Mistral (mine)");
    assert_eq!(
        data.entry(DEFAULT_INSTRUCT_PRESET_ID).origin,
        Origin::EditedBuiltIn
    );

    assert_locked(database(preset_store::save(
        &data.db,
        RAW_INSTRUCT_PRESET_ID,
        &full_preset("Raw"),
    )));
    assert_locked(
        data.db
            .rename_preset::<InstructPreset>(RAW_INSTRUCT_PRESET_ID, "Plain"),
    );
    assert_eq!(
        data.db
            .get_preset::<InstructPreset>(RAW_INSTRUCT_PRESET_ID)
            .unwrap()
            .preset,
        InstructPreset::raw()
    );
}

#[test]
fn duplicating_stores_a_copy_at_once_under_the_first_free_copy_name() {
    let data = DataDir::new();
    data.create("chatml (COPY)");

    let first = preset_store::duplicate::<InstructPreset>(&data.db, CHATML_ID).unwrap();
    let raw = preset_store::duplicate::<InstructPreset>(&data.db, RAW_INSTRUCT_PRESET_ID).unwrap();

    assert_eq!(data.name(first), "ChatML (copy 2)");
    let original = data
        .db
        .get_preset::<InstructPreset>(CHATML_ID)
        .unwrap()
        .preset;
    let copy = data.db.get_preset::<InstructPreset>(first).unwrap().preset;
    assert_eq!(
        copy,
        InstructPreset {
            name: "ChatML (copy 2)".to_owned(),
            ..original
        }
    );
    assert_eq!(data.name(raw), "Raw (copy)");
    let entry = data.entry(raw);
    assert_eq!((entry.origin, entry.locked), (Origin::Authored, false));
    preset_store::save(&data.db, raw, &full_preset("Raw (copy)")).unwrap();
}

fn delete(data: &mut DataDir, id: Uuid) -> Result<SettingsDefault, PresetDeleteError> {
    let path = data.config_path();
    preset_store::delete::<InstructPreset>(&mut data.db, &path, id)
}

fn assert_kept(result: Result<SettingsDefault, PresetDeleteError>, kept: &str) {
    assert!(
        matches!(
            &result,
            Err(PresetDeleteError::Database(DbError::KeptPreset { kind: PresetKind::Instruct, name }))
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
fn deleting_the_settings_default_rewrites_the_config_however_its_uuid_is_spelled() {
    let mut data = DataDir::new();
    let mine = data.create("Mine");
    let braced = format!("{{{}}}", mine.to_string().to_uppercase());
    std::fs::write(
        data.config_path(),
        format!("instruct_preset = \"{braced}\"\n"),
    )
    .unwrap();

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

fn story(name: &str, story_string: &str) -> ContextPreset {
    ContextPreset {
        name: name.to_owned(),
        story_string: story_string.to_owned(),
    }
}

fn thinking(name: &str, prefix: &str, suffix: &str) -> ReasoningPreset {
    ReasoningPreset {
        name: name.to_owned(),
        prefix: prefix.to_owned(),
        suffix: suffix.to_owned(),
    }
}

fn kept_error<T: std::fmt::Debug>(result: Result<T, PresetDeleteError>) -> (PresetKind, String) {
    match result {
        Err(PresetDeleteError::Database(DbError::KeptPreset { kind, name })) => (kind, name),
        other => panic!("expected a kept preset, got {other:?}"),
    }
}

fn config_with(context: Option<Uuid>, reasoning: Option<Uuid>) -> Config {
    Config {
        template_preset: context.map(|id| id.to_string()),
        reasoning_preset: reasoning.map(|id| id.to_string()),
        ..Config::default()
    }
}

#[test]
fn context_presets_are_listed_stored_renamed_and_duplicated_like_instruct_ones() {
    let data = DataDir::new();
    let default = DEFAULT_CONTEXT_PRESET_ID;

    let entries = preset_store::list::<ContextPreset>(&data.db).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (entries[0].id, entries[0].origin, entries[0].locked),
        (default, Origin::BuiltIn, false)
    );

    let id = preset_store::create(&data.db, &story("  Mine  ", "{{description}}")).unwrap();
    assert_eq!(
        data.db.get_preset::<ContextPreset>(id).unwrap().preset,
        story("Mine", "{{description}}")
    );
    let clash = preset_store::create(&data.db, &story("DEFAULT", ""));
    assert!(
        matches!(&clash, Err(DbError::NameInUse { kind: ObjectKind::Preset(PresetKind::Context), name }) if name == "DEFAULT"),
        "{clash:?}"
    );
    let blank = preset_store::create(&data.db, &story(" ", ""));
    assert!(
        matches!(
            blank,
            Err(DbError::BlankName {
                kind: ObjectKind::Preset(PresetKind::Context)
            })
        ),
        "{blank:?}"
    );

    preset_store::save(&data.db, id, &story("Final", "{{persona}}")).unwrap();
    data.db
        .rename_preset::<ContextPreset>(id, " Renamed ")
        .unwrap();
    assert_eq!(
        data.db.get_preset::<ContextPreset>(id).unwrap().preset,
        story("Renamed", "{{persona}}")
    );

    data.db
        .rename_preset::<ContextPreset>(default, "Mine (default)")
        .unwrap();
    let edited = preset_store::list::<ContextPreset>(&data.db).unwrap();
    let edited = edited.iter().find(|entry| entry.id == default).unwrap();
    assert_eq!(edited.origin, Origin::EditedBuiltIn);

    let copy = preset_store::duplicate::<ContextPreset>(&data.db, id).unwrap();
    let copied = data.db.get_preset::<ContextPreset>(copy).unwrap().preset;
    assert_eq!(copied, story("Renamed (copy)", "{{persona}}"));
}

#[test]
fn the_context_default_cannot_be_deleted_and_deleting_the_chosen_one_restores_it_in_the_config() {
    let mut data = DataDir::new();
    let mine = preset_store::create(&data.db, &story("Mine", "")).unwrap();
    adamantine_config::save_at(&data.config_path(), &config_with(Some(mine), None)).unwrap();
    let path = data.config_path();

    assert_eq!(
        kept_error(preset_store::delete::<ContextPreset>(
            &mut data.db,
            &path,
            DEFAULT_CONTEXT_PRESET_ID
        )),
        (PresetKind::Context, "Default".to_owned())
    );
    let other = preset_store::create(&data.db, &story("Other", "")).unwrap();
    assert_eq!(
        preset_store::delete::<ContextPreset>(&mut data.db, &path, other).unwrap(),
        SettingsDefault::Unchanged
    );
    assert_eq!(
        preset_store::delete::<ContextPreset>(&mut data.db, &path, mine).unwrap(),
        SettingsDefault::Replaced
    );

    assert_eq!(
        data.config().template_preset,
        Some(DEFAULT_CONTEXT_PRESET_ID.to_string())
    );
    let missing = data.db.get_preset::<ContextPreset>(mine);
    assert!(
        matches!(
            missing,
            Err(DbError::NotFound {
                kind: ObjectKind::Preset(PresetKind::Context),
                ..
            })
        ),
        "{missing:?}"
    );
}

#[test]
fn off_is_locked_and_the_reasoning_default_while_deepseek_can_be_edited_and_deleted() {
    let mut data = DataDir::new();
    let path = data.config_path();

    let locked = |result: Result<(), DbError>| {
        assert!(
            matches!(&result, Err(DbError::LockedPreset { kind: PresetKind::Reasoning, name }) if name == "Off"),
            "{result:?}"
        );
    };
    locked(database(preset_store::save(
        &data.db,
        OFF_REASONING_PRESET_ID,
        &thinking("Off", "<think>", "</think>"),
    )));
    locked(
        data.db
            .rename_preset::<ReasoningPreset>(OFF_REASONING_PRESET_ID, "Quiet"),
    );
    assert_eq!(
        kept_error(preset_store::delete::<ReasoningPreset>(
            &mut data.db,
            &path,
            OFF_REASONING_PRESET_ID
        )),
        (PresetKind::Reasoning, "Off".to_owned())
    );

    let entries = preset_store::list::<ReasoningPreset>(&data.db).unwrap();
    let off = entries
        .iter()
        .find(|entry| entry.id == OFF_REASONING_PRESET_ID)
        .unwrap();
    assert!(off.locked);
    assert_eq!(
        preset_store::settings_default(
            PresetKind::Reasoning,
            entries.iter().map(|entry| entry.id),
            &Config::default()
        ),
        OFF_REASONING_PRESET_ID
    );

    let copy =
        preset_store::duplicate::<ReasoningPreset>(&data.db, OFF_REASONING_PRESET_ID).unwrap();
    assert_eq!(
        data.db.get_preset::<ReasoningPreset>(copy).unwrap().preset,
        thinking("Off (copy)", "", "")
    );
    preset_store::save(&data.db, copy, &thinking("Off (copy)", "<a>", "</a>")).unwrap();

    preset_store::save(
        &data.db,
        DEEPSEEK_REASONING_PRESET_ID,
        &thinking("DeepSeek", "<think>", "</think>"),
    )
    .unwrap();
    adamantine_config::save_at(
        &data.config_path(),
        &config_with(None, Some(DEEPSEEK_REASONING_PRESET_ID)),
    )
    .unwrap();
    preset_store::delete::<ReasoningPreset>(&mut data.db, &path, DEEPSEEK_REASONING_PRESET_ID)
        .unwrap();
    assert_eq!(
        data.config().reasoning_preset,
        Some(OFF_REASONING_PRESET_ID.to_string())
    );
}

fn messages(diagnostics: &[Diagnostic], severity: Severity) -> Vec<&str> {
    diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == severity)
        .map(|diagnostic| diagnostic.message.as_str())
        .collect()
}

#[test]
fn an_unbalanced_story_string_is_an_error_that_blocks_saving() {
    for broken in [
        "{{#if persona}}{{persona}}",
        "{{persona}}{{/if}}",
        "{{#if persona}}{{#if scenario}}{{scenario}}{{/if}}{{/if}}",
    ] {
        let diagnostics = story("Broken", broken).diagnostics();
        assert!(blocks_save(&diagnostics), "{broken}: {diagnostics:?}");
        assert_eq!(
            messages(&diagnostics, Severity::Error).len(),
            1,
            "{broken}: {diagnostics:?}"
        );
    }
    let closed = story("Closed", "{{#if persona}}{{persona}}\n{{/if}}{{trim}}").diagnostics();
    assert_eq!(closed, []);
}

#[test]
fn saving_refuses_a_story_string_with_an_error_and_keeps_the_stored_preset() {
    let data = DataDir::new();
    let id = preset_store::create(&data.db, &story("Mine", "{{description}}")).unwrap();

    let refused = preset_store::save(&data.db, id, &story("Mine", "{{#if persona}}{{persona}}"));

    match refused {
        Err(PresetSaveError::Blocked {
            kind: PresetKind::Context,
            errors,
        }) => {
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(errors[0].contains("{{/if}}"), "{errors:?}");
        }
        other => panic!("expected the save to be blocked, got {other:?}"),
    }
    let refusal = preset_store::save(&data.db, id, &story("Mine", "{{/if}}{{#if persona}}"))
        .unwrap_err()
        .to_string();
    assert_eq!(
        refusal,
        "the context preset cannot be saved until its errors are fixed: {{/if}} has no {{#if}} \
         before it, so it renders as nothing. {{#if}} has no {{/if}} after it, so the story \
         string is not rendered as written."
    );
    assert_eq!(
        data.db.get_preset::<ContextPreset>(id).unwrap().preset,
        story("Mine", "{{description}}")
    );

    preset_store::save(&data.db, id, &story("Mine", "{{bogus}}")).unwrap();
    preset_store::create(&data.db, &story("Broken", "{{/if}}")).unwrap();
    let missing = preset_store::save(&data.db, Uuid::new_v4(), &story("Other", ""));
    assert!(
        matches!(
            missing,
            Err(PresetSaveError::Database(DbError::NotFound {
                kind: ObjectKind::Preset(PresetKind::Context),
                ..
            }))
        ),
        "{missing:?}"
    );
}

#[test]
fn a_new_preset_from_an_editor_is_refused_with_an_error_while_an_import_keeps_it() {
    let data = DataDir::new();
    let before = preset_store::list::<ContextPreset>(&data.db).unwrap().len();

    let refused = preset_store::create_checked(&data.db, &story("Broken", "{{/if}}"));

    assert!(
        matches!(
            &refused,
            Err(PresetSaveError::Blocked {
                kind: PresetKind::Context,
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(
        preset_store::list::<ContextPreset>(&data.db).unwrap().len(),
        before
    );
    let id = preset_store::create_checked(&data.db, &story("Mine", "{{bogus}}")).unwrap();
    assert_eq!(
        data.db.get_preset::<ContextPreset>(id).unwrap().preset,
        story("Mine", "{{bogus}}")
    );
    preset_store::create(&data.db, &story("Broken", "{{/if}}")).unwrap();
}

#[test]
fn an_unknown_story_string_variable_warns_without_blocking_and_known_ones_do_not() {
    let known = "{{system}}{{description}}{{personality}}{{scenario}}{{persona}}{{wiBefore}}\
        {{wi_before}}{{wiAfter}}{{wi_after}}{{mesExamples}}{{mes_examples}}{{mesExamplesRaw}}\
        {{dialogueExamples}}{{activeSpeaker}}{{active_speaker}}{{otherSpeakers}}\
        {{other_speakers}}{{characters_block}}{{roster_block}}{{char}}{{user}}{{trim}}\
        {{#if wi_before}}x{{/if}}";
    assert_eq!(story("Known", known).diagnostics(), []);

    let diagnostics = story("Unknown", "{{#if mood}}{{bogus}}{{/if}}").diagnostics();

    assert!(!blocks_save(&diagnostics), "{diagnostics:?}");
    assert_eq!(
        messages(&diagnostics, Severity::Warning),
        [
            "Unknown variable {{mood}} is never set, so {{#if mood}} never renders its block.",
            "Unknown variable {{bogus}} renders as nothing.",
        ]
    );
}

#[test]
fn a_reasoning_preset_with_one_of_prefix_and_suffix_warns_that_nothing_will_be_recognised() {
    for (prefix, suffix) in [("<think>", ""), ("", "</think>")] {
        let diagnostics = thinking("One", prefix, suffix).diagnostics();
        assert_eq!(
            diagnostics,
            [Diagnostic::warning(
                "Thinking is recognised only with both Prefix and Suffix."
            )]
        );
        assert!(!blocks_save(&diagnostics));
    }
    assert_eq!(thinking("Both", "<think>", "</think>").diagnostics(), []);
    assert_eq!(thinking("Neither", "", "").diagnostics(), []);
}

#[test]
fn an_instruct_preset_has_nothing_to_diagnose() {
    assert_eq!(full_preset("Any").diagnostics(), []);
}

const TAKEN_MESSAGE: &str = "A preset named ChatML already exists; rename it first.";

fn bundled_chatml() -> InstructPreset {
    builtin_instruct_presets()
        .into_iter()
        .find(|built_in| built_in.id == CHATML_ID)
        .unwrap()
        .preset
}

#[test]
fn restoring_an_edited_built_in_resets_its_name_and_content() {
    let data = DataDir::new();
    preset_store::save(&data.db, CHATML_ID, &full_preset("ChatML (mine)")).unwrap();
    assert_eq!(data.entry(CHATML_ID).origin, Origin::EditedBuiltIn);

    preset_store::restore::<InstructPreset>(&data.db, CHATML_ID).unwrap();

    let restored = data.entry(CHATML_ID);
    assert_eq!(restored.preset, bundled_chatml());
    assert_eq!(restored.origin, Origin::BuiltIn);
}

#[test]
fn a_restore_where_nothing_differs_from_the_bundled_copy_is_refused() {
    let data = DataDir::new();
    let created = data.create("Mine");

    for id in [CHATML_ID, RAW_INSTRUCT_PRESET_ID, created] {
        let result = preset_store::restore::<InstructPreset>(&data.db, id);

        assert!(
            matches!(result, Err(PresetRestoreError::NotEdited { .. })),
            "{id}: {result:?}"
        );
    }
}

#[test]
fn restoring_a_built_in_that_is_not_stored_is_not_found() {
    let mut data = DataDir::new();
    delete(&mut data, CHATML_ID).unwrap();

    let result = preset_store::restore::<InstructPreset>(&data.db, CHATML_ID);

    assert!(
        matches!(
            result,
            Err(PresetRestoreError::Database(DbError::NotFound {
                kind: ObjectKind::Preset(_),
                ..
            }))
        ),
        "{result:?}"
    );
}

#[test]
fn restoring_is_refused_while_another_preset_holds_the_built_ins_name_in_any_case() {
    let data = DataDir::new();
    preset_store::save(&data.db, CHATML_ID, &full_preset("ChatML (mine)")).unwrap();
    data.create("chatml");

    let refusal = preset_store::restore::<InstructPreset>(&data.db, CHATML_ID).unwrap_err();

    assert!(
        matches!(&refusal, PresetRestoreError::NameTaken(NameTaken { name }) if name == "ChatML"),
        "{refusal:?}"
    );
    assert_eq!(refusal.to_string(), TAKEN_MESSAGE);
    assert_eq!(data.entry(CHATML_ID).preset, full_preset("ChatML (mine)"));
}

#[test]
fn restoring_deleted_built_ins_re_inserts_each_at_its_fixed_identity() {
    let mut data = DataDir::new();
    delete(&mut data, CHATML_ID).unwrap();
    assert!(!names(&data.entries()).contains(&"ChatML"));

    let outcome = preset_store::restore_deleted::<InstructPreset>(&data.db).unwrap();

    assert_eq!(outcome.restored, ["ChatML"]);
    assert!(outcome.refused.is_empty());
    let entry = data.entry(CHATML_ID);
    assert_eq!(entry.preset, bundled_chatml());
    assert_eq!(entry.origin, Origin::BuiltIn);
}

#[test]
fn restoring_deleted_built_ins_restores_the_free_ones_and_reports_each_clash() {
    let mut data = DataDir::new();
    delete(&mut data, CHATML_ID).unwrap();
    let alpaca = builtin_instruct_presets()
        .into_iter()
        .find(|built_in| built_in.preset.name == "Alpaca")
        .unwrap();
    delete(&mut data, alpaca.id).unwrap();
    let squatter = data.create("chatml");

    let outcome = preset_store::restore_deleted::<InstructPreset>(&data.db).unwrap();

    assert_eq!(outcome.restored, ["Alpaca"]);
    assert_eq!(outcome.refused.len(), 1);
    assert_eq!(outcome.refused[0].to_string(), TAKEN_MESSAGE);
    assert_eq!(data.entry(alpaca.id).preset, alpaca.preset);
    assert_eq!(data.name(squatter), "chatml");
    assert!(
        data.db.get_preset::<InstructPreset>(CHATML_ID).is_err(),
        "the refused built-in stays missing"
    );
}

#[test]
fn restoring_deleted_built_ins_with_none_missing_changes_nothing() {
    let data = DataDir::new();
    preset_store::save(&data.db, CHATML_ID, &full_preset("ChatML (mine)")).unwrap();

    let outcome = preset_store::restore_deleted::<InstructPreset>(&data.db).unwrap();

    assert!(outcome.restored.is_empty());
    assert!(outcome.refused.is_empty());
    assert_eq!(data.name(CHATML_ID), "ChatML (mine)");
}

#[test]
fn context_and_reasoning_built_ins_restore_like_instruct_ones() {
    let mut data = DataDir::new();
    preset_store::save(
        &data.db,
        DEFAULT_CONTEXT_PRESET_ID,
        &story("Story", "{{description}}"),
    )
    .unwrap();
    preset_store::restore::<ContextPreset>(&data.db, DEFAULT_CONTEXT_PRESET_ID).unwrap();
    assert_eq!(
        data.db
            .get_preset::<ContextPreset>(DEFAULT_CONTEXT_PRESET_ID)
            .unwrap()
            .preset,
        builtin_context_presets().remove(0).preset
    );

    let deepseek = builtin_reasoning_presets()
        .into_iter()
        .find(|built_in| built_in.id == DEEPSEEK_REASONING_PRESET_ID)
        .unwrap();
    let path = data.config_path();
    preset_store::delete::<ReasoningPreset>(&mut data.db, &path, DEEPSEEK_REASONING_PRESET_ID)
        .unwrap();
    let outcome = preset_store::restore_deleted::<ReasoningPreset>(&data.db).unwrap();
    assert_eq!(outcome.restored, ["DeepSeek"]);
    assert_eq!(
        data.db
            .get_preset::<ReasoningPreset>(DEEPSEEK_REASONING_PRESET_ID)
            .unwrap()
            .preset,
        deepseek.preset
    );
}

#[test]
fn a_failed_restore_of_deleted_built_ins_restores_none_of_them() {
    let mut data = DataDir::new();
    let alpaca = builtin_instruct_presets()
        .into_iter()
        .find(|built_in| built_in.preset.name == "Alpaca")
        .unwrap()
        .id;
    delete(&mut data, CHATML_ID).unwrap();
    delete(&mut data, alpaca).unwrap();
    let last_restored = builtin_instruct_presets()
        .into_iter()
        .map(|built_in| built_in.id)
        .rfind(|id| [CHATML_ID, alpaca].contains(id))
        .unwrap();
    rusqlite::Connection::open(data.dir.path().join("data.db"))
        .unwrap()
        .execute_batch(&format!(
            "CREATE TRIGGER refuse BEFORE INSERT ON instruct_presets \
             WHEN NEW.id = '{last_restored}' BEGIN SELECT RAISE(ABORT, 'refused'); END"
        ))
        .unwrap();

    let error = preset_store::restore_deleted::<InstructPreset>(&data.db).unwrap_err();

    assert!(matches!(error, DbError::Query { .. }), "{error:?}");
    for id in [CHATML_ID, alpaca] {
        assert!(
            data.db.get_preset::<InstructPreset>(id).is_err(),
            "neither built-in is restored"
        );
    }
}

#[test]
fn restoring_raw_or_off_is_refused_as_nothing_to_restore() {
    let data = DataDir::new();

    let raw =
        preset_store::restore::<InstructPreset>(&data.db, RAW_INSTRUCT_PRESET_ID).unwrap_err();
    let off =
        preset_store::restore::<ReasoningPreset>(&data.db, OFF_REASONING_PRESET_ID).unwrap_err();

    assert_eq!(
        raw.to_string(),
        "the instruct preset Raw is not an edited built-in, so there is nothing to restore"
    );
    assert_eq!(
        off.to_string(),
        "the reasoning preset Off is not an edited built-in, so there is nothing to restore"
    );
}
