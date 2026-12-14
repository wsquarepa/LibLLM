//! `admc preset` for every kind, and that `admc` itself never offers a server template match.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::Path;
use std::process::{Command, Output};

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::writer_lock::WriterLock;
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_storage::db::migrations::rewind::rewind_schema;
use adamantine_storage::db::{Database, PresetRow};
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::common;

const CHATML_TEMPLATE: &str = "{% for message in messages %}<|im_start|>{{ message['role'] }}\n\
    {{ message['content'] }}<|im_end|>\n{% endfor %}\
    {% if add_generation_prompt %}<|im_start|>assistant\n{% endif %}";

fn admc(data_dir: &std::path::Path, args: &[&str]) -> Command {
    let mut command = Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(data_dir)
        .arg("--no-encrypt")
        .args(args)
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ASKPASS")
        .stdin(std::process::Stdio::null());
    command
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn assert_succeeded(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        text(&output.stdout),
        text(&output.stderr)
    );
}

/// One preset kind and what its commands are tried on.
struct Kind {
    name: &'static str,
    /// The built-in every choice falls back on, which can never be deleted.
    kept: &'static str,
    /// What `edited` leaves for `show`, as fields of its JSON.
    #[cfg_attr(
        not(unix),
        expect(dead_code, reason = "only the Unix `$EDITOR` mock tests edit")
    )]
    edited_fields: &'static [(&'static str, &'static str)],
    /// A JSON document that replaces a preset with one named "Edited".
    #[cfg_attr(
        not(unix),
        expect(dead_code, reason = "only the Unix `$EDITOR` mock tests edit")
    )]
    edited: &'static str,
}

const INSTRUCT: Kind = Kind {
    name: "instruct",
    kept: "Mistral V3-Tekken",
    edited: r#"{"name":"Edited","input_sequence":"<u>","output_sequence":"<a>"}"#,
    edited_fields: &[("input_sequence", "<u>"), ("output_sequence", "<a>")],
};
const CONTEXT: Kind = Kind {
    name: "context",
    kept: "Default",
    edited: r#"{"name":"Edited","story_string":"{{description}}"}"#,
    edited_fields: &[("story_string", "{{description}}")],
};
const REASONING: Kind = Kind {
    name: "reasoning",
    kept: "Off",
    edited: r#"{"name":"Edited","prefix":"<t>","suffix":"</t>"}"#,
    edited_fields: &[("prefix", "<t>"), ("suffix", "</t>")],
};
const SAMPLING: Kind = Kind {
    name: "sampling",
    kept: "Default",
    edited: r#"{"name":"Edited","temperature":0.5,"top_k":10,"top_p":0.9,"min_p":0.1,"repeat_last_n":8,"repeat_penalty":1.1,"max_tokens":64}"#,
    edited_fields: &[("max_tokens", "64")],
};
const KINDS: [Kind; 4] = [INSTRUCT, CONTEXT, REASONING, SAMPLING];

fn new_data_dir() -> tempfile::TempDir {
    let dir = common::temp_dir();
    drop(set_up_plaintext(dir.path()).unwrap());
    dir
}

fn preset(dir: &Path, command: &str, kind: &Kind, rest: &[&str]) -> Output {
    admc(dir, &["preset", command, "--kind", kind.name])
        .args(rest)
        .output()
        .unwrap()
}

/// What a command that must succeed printed on stdout.
fn succeeds(output: Output) -> String {
    assert_succeeded(&output);
    text(&output.stdout)
}

/// What a command that must be refused printed on stderr, after it left stdout empty.
fn refused(output: Output) -> String {
    assert!(
        !output.status.success(),
        "stdout: {}\nstderr: {}",
        text(&output.stdout),
        text(&output.stderr)
    );
    assert_eq!(text(&output.stdout), "");
    text(&output.stderr)
}

fn listed_names(dir: &Path, kind: &Kind) -> Vec<String> {
    succeeds(preset(dir, "list", kind, &[]))
        .lines()
        .map(|line| line.split("  (").next().unwrap().to_owned())
        .collect()
}

fn shown(dir: &Path, kind: &Kind, name: &str) -> serde_json::Value {
    serde_json::from_str(&succeeds(preset(dir, "show", kind, &[name]))).unwrap()
}

fn nameless(mut preset: serde_json::Value) -> serde_json::Value {
    preset["name"] = serde_json::Value::Null;
    preset
}

fn config(dir: &Path) -> toml::Table {
    std::fs::read_to_string(dir.join("config.toml"))
        .map(|contents| contents.parse().unwrap())
        .unwrap_or_default()
}

/// How storage refuses `name` for a preset of `kind` because another one has it.
fn name_in_use(kind: &Kind, name: &str) -> String {
    if kind.name == "sampling" {
        format!("a sampling preset named {name:?} already exists")
    } else {
        format!("another {} preset is named {name:?}", kind.name)
    }
}

/// The UUID of the global preset `name` of `kind`.
fn stored_id(dir: &Path, kind: &Kind, name: &str) -> String {
    let db = Database::open(&dir.join("data.db"), None).unwrap();
    let id = match kind.name {
        "instruct" => id_named::<InstructPreset>(&db, name),
        "context" => id_named::<ContextPreset>(&db, name),
        _ => id_named::<ReasoningPreset>(&db, name),
    };
    id.unwrap().to_string()
}

fn id_named<T: PresetRow>(db: &Database, name: &str) -> Option<Uuid> {
    db.list_presets::<T>()
        .unwrap()
        .into_iter()
        .find(|row| row.preset.row_name() == name)
        .map(|row| row.id)
}

#[test]
fn list_names_every_preset_of_the_kind_and_marks_the_default_and_the_locked() {
    let dir = new_data_dir();

    let instruct = succeeds(preset(dir.path(), "list", &INSTRUCT, &[]));
    for line in [
        "Mistral V3-Tekken  (default, built-in)",
        "Raw  (built-in, locked)",
        "ChatML  (built-in)",
    ] {
        assert!(
            instruct.lines().any(|found| found == line),
            "{line}: {instruct}"
        );
    }
    assert_eq!(listed_names(dir.path(), &CONTEXT), ["Default"]);
    assert_eq!(listed_names(dir.path(), &REASONING), ["DeepSeek", "Off"]);
    assert_eq!(
        succeeds(preset(dir.path(), "list", &SAMPLING, &[])),
        "Default  (default)\n"
    );
}

#[test]
fn show_prints_the_preset_as_json() {
    let dir = new_data_dir();

    let chatml = shown(dir.path(), &INSTRUCT, "ChatML");
    assert_eq!(chatml["name"], "ChatML");
    assert!(
        chatml["input_sequence"]
            .as_str()
            .unwrap()
            .contains("im_start")
    );
    let sampling = shown(dir.path(), &SAMPLING, "Default");
    assert_eq!(sampling["name"], "Default");
    assert!(sampling["temperature"].is_number());
}

#[test]
fn a_name_resolves_exactly_and_an_unknown_one_fails_listing_the_valid_names() {
    let dir = new_data_dir();

    for kind in KINDS {
        let typo = kind.kept.to_lowercase();
        for (command, rest) in [
            ("show", vec![typo.as_str()]),
            ("rename", vec![typo.as_str(), "x"]),
            ("duplicate", vec![typo.as_str()]),
            ("delete", vec![typo.as_str()]),
            ("edit", vec![typo.as_str()]),
            ("default", vec![typo.as_str()]),
            ("export", vec![typo.as_str(), "unused.json"]),
        ] {
            if command == "default" && kind.name == "sampling" {
                continue;
            }

            let stderr = refused(preset(dir.path(), command, &kind, &rest));

            assert!(
                stderr.contains(&format!("no {} preset is named \"{typo}\"", kind.name)),
                "{command} {}: {stderr}",
                kind.name
            );
            for name in listed_names(dir.path(), &kind) {
                assert!(
                    stderr.lines().any(|line| line.trim() == name),
                    "{name} in {command} {}: {stderr}",
                    kind.name
                );
            }
        }
    }
}

#[test]
fn duplicate_stores_a_copy_under_the_first_free_copy_name_and_says_so() {
    let dir = new_data_dir();

    for kind in KINDS {
        let first = succeeds(preset(dir.path(), "duplicate", &kind, &[kind.kept]));
        let second = succeeds(preset(dir.path(), "duplicate", &kind, &[kind.kept]));

        assert_eq!(
            first,
            format!(
                "Duplicated the {} preset \"{}\" as \"{} (copy)\".\n",
                kind.name, kind.kept, kind.kept
            )
        );
        assert!(
            second.contains(&format!("\"{} (copy 2)\"", kind.kept)),
            "{second}"
        );
        let names = listed_names(dir.path(), &kind);
        assert!(
            names.contains(&format!("{} (copy)", kind.kept)),
            "{names:?}"
        );
        assert!(
            names.contains(&format!("{} (copy 2)", kind.kept)),
            "{names:?}"
        );
        assert_eq!(
            nameless(shown(dir.path(), &kind, &format!("{} (copy)", kind.kept))),
            nameless(shown(dir.path(), &kind, kind.kept)),
            "{}",
            kind.name
        );
    }
}

#[test]
fn rename_changes_only_the_name_and_refuses_what_the_app_refuses() {
    let dir = new_data_dir();

    for kind in KINDS {
        let copy = format!("{} (copy)", kind.kept);
        succeeds(preset(dir.path(), "duplicate", &kind, &[kind.kept]));
        let before = nameless(shown(dir.path(), &kind, &copy));

        let padded = if kind.name == "sampling" {
            "Mine"
        } else {
            "  Mine  "
        };

        let said = succeeds(preset(dir.path(), "rename", &kind, &[&copy, padded]));

        assert_eq!(
            said,
            format!("Renamed the {} preset \"{copy}\" to \"Mine\".\n", kind.name)
        );
        assert_eq!(nameless(shown(dir.path(), &kind, "Mine")), before);
        assert!(!listed_names(dir.path(), &kind).contains(&copy));

        let taken = kind.kept.to_uppercase();
        assert_eq!(
            refused(preset(dir.path(), "rename", &kind, &["Mine", &taken])),
            format!("Error: {}\n", name_in_use(&kind, &taken))
        );
        let article = if kind.name == "sampling" { "a" } else { "the" };
        assert_eq!(
            refused(preset(dir.path(), "rename", &kind, &["Mine", "   "])),
            format!("Error: {article} {} preset needs a name\n", kind.name)
        );
        assert!(listed_names(dir.path(), &kind).contains(&"Mine".to_owned()));
    }
    for (kind, locked) in [(INSTRUCT, "Raw"), (REASONING, "Off")] {
        let stderr = refused(preset(dir.path(), "rename", &kind, &[locked, "Plain"]));
        assert!(stderr.contains("is locked"), "{}: {stderr}", kind.name);
    }
}

#[test]
fn delete_removes_a_preset_and_refuses_each_kinds_default_and_locked_preset() {
    let dir = new_data_dir();

    for kind in KINDS {
        let copy = format!("{} (copy)", kind.kept);
        succeeds(preset(dir.path(), "duplicate", &kind, &[kind.kept]));

        let said = succeeds(preset(dir.path(), "delete", &kind, &[&copy]));

        assert!(
            said.starts_with(&format!("Deleted the {} preset \"{copy}\".", kind.name)),
            "{said}"
        );
        assert!(!listed_names(dir.path(), &kind).contains(&copy));
        let kept = refused(preset(dir.path(), "delete", &kind, &[kind.kept]));
        assert!(kept.contains("cannot be deleted"), "{}: {kept}", kind.name);
        assert!(listed_names(dir.path(), &kind).contains(&kind.kept.to_owned()));
    }
    let raw = refused(preset(dir.path(), "delete", &INSTRUCT, &["Raw"]));
    assert!(raw.contains("cannot be deleted"), "{raw}");
}

#[test]
fn deleting_a_sampling_preset_moves_its_sessions_to_default_and_says_how_many() {
    let dir = new_data_dir();
    succeeds(preset(dir.path(), "duplicate", &SAMPLING, &["Default"]));
    let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
    let copy = db
        .list_sampling_presets()
        .unwrap()
        .into_iter()
        .find(|preset| preset.name == "Default (copy)")
        .unwrap();
    db.insert_session("linked", &common::linear_session(Vec::new()), None)
        .unwrap();
    db.set_session_sampling_preset("linked", copy.id).unwrap();
    drop(db);

    let said = succeeds(preset(dir.path(), "delete", &SAMPLING, &["Default (copy)"]));

    assert_eq!(
        said,
        "Deleted the sampling preset \"Default (copy)\". 1 session moved to Default.\n"
    );
    let db = Database::open(&dir.path().join("data.db"), None).unwrap();
    assert_eq!(
        db.session_sampling_preset("linked").unwrap().name,
        "Default"
    );
}

#[test]
fn default_sets_the_settings_default_and_deleting_it_points_the_config_back_at_the_kinds_default() {
    let dir = new_data_dir();
    succeeds(preset(dir.path(), "duplicate", &CONTEXT, &["Default"]));
    for (kind, setting, target, fallback) in [
        (INSTRUCT, "instruct_preset", "ChatML", "Mistral V3-Tekken"),
        (CONTEXT, "template_preset", "Default (copy)", "Default"),
        (REASONING, "reasoning_preset", "DeepSeek", "Off"),
    ] {
        let said = succeeds(preset(dir.path(), "default", &kind, &[target]));

        assert_eq!(
            said,
            format!(
                "The {} preset \"{target}\" is now the Settings default.\n",
                kind.name
            )
        );
        assert_eq!(
            config(dir.path())[setting].as_str().unwrap(),
            stored_id(dir.path(), &kind, target)
        );
        let marked = succeeds(preset(dir.path(), "list", &kind, &[]));
        assert!(
            marked
                .lines()
                .any(|line| line.starts_with(&format!("{target}  (default"))),
            "{marked}"
        );

        succeeds(preset(dir.path(), "delete", &kind, &[target]));

        assert_eq!(
            config(dir.path())[setting].as_str().unwrap(),
            stored_id(dir.path(), &kind, fallback)
        );
    }
}

#[test]
fn default_is_refused_for_sampling_because_it_has_no_settings_default() {
    let dir = new_data_dir();

    let stderr = refused(preset(dir.path(), "default", &SAMPLING, &["Default"]));

    assert!(
        stderr.contains("sampling presets have no Settings default"),
        "{stderr}"
    );
    assert!(config(dir.path()).is_empty());
}

/// Runs `admc preset edit` with an editor that overwrites the file with `replacement`.
#[cfg(unix)]
fn edit(dir: &Path, kind: &Kind, name: &str, replacement: &str) -> Output {
    let scripts = common::temp_dir();
    let editor = common::executable_script(
        scripts.path(),
        "editor",
        r#"printf '%s' "$REPLACEMENT" > "$1""#,
    );
    admc(dir, &["preset", "edit", "--kind", kind.name, name])
        .env("EDITOR", editor)
        .env("REPLACEMENT", replacement)
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn edit_opens_the_presets_json_in_the_editor_and_saves_what_it_leaves() {
    let dir = new_data_dir();

    for kind in KINDS {
        let copy = format!("{} (copy)", kind.kept);
        succeeds(preset(dir.path(), "duplicate", &kind, &[kind.kept]));
        let scripts = common::temp_dir();
        let capture = scripts.path().join("seen.json");
        let editor = common::executable_script(scripts.path(), "editor", r#"cp "$1" "$CAPTURE""#);
        let unchanged = admc(dir.path(), &["preset", "edit", "--kind", kind.name, &copy])
            .env("EDITOR", editor)
            .env("CAPTURE", &capture)
            .output()
            .unwrap();
        assert_succeeded(&unchanged);
        let seen: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&capture).unwrap()).unwrap();
        assert_eq!(seen, shown(dir.path(), &kind, &copy), "{}", kind.name);

        let said = succeeds(edit(dir.path(), &kind, &copy, kind.edited));

        assert_eq!(
            said,
            format!("Saved the {} preset \"Edited\".\n", kind.name)
        );
        assert!(!listed_names(dir.path(), &kind).contains(&copy));
        let saved = shown(dir.path(), &kind, "Edited");
        for (field, value) in kind.edited_fields {
            let found = &saved[*field];
            assert_eq!(
                found
                    .as_str()
                    .map_or_else(|| found.to_string(), str::to_owned),
                *value,
                "{} {field}",
                kind.name
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn edit_refuses_what_the_app_refuses_and_keeps_the_stored_preset() {
    let dir = new_data_dir();

    let locked = refused(edit(
        dir.path(),
        &INSTRUCT,
        "Raw",
        r#"{"name":"Raw","input_sequence":"x"}"#,
    ));
    assert!(locked.contains("is locked"), "{locked}");
    assert_eq!(shown(dir.path(), &INSTRUCT, "Raw")["input_sequence"], "");
    let off = refused(edit(
        dir.path(),
        &REASONING,
        "Off",
        r#"{"name":"Off","prefix":"<t>","suffix":"</t>"}"#,
    ));
    assert!(off.contains("is locked"), "{off}");

    succeeds(preset(dir.path(), "duplicate", &CONTEXT, &["Default"]));
    let unbalanced = refused(edit(
        dir.path(),
        &CONTEXT,
        "Default (copy)",
        r#"{"name":"Default (copy)","story_string":"{{#if persona}}{{persona}}"}"#,
    ));
    assert!(
        unbalanced.contains("cannot be saved until its errors are fixed"),
        "{unbalanced}"
    );
    assert!(unbalanced.contains("{{/if}}"), "{unbalanced}");
    assert_ne!(
        shown(dir.path(), &CONTEXT, "Default (copy)")["story_string"],
        "{{#if persona}}{{persona}}"
    );

    for kind in KINDS {
        let copy = format!("{} (copy)", kind.kept);
        if kind.name != "context" {
            succeeds(preset(dir.path(), "duplicate", &kind, &[kind.kept]));
        }
        let mut renamed = shown(dir.path(), &kind, &copy);
        let taken = kind.kept.to_uppercase();
        renamed["name"] = taken.as_str().into();
        let clash = refused(edit(dir.path(), &kind, &copy, &renamed.to_string()));
        assert!(clash.contains(&name_in_use(&kind, &taken)), "{clash}");
        assert!(listed_names(dir.path(), &kind).contains(&copy));
    }
    let broken = refused(edit(dir.path(), &INSTRUCT, "ChatML", "not json"));
    assert!(broken.contains("Invalid"), "{broken}");
    assert_eq!(shown(dir.path(), &INSTRUCT, "ChatML")["name"], "ChatML");
}

/// The global kinds with a built-in that can be edited and deleted, and its name.
const RESTORABLE: [(Kind, &str); 3] = [
    (INSTRUCT, "ChatML"),
    (CONTEXT, "Default"),
    (REASONING, "DeepSeek"),
];

fn taken_message(name: &str) -> String {
    format!("A preset named {name} already exists; rename it first.")
}

/// Gives the preset `holder` of `kind` the name `taken` in another case than the built-in has.
fn squat(dir: &Path, kind: &Kind, holder: &str, taken: &str) {
    succeeds(preset(dir, "duplicate", kind, &[holder]));
    succeeds(preset(
        dir,
        "rename",
        kind,
        &[&format!("{holder} (copy)"), &taken.to_lowercase()],
    ));
}

#[test]
fn restore_resets_an_edited_built_in_and_refuses_one_that_is_as_bundled() {
    let dir = new_data_dir();

    for (kind, built_in) in RESTORABLE {
        let bundled = shown(dir.path(), &kind, built_in);
        let unchanged = refused(preset(dir.path(), "restore", &kind, &[built_in]));
        assert!(
            unchanged.contains("nothing to restore"),
            "{}: {unchanged}",
            kind.name
        );

        succeeds(preset(dir.path(), "rename", &kind, &[built_in, "Mine"]));
        let edited = succeeds(preset(dir.path(), "list", &kind, &[]));
        let row = edited
            .lines()
            .find(|line| line.starts_with("Mine"))
            .unwrap();
        assert!(row.contains("edited built-in"), "{}: {row}", kind.name);

        let said = succeeds(preset(dir.path(), "restore", &kind, &["Mine"]));

        assert_eq!(
            said,
            format!("Restored the {} preset \"{built_in}\".\n", kind.name),
        );
        assert_eq!(shown(dir.path(), &kind, built_in), bundled);
        assert!(!listed_names(dir.path(), &kind).contains(&"Mine".to_owned()));
    }
}

#[test]
fn restore_is_refused_while_another_preset_holds_the_built_ins_name() {
    let dir = new_data_dir();

    for (kind, built_in) in RESTORABLE {
        succeeds(preset(dir.path(), "rename", &kind, &[built_in, "Mine"]));
        squat(dir.path(), &kind, "Mine", built_in);

        let stderr = refused(preset(dir.path(), "restore", &kind, &["Mine"]));

        assert!(
            stderr.contains(&taken_message(built_in)),
            "{}: {stderr}",
            kind.name
        );
        assert!(listed_names(dir.path(), &kind).contains(&"Mine".to_owned()));
    }
}

#[test]
fn restore_deleted_stores_missing_built_ins_again_and_reports_each_clash_on_stderr() {
    let dir = new_data_dir();
    succeeds(preset(dir.path(), "delete", &INSTRUCT, &["ChatML"]));
    succeeds(preset(dir.path(), "delete", &INSTRUCT, &["Alpaca"]));
    squat(dir.path(), &INSTRUCT, "Phi", "ChatML");

    let output = preset(dir.path(), "restore", &INSTRUCT, &["--deleted"]);

    assert!(!output.status.success(), "a refusal fails the command");
    assert_eq!(
        text(&output.stdout),
        "Restored the instruct preset \"Alpaca\".\n"
    );
    let stderr = text(&output.stderr);
    assert!(stderr.contains(&taken_message("ChatML")), "{stderr}");
    let names = listed_names(dir.path(), &INSTRUCT);
    assert!(names.contains(&"Alpaca".to_owned()), "{names:?}");
    assert!(!names.contains(&"ChatML".to_owned()), "{names:?}");
    assert_eq!(
        stored_id(dir.path(), &INSTRUCT, "Alpaca"),
        "7edf93af-c01c-4e11-8684-18f7cc87ee14",
    );
}

#[test]
fn restore_deleted_with_nothing_missing_says_so() {
    let dir = new_data_dir();

    for (kind, _) in RESTORABLE {
        let said = succeeds(preset(dir.path(), "restore", &kind, &["--deleted"]));

        assert_eq!(
            said,
            format!("No built-in {} presets are missing.\n", kind.name)
        );
    }
}

#[test]
fn restore_is_refused_for_sampling_and_needs_a_name_or_deleted() {
    let dir = new_data_dir();

    for rest in [vec!["Default"], vec!["--deleted"]] {
        let stderr = refused(preset(dir.path(), "restore", &SAMPLING, &rest));
        assert!(
            stderr.contains("instruct, context and reasoning"),
            "{rest:?}: {stderr}"
        );
    }
    for rest in [vec![], vec!["ChatML", "--deleted"]] {
        let output = preset(dir.path(), "restore", &INSTRUCT, &rest);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{rest:?}: {}",
            text(&output.stderr)
        );
    }
    let unknown = refused(preset(dir.path(), "restore", &INSTRUCT, &["Nope"]));
    assert!(unknown.contains("Valid names:"), "{unknown}");
}

#[test]
fn only_the_commands_that_write_are_refused_while_another_writer_holds_the_data_directory() {
    let dir = new_data_dir();
    let _held = WriterLock::acquire(dir.path()).unwrap();

    let exported = dir.path().join("chatml.json");
    let exported_arg = exported.to_str().unwrap().to_owned();
    for (command, rest) in [
        ("list", vec![]),
        ("show", vec!["ChatML"]),
        ("export", vec!["ChatML", exported_arg.as_str()]),
    ] {
        let listed = succeeds(preset(dir.path(), command, &INSTRUCT, &rest));
        assert!(listed.contains("ChatML"), "{command}: {listed}");
    }
    assert!(exported.is_file(), "export wrote its file under the lock");
    for (command, rest) in [
        ("import", vec![exported_arg.as_str()]),
        ("rename", vec!["ChatML", "x"]),
        ("duplicate", vec!["ChatML"]),
        ("delete", vec!["ChatML"]),
        ("edit", vec!["ChatML"]),
        ("default", vec!["ChatML"]),
        ("restore", vec!["ChatML"]),
        ("restore", vec!["--deleted"]),
    ] {
        let output = preset(dir.path(), command, &INSTRUCT, &rest);

        assert_eq!(
            output.status.code(),
            Some(4),
            "{command}: {}",
            text(&output.stderr)
        );
    }
}

fn schema_version(db_path: &Path) -> i64 {
    rusqlite::Connection::open(db_path)
        .unwrap()
        .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn list_and_show_refuse_a_database_not_upgraded_yet_and_leave_it_as_it_is() {
    let dir = new_data_dir();
    let db_path = dir.path().join("data.db");
    rewind_schema(&rusqlite::Connection::open(&db_path).unwrap(), 22).unwrap();

    for output in [
        preset(dir.path(), "list", &INSTRUCT, &[]),
        preset(dir.path(), "show", &INSTRUCT, &["ChatML"]),
    ] {
        let stderr = text(&output.stderr);
        assert_eq!(output.status.code(), Some(5), "{stderr}");
        assert!(
            stderr.contains("run any writing admc command or open the desktop app"),
            "{stderr}"
        );
    }
    assert_eq!(schema_version(&db_path), 22);
}

#[test]
fn list_in_a_missing_directory_fails_without_creating_it() {
    let dir = common::temp_dir();
    let missing = dir.path().join("absent");

    let output = preset(&missing, "list", &INSTRUCT, &[]);

    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    assert!(!missing.exists());
}

#[test]
fn list_creates_no_database_where_there_is_none() {
    let dir = common::temp_dir();

    let output = preset(dir.path(), "list", &INSTRUCT, &[]);

    assert!(!output.status.success());
    assert!(!dir.path().join("data.db").exists());
}

#[cfg(unix)]
#[test]
fn edit_refuses_a_locked_preset_without_opening_the_editor() {
    let dir = new_data_dir();

    for (kind, locked) in [(INSTRUCT, "Raw"), (REASONING, "Off")] {
        let scripts = common::temp_dir();
        let opened = scripts.path().join("opened");
        let editor = common::executable_script(scripts.path(), "editor", r#"touch "$OPENED""#);

        let output = admc(dir.path(), &["preset", "edit", "--kind", kind.name, locked])
            .env("EDITOR", editor)
            .env("OPENED", &opened)
            .output()
            .unwrap();

        let stderr = refused(output);
        assert!(stderr.contains("is locked"), "{}: {stderr}", kind.name);
        assert!(!opened.exists(), "{} opened the editor", kind.name);
    }
}

#[test]
fn forget_dismissals_clears_every_dismissed_template_and_says_how_many() {
    let dir = common::temp_dir();
    let db = set_up_plaintext(dir.path()).unwrap().database;
    db.record_template_dismissal("first").unwrap();
    db.record_template_dismissal("second").unwrap();
    drop(db);

    let output = admc(dir.path(), &["preset", "forget-dismissals"])
        .output()
        .unwrap();

    assert_succeeded(&output);
    assert_eq!(
        text(&output.stdout),
        "Forgot 2 dismissed template suggestions.\n"
    );
    let db = Database::open(&dir.path().join("data.db"), None).unwrap();
    assert_eq!(db.count_dismissed_templates().unwrap(), 0);

    let again = admc(dir.path(), &["preset", "forget-dismissals"])
        .output()
        .unwrap();

    assert_succeeded(&again);
    assert_eq!(
        text(&again.stdout),
        "Forgot 0 dismissed template suggestions.\n"
    );

    db.record_template_dismissal("third").unwrap();
    drop(db);
    let one = admc(dir.path(), &["preset", "forget-dismissals"])
        .output()
        .unwrap();

    assert_succeeded(&one);
    assert_eq!(
        text(&one.stdout),
        "Forgot 1 dismissed template suggestion.\n"
    );
}

#[tokio::test]
async fn a_message_never_suggests_an_instruct_preset_for_the_server_template() {
    let dir = common::temp_dir();
    drop(set_up_plaintext(dir.path()).unwrap());
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/props"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "chat_template": CHATML_TEMPLATE,
            "default_generation_settings": { "n_ctx": 4096 },
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "data: {\"choices\":[{\"text\":\"reply-marker\"}]}\n\ndata: [DONE]\n\n",
        ))
        .mount(&server)
        .await;
    let command = admc(dir.path(), &["--api-url", &server.uri(), "-m", "hello"]);

    let output = tokio::task::spawn_blocking(move || {
        let mut command = command;
        command.output()
    })
    .await
    .unwrap()
    .unwrap();

    assert_succeeded(&output);
    let printed = format!("{}{}", text(&output.stdout), text(&output.stderr));
    assert!(printed.contains("reply-marker"), "{printed}");
    for hint in ["ChatML", "template", "instruct preset"] {
        assert!(!printed.contains(hint), "{hint} in {printed}");
    }
}

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// The fixture file a kind imports and the name it holds.
fn importable(kind: &Kind) -> (std::path::PathBuf, &'static str) {
    match kind.name {
        "instruct" => (fixture("preset-instruct.json"), "Fixture ChatML"),
        "context" => (fixture("preset-context.json"), "Fixture Story"),
        "reasoning" => (fixture("preset-reasoning.json"), "Fixture Think"),
        _ => (fixture("preset-sampling.json"), "Fixture Creative"),
    }
}

#[test]
fn export_writes_the_shown_json_to_the_path_for_every_kind() {
    let dir = new_data_dir();
    let out = common::temp_dir();

    for kind in KINDS {
        let file = out.path().join(format!("{}.json", kind.name));

        let said = succeeds(preset(
            dir.path(),
            "export",
            &kind,
            &[kind.kept, file.to_str().unwrap()],
        ));

        assert_eq!(
            said,
            format!(
                "Exported the {} preset \"{}\" to {}.\n",
                kind.name,
                kind.kept,
                file.display()
            )
        );
        let bytes = std::fs::read(&file).unwrap();
        let printed = succeeds(preset(dir.path(), "show", &kind, &[kind.kept]));
        assert_eq!(bytes, printed.as_bytes(), "{}", kind.name);
        let written: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(written["name"], kind.kept);
    }
}

#[test]
fn a_sampling_export_is_a_flat_object_of_its_name_and_seven_parameters() {
    let dir = new_data_dir();
    let file = dir.path().join("sampling.json");

    succeeds(preset(
        dir.path(),
        "export",
        &SAMPLING,
        &["Default", file.to_str().unwrap()],
    ));

    let written: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let keys: Vec<&str> = written.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "name",
            "temperature",
            "top_k",
            "top_p",
            "min_p",
            "repeat_last_n",
            "repeat_penalty",
            "max_tokens"
        ]
    );
}

#[test]
fn export_into_a_missing_folder_fails_naming_the_path_and_leaves_the_library_alone() {
    let dir = new_data_dir();
    let file = dir.path().join("missing").join("out.json");

    let stderr = refused(preset(
        dir.path(),
        "export",
        &INSTRUCT,
        &["ChatML", file.to_str().unwrap()],
    ));

    assert!(stderr.contains("out.json"), "{stderr}");
    assert!(!file.exists());
    assert!(listed_names(dir.path(), &INSTRUCT).contains(&"ChatML".to_owned()));
}

#[test]
fn import_stores_the_file_as_a_new_preset_of_the_forced_kind() {
    let dir = new_data_dir();

    for kind in KINDS {
        let (file, name) = importable(&kind);

        let said = succeeds(preset(
            dir.path(),
            "import",
            &kind,
            &[file.to_str().unwrap()],
        ));

        assert_eq!(
            said,
            format!("Imported the {} preset \"{name}\".\n", kind.name)
        );
        assert!(listed_names(dir.path(), &kind).contains(&name.to_owned()));
    }
}

#[test]
fn a_preset_import_whose_name_is_taken_fails_and_keeps_the_stored_preset() {
    let dir = new_data_dir();

    for kind in KINDS {
        let (file, name) = importable(&kind);
        succeeds(preset(
            dir.path(),
            "import",
            &kind,
            &[file.to_str().unwrap()],
        ));
        let before = shown(dir.path(), &kind, name);

        let stderr = refused(preset(
            dir.path(),
            "import",
            &kind,
            &[file.to_str().unwrap()],
        ));

        assert!(
            stderr.contains(&format!("preset named \"{name}\" already exists")),
            "{}: {stderr}",
            kind.name
        );
        assert_eq!(shown(dir.path(), &kind, name), before, "{}", kind.name);
    }
}

#[test]
fn import_forces_the_kind_instead_of_detecting_it() {
    let dir = new_data_dir();
    let (sampling_file, _) = importable(&SAMPLING);

    let said = succeeds(preset(
        dir.path(),
        "import",
        &REASONING,
        &[sampling_file.to_str().unwrap()],
    ));

    assert_eq!(
        said,
        "Imported the reasoning preset \"Fixture Creative\".\n"
    );
    assert!(listed_names(dir.path(), &REASONING).contains(&"Fixture Creative".to_owned()));
    assert_eq!(listed_names(dir.path(), &SAMPLING), ["Default"]);
}

#[test]
fn an_exported_preset_imports_again_under_a_new_identity() {
    let dir = new_data_dir();
    let out = common::temp_dir();

    for (kind, built_in) in RESTORABLE {
        let file = out.path().join(format!("{}.json", kind.name));
        let before = stored_id(dir.path(), &kind, built_in);
        succeeds(preset(
            dir.path(),
            "export",
            &kind,
            &[built_in, file.to_str().unwrap()],
        ));
        succeeds(preset(dir.path(), "rename", &kind, &[built_in, "Moved"]));

        succeeds(preset(
            dir.path(),
            "import",
            &kind,
            &[file.to_str().unwrap()],
        ));

        let after = stored_id(dir.path(), &kind, built_in);
        assert_ne!(before, after, "{}", kind.name);
        let mut again = shown(dir.path(), &kind, built_in);
        let mut original = shown(dir.path(), &kind, "Moved");
        again["name"] = serde_json::Value::Null;
        original["name"] = serde_json::Value::Null;
        assert_eq!(again, original, "{}", kind.name);
    }
}

#[test]
fn the_upgrade_makes_names_unique_ignoring_case_and_logs_each_rename() {
    let dir = new_data_dir();
    let db_path = dir.path().join("data.db");
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    rewind_schema(&connection, 22).unwrap();
    let chatml = adamantine_core::preset::builtin_instruct_presets()
        .into_iter()
        .find(|built_in| built_in.preset.name == "ChatML")
        .unwrap()
        .id;
    for name in ["chatml", "  Padded  ", " "] {
        let id = Uuid::new_v4();
        connection
            .execute_batch(&format!(
                "CREATE TEMP TABLE copy AS SELECT * FROM instruct_presets WHERE id = '{chatml}';
                 UPDATE temp.copy SET id = '{id}', name = '{name}';
                 INSERT INTO instruct_presets SELECT * FROM temp.copy;
                 DROP TABLE temp.copy;"
            ))
            .unwrap();
    }
    drop(connection);
    let log = dir.path().join("debug.log");

    let output = admc(dir.path(), &["--debug"])
        .arg(&log)
        .args(["preset", "duplicate", "--kind", "instruct", "Alpaca"])
        .output()
        .unwrap();

    assert_succeeded(&output);
    let names = listed_names(dir.path(), &INSTRUCT);
    for expected in ["ChatML", "chatml (2)", "Padded", "Unnamed"] {
        assert!(names.contains(&expected.to_owned()), "{names:?}");
    }
    let renamed: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|line| line.contains("preset_migration.renamed"))
        .map(str::to_owned)
        .collect();
    assert_eq!(renamed.len(), 3, "{renamed:?}");
    assert!(
        renamed.iter().any(|line| line.contains("WARN")
            && line.contains("kind=instruct")
            && line.contains("old_name=chatml")
            && line.contains("new_name=\"chatml (2)\"")),
        "{renamed:?}"
    );
}
