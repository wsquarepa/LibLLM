use crate::common;

use std::process::Command;

use adamantine_storage::db::Database;
use common::client_bin;

#[test]
fn import_persona_from_txt() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let txt_path = dir.path().join("alice.txt");
    std::fs::write(&txt_path, "A curious explorer.").expect("write txt");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "import",
            "--type",
            "persona",
            txt_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    let persona = db
        .load_persona(&common::persona_named(&db, "alice"))
        .expect("load alice");
    assert_eq!(persona.name, "alice");
    assert_eq!(persona.persona, "A curious explorer.");
}

#[test]
fn import_character_from_json() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let json_path = dir.path().join("testchar.json");
    std::fs::write(
        &json_path,
        r#"{
  "name": "TestChar",
  "description": "A test character for integration testing.",
  "personality": "Reliable",
  "scenario": "",
  "first_mes": "",
  "mes_example": ""
}"#,
    )
    .expect("write json");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "import",
            json_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    let card = db
        .load_character(&common::character_named(&db, "testchar"))
        .expect("load testchar");
    assert_eq!(card.name, "TestChar");
    assert_eq!(
        db.load_character_picture(&common::character_named(&db, "testchar"))
            .unwrap(),
        None
    );
    assert_eq!(card.about(), None);
}

#[test]
fn import_character_from_png_keeps_the_original_picture_and_about_text() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let png_path = dir.path().join("ada.png");
    let original = include_bytes!("../fixtures/ada-card.png");
    std::fs::write(&png_path, original).unwrap();

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .arg(&png_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&data_dir.join("data.db"), None).unwrap();
    assert_eq!(
        db.load_character_picture(&common::character_named(&db, "ada"))
            .unwrap()
            .as_deref(),
        Some(original.as_slice())
    );
    let card = db
        .load_character(&common::character_named(&db, "ada"))
        .unwrap();
    assert_eq!(card.about(), Some("About Ada"));
    assert_eq!(card.description, "Definition for the model");
}

#[test]
fn import_worldbook_from_json() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    // File stem "TestBook" becomes the fallback worldbook name when no "name" field is
    // present. The "entries" field is the World book signature.
    let json_path = dir.path().join("TestBook.json");
    std::fs::write(
        &json_path,
        r#"{
  "entries": {
    "0": {
      "key": ["lore"],
      "content": "Some lore entry.",
      "disable": false
    }
  }
}"#,
    )
    .expect("write json");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "import",
            json_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    let worldbooks = db.list_worldbooks().expect("list worldbooks");
    assert_eq!(worldbooks.len(), 1);
    assert_eq!(worldbooks[0].name, "TestBook");
}

#[test]
fn import_prompt_from_txt() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let txt_path = dir.path().join("myprompt.txt");
    std::fs::write(&txt_path, "You are a concise technical writer.").expect("write txt");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "import",
            "--type",
            "prompt",
            txt_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    assert_eq!(
        prompt_contents(&db),
        [
            ("Assistant".to_owned(), String::new()),
            ("Roleplay".to_owned(), String::new()),
            (
                "myprompt".to_owned(),
                "You are a concise technical writer.".to_owned()
            ),
        ]
    );
}

/// Every stored system prompt as `(name, content)`, in list order.
#[expect(clippy::expect_used, reason = "the imported database must be listable")]
fn prompt_contents(db: &Database) -> Vec<(String, String)> {
    db.list_system_prompts()
        .expect("list prompts")
        .into_iter()
        .map(|prompt| (prompt.name, prompt.content))
        .collect()
}

#[test]
fn import_fails_only_the_prompt_whose_name_is_taken_ignoring_case() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    std::fs::create_dir_all(&first).expect("create first");
    std::fs::create_dir_all(&second).expect("create second");
    let muse = first.join("Muse.txt");
    let taken = second.join("MUSE.txt");
    let built_in = first.join("assistant.txt");
    let other = first.join("Zeal.txt");
    std::fs::write(&muse, "Be poetic.").expect("write");
    std::fs::write(&taken, "Be loud.").expect("write");
    std::fs::write(&built_in, "Be helpful.").expect("write");
    std::fs::write(&other, "Be keen.").expect("write");

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .args(["--type", "prompt"])
        .args([&muse, &taken, &built_in, &other])
        .output()
        .expect("spawn client");

    assert!(!output.status.success(), "expected non-zero exit");
    let stderr = String::from_utf8_lossy(&output.stderr);
    for name in ["Muse", "Assistant"] {
        assert!(
            stderr.contains(&format!("a System prompt named \"{name}\" already exists")),
            "stderr: {stderr}"
        );
    }
    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    assert_eq!(
        prompt_contents(&db),
        [
            ("Assistant".to_owned(), String::new()),
            ("Roleplay".to_owned(), String::new()),
            ("Muse".to_owned(), "Be poetic.".to_owned()),
            ("Zeal".to_owned(), "Be keen.".to_owned()),
        ]
    );
}

#[test]
fn import_system_prompt_alias_names_by_trimmed_stem_and_fails_a_taken_name() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let txt_path = dir.path().join(" Muse .txt");
    std::fs::write(&txt_path, "Be poetic.").expect("write txt");
    let import = || {
        Command::new(client_bin())
            .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
            .args(["--type", "system-prompt"])
            .arg(&txt_path)
            .output()
            .expect("spawn client")
    };

    assert!(import().status.success(), "the first import succeeds");
    let again = import();

    assert!(!again.status.success(), "a taken name fails the file");
    let stderr = String::from_utf8_lossy(&again.stderr);
    assert!(
        stderr.contains("a System prompt named \"Muse\" already exists"),
        "stderr: {stderr}"
    );
    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    assert_eq!(
        prompt_contents(&db),
        [
            ("Assistant".to_owned(), String::new()),
            ("Roleplay".to_owned(), String::new()),
            ("Muse".to_owned(), "Be poetic.".to_owned()),
        ]
    );
}

#[test]
fn import_batch_two_json_files() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");

    let char_path = dir.path().join("batchchar.json");
    std::fs::write(
        &char_path,
        r#"{
  "name": "BatchChar",
  "description": "A batch-imported character.",
  "personality": "",
  "scenario": "",
  "first_mes": "",
  "mes_example": ""
}"#,
    )
    .expect("write char json");

    // The "entries" field is the World book signature.
    let book_path = dir.path().join("batchbook.json");
    std::fs::write(
        &book_path,
        r#"{
  "entries": {
    "0": {
      "key": ["batch"],
      "content": "Batch worldbook entry.",
      "disable": false
    }
  }
}"#,
    )
    .expect("write book json");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "import",
            char_path.to_str().unwrap(),
            book_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    let card = db
        .load_character(&common::character_named(&db, "batchchar"))
        .expect("load batchchar");
    assert_eq!(card.name, "BatchChar");

    let worldbooks = db.list_worldbooks().expect("list worldbooks");
    assert_eq!(worldbooks.len(), 1);
}

#[test]
fn import_rejects_unknown_type() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let txt_path = dir.path().join("file.txt");
    std::fs::write(&txt_path, "content").expect("write txt");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "import",
            "--type",
            "bogus",
            txt_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");
    assert!(
        !output.status.success(),
        "expected non-zero exit for unknown --type"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("bogus") || stderr.contains("unknown") || stderr.contains("Unknown"),
        "expected error mentioning 'bogus' or 'unknown', got: {stderr}"
    );
}

#[test]
fn import_rejects_txt_without_type() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let txt_path = dir.path().join("mystery.txt");
    std::fs::write(&txt_path, "mystery content").expect("write txt");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "import",
            txt_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");
    assert!(
        !output.status.success(),
        "expected non-zero exit for .txt without --type"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ambiguous") || stderr.contains("--type") || stderr.contains("type"),
        "expected error about missing type, got: {stderr}"
    );
}

#[test]
fn import_rejects_an_oversized_txt_file_for_each_txt_type() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let txt_path = dir.path().join("huge.txt");

    let over_limit: u64 = 10 * 1024 * 1024 + 1;
    {
        use std::io::Write as _;
        let mut f = std::fs::File::create(&txt_path).expect("create huge file");
        let chunk = vec![b'x'; 64 * 1024];
        let mut written: u64 = 0;
        while written < over_limit {
            let n = chunk.len().min((over_limit - written) as usize);
            f.write_all(&chunk[..n]).expect("write chunk");
            written += n as u64;
        }
    }

    for kind in ["persona", "prompt", "system-prompt"] {
        let output = Command::new(client_bin())
            .args([
                "-d",
                data_dir.to_str().unwrap(),
                "--no-encrypt",
                "import",
                "--type",
                kind,
                txt_path.to_str().unwrap(),
            ])
            .output()
            .expect("spawn client");
        assert!(
            !output.status.success(),
            "expected non-zero exit for oversized file"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("too large") || stderr.contains("limit"),
            "expected size-limit error, got: {stderr}"
        );
    }
}

#[test]
fn import_names_a_txt_item_by_its_trimmed_stem_verbatim() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let txt_path = dir.path().join("  Dr. Who? (v2)  .txt");
    std::fs::write(&txt_path, "A time traveller.").expect("write txt");

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .args(["--type", "persona"])
        .arg(&txt_path)
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    let persona = db
        .load_persona(&common::persona_named(&db, "Dr. Who? (v2)"))
        .expect("load dr-who-v2");
    assert_eq!(persona.name, "Dr. Who? (v2)");
}

#[test]
fn import_reads_a_png_with_both_chunks_from_ccv3() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let png_path = dir.path().join("ada.png");
    let original = include_bytes!("../fixtures/ada-card-v3.png");
    std::fs::write(&png_path, original).unwrap();

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .arg(&png_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&data_dir.join("data.db"), None).unwrap();
    assert_eq!(db.list_characters().unwrap().len(), 1);
    let id = common::character_named(&db, "Ada V3");
    let card = db.load_character(&id).unwrap();
    assert_eq!(card.description, "Definition from ccv3");
    assert_eq!(card.about(), Some("About Ada V3"));
    assert_eq!(
        db.load_character_picture(&id).unwrap().as_deref(),
        Some(original.as_slice())
    );
}

#[test]
fn import_names_a_persona_by_a_non_ascii_stem_verbatim() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let txt_path = dir.path().join("  Zoë – 日本語  .txt");
    std::fs::write(&txt_path, "A traveller.").unwrap();

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .args(["--type", "persona"])
        .arg(&txt_path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&data_dir.join("data.db"), None).unwrap();
    let persona = db
        .load_persona(&common::persona_named(&db, "Zoë – 日本語"))
        .unwrap();
    assert_eq!(persona.name, "Zoë – 日本語");
}

#[test]
fn import_rejects_a_persona_whose_stem_is_empty() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let txt_path = dir.path().join("   .txt");
    std::fs::write(&txt_path, "Nameless.").unwrap();

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .args(["--type", "persona"])
        .arg(&txt_path)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("the Persona name is empty"), "{stderr}");
}

#[test]
fn import_does_not_take_a_named_json_object_without_a_card_signature_for_a_card() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let json_path = dir.path().join("greet.json");
    std::fs::write(
        &json_path,
        r#"{"name": "greet", "kind": "text", "body": "Hi"}"#,
    )
    .expect("write json");

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .arg(&json_path)
        .output()
        .expect("spawn client");

    assert!(!output.status.success(), "expected non-zero exit");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--type"), "stderr: {stderr}");
    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    assert!(db.list_characters().expect("list").is_empty());
}

#[test]
fn import_does_not_detect_a_theme_set_since_admc_does_not_import_themes() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let json_path = dir.path().join("ocean.json");
    std::fs::write(
        &json_path,
        r#"{"name": "Shared", "themes": [{"name": "Ocean", "mode": "dark"}]}"#,
    )
    .expect("write json");

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .arg(&json_path)
        .output()
        .expect("spawn client");

    assert!(!output.status.success(), "expected non-zero exit");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "could not detect the content type. Use --type with one of: character, worldbook"
        ),
        "stderr: {stderr}"
    );
    assert!(
        !data_dir.join("themes").exists(),
        "no theme file is written"
    );
    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    assert!(db.list_characters().expect("list").is_empty());
}

#[test]
fn import_fails_only_the_item_whose_name_is_taken() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let first = dir.path().join("first.json");
    let taken = dir.path().join("taken.json");
    let other = dir.path().join("other.json");
    std::fs::write(&first, r#"{"name": "Ada", "description": "first"}"#).expect("write");
    std::fs::write(&taken, r#"{"name": "ADA", "description": "second"}"#).expect("write");
    std::fs::write(&other, r#"{"name": "Bob", "description": "other"}"#).expect("write");

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .args([&first, &taken, &other])
        .output()
        .expect("spawn client");

    assert!(!output.status.success(), "expected non-zero exit");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("taken.json: a Character card named \"Ada\" already exists"),
        "stderr: {stderr}"
    );
    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    assert_eq!(
        db.load_character(&common::character_named(&db, "ada"))
            .expect("ada")
            .description,
        "first"
    );
    assert_eq!(
        db.load_character(&common::character_named(&db, "bob"))
            .expect("bob")
            .name,
        "Bob"
    );
}

#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test helper: a failed setup step should panic at its call site"
)]
fn admc_import(
    data_dir: &std::path::Path,
    args: &[&str],
    file: &std::path::Path,
) -> std::process::Output {
    Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .args(args)
        .arg(file)
        .output()
        .expect("spawn client")
}

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper: a failed read should panic at its call site"
)]
fn preset_names<T: adamantine_storage::db::PresetRow>(db: &Database) -> Vec<String> {
    db.list_presets::<T>()
        .unwrap()
        .into_iter()
        .map(|row| row.preset.row_name().to_owned())
        .collect()
}

#[test]
fn import_says_what_it_leaves_out_of_a_file() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let files = [
        (
            "lore.json",
            r#"{"name": "Lore", "entries": {
                "0": {"key": ["a"], "content": "kept"},
                "1": {"key": ["b"], "content": "off", "disable": true},
                "2": {"key": ["c"], "content": "off", "disable": true}}}"#,
            Some("  2 disabled entries left out"),
        ),
        (
            "card.json",
            r#"{"spec": "chara_card_v2", "data": {"name": "Ada", "creator": "Me"}}"#,
            Some("  creator left out"),
        ),
        (
            "plain.json",
            r#"{"spec": "chara_card_v2", "data": {"name": "Bob"}}"#,
            None,
        ),
    ];

    for (name, contents, note) in files {
        let file = dir.path().join(name);
        std::fs::write(&file, contents).expect("write file");
        let output = admc_import(&data_dir, &[], &file);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        let mut lines = stderr
            .lines()
            .skip_while(|line| !line.starts_with("Imported "));
        assert!(
            lines.next().is_some_and(|line| line.ends_with(')')),
            "the id ends its line: {stderr}"
        );
        assert_eq!(lines.next(), note, "{name}: {stderr}");
    }
}

#[test]
fn import_detects_each_preset_kind_by_its_keys() {
    use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");

    for file in [
        "preset-instruct.json",
        "preset-context.json",
        "preset-reasoning.json",
        "preset-sampling.json",
    ] {
        let output = admc_import(&data_dir, &[], &fixture(file));
        assert!(
            output.status.success(),
            "{file}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let db = Database::open(&data_dir.join("data.db"), None).unwrap();
    assert!(preset_names::<InstructPreset>(&db).contains(&"Fixture ChatML".to_owned()));
    assert!(preset_names::<ContextPreset>(&db).contains(&"Fixture Story".to_owned()));
    assert!(preset_names::<ReasoningPreset>(&db).contains(&"Fixture Think".to_owned()));
    assert!(
        db.list_sampling_presets()
            .unwrap()
            .iter()
            .any(|preset| preset.name == "Fixture Creative")
    );
    assert!(db.list_characters().unwrap().is_empty());
}

#[test]
fn import_type_forces_a_preset_kind_over_detection() {
    use adamantine_core::preset::ReasoningPreset;
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");

    let output = admc_import(
        &data_dir,
        &["--type", "reasoning"],
        &fixture("preset-sampling.json"),
    );

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let db = Database::open(&data_dir.join("data.db"), None).unwrap();
    assert!(preset_names::<ReasoningPreset>(&db).contains(&"Fixture Creative".to_owned()));
    assert!(
        !db.list_sampling_presets()
            .unwrap()
            .iter()
            .any(|preset| preset.name == "Fixture Creative")
    );
}

#[test]
fn import_type_accepts_each_preset_kind() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let nameless = dir.path().join("Plain.json");
    std::fs::write(&nameless, "{}").unwrap();

    for kind in ["instruct", "context", "reasoning", "sampling"] {
        let output = admc_import(&data_dir, &["--type", kind], &nameless);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{kind}: {stderr}");
        assert!(stderr.contains("Plain"), "{kind}: {stderr}");
    }
}

#[test]
fn import_expands_a_master_export_into_each_contained_item() {
    use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");

    let output = admc_import(&data_dir, &[], &fixture("preset-master-export.json"));

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    for expected in [
        "Master ChatML",
        "Master Story",
        "Master Prompt",
        "Master Think",
    ] {
        assert!(stderr.contains(expected), "{expected}: {stderr}");
    }
    let db = Database::open(&data_dir.join("data.db"), None).unwrap();
    assert!(preset_names::<InstructPreset>(&db).contains(&"Master ChatML".to_owned()));
    assert!(preset_names::<ContextPreset>(&db).contains(&"Master Story".to_owned()));
    assert!(preset_names::<ReasoningPreset>(&db).contains(&"Master Think".to_owned()));
    assert_eq!(prompt_contents(&db).last().unwrap().0, "Master Prompt");
}

#[test]
fn a_master_export_imported_twice_fails_every_item_whose_name_is_taken() {
    use adamantine_core::preset::InstructPreset;
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let master = fixture("preset-master-export.json");
    assert!(admc_import(&data_dir, &[], &master).status.success());

    let again = admc_import(&data_dir, &[], &master);

    assert!(!again.status.success());
    let stderr = String::from_utf8_lossy(&again.stderr);
    for taken in [
        "an Instruct preset named \"Master ChatML\" already exists",
        "a Context preset named \"Master Story\" already exists",
        "a Reasoning preset named \"Master Think\" already exists",
        "a System prompt named \"Master Prompt\" already exists",
    ] {
        assert!(stderr.contains(taken), "{taken}: {stderr}");
    }
    let db = Database::open(&data_dir.join("data.db"), None).unwrap();
    assert_eq!(
        preset_names::<InstructPreset>(&db)
            .iter()
            .filter(|name| name.as_str() == "Master ChatML")
            .count(),
        1
    );
}

#[test]
fn a_json_file_with_no_signature_offers_the_preset_types() {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let unknown = dir.path().join("unknown.json");
    std::fs::write(&unknown, r#"{"kind": "text"}"#).unwrap();

    let output = admc_import(&data_dir, &[], &unknown);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "Use --type with one of: character, worldbook, instruct, context, reasoning, sampling"
        ),
        "{stderr}"
    );
}

const MACRO_FILE: &str = r#"{"kind": "macro", "name": "greet", "template": "Hello {{1}}"}"#;

#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test helper: a failed setup step should panic at once"
)]
fn import_macro_file(
    contents: &str,
    type_args: &[&str],
) -> (tempfile::TempDir, std::process::Output, Database) {
    let dir = common::temp_dir();
    let data_dir = dir.path().join("data");
    let path = dir.path().join("greet.json");
    std::fs::write(&path, contents).expect("write json");
    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "import"])
        .args(type_args)
        .arg(&path)
        .output()
        .expect("spawn client");
    let db = Database::open(&data_dir.join("data.db"), None).expect("open db");
    (dir, output, db)
}

#[test]
fn import_takes_a_macro_file_for_a_macro_not_a_card_without_type() {
    let (_dir, output, db) = import_macro_file(MACRO_FILE, &[]);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Imported macro: \"greet\""),
        "stderr: {stderr}"
    );
    let stored = db.list_macros().expect("list macros");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].name, "greet");
    assert_eq!(stored[0].template, "Hello {{1}}");
    assert!(db.list_characters().expect("list").is_empty());
}

#[test]
fn import_takes_a_macro_file_with_type_macro() {
    let (_dir, output, db) = import_macro_file(MACRO_FILE, &["--type", "macro"]);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(db.list_macros().expect("list macros").len(), 1);
}

#[test]
fn import_refuses_a_macro_with_a_bad_name_or_template_with_the_reason() {
    let cases = [
        (
            r#"{"kind": "macro", "name": "two words", "template": "t"}"#,
            "whitespace",
        ),
        (
            r#"{"kind": "macro", "name": "ok", "template": "{{0}}"}"#,
            "start at 1",
        ),
        (r#"{"kind": "macro", "name": "ok"}"#, "template"),
    ];

    for (contents, reason) in cases {
        let (_dir, output, db) = import_macro_file(contents, &[]);

        assert!(!output.status.success(), "{contents}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(reason), "{contents}: stderr: {stderr}");
        assert!(db.list_macros().expect("list macros").is_empty());
        assert!(db.list_characters().expect("list").is_empty());
    }
}

#[test]
fn import_refuses_a_macro_file_over_a_mebibyte_with_and_without_type() {
    let template = "x".repeat(1024 * 1024);
    let contents = format!(r#"{{"kind": "macro", "name": "big", "template": "{template}"}}"#);

    for type_args in [&[][..], &["--type", "macro"]] {
        let (_dir, output, db) = import_macro_file(&contents, type_args);

        assert!(!output.status.success(), "{type_args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("too large to import; the limit is 1.0 MB"),
            "{type_args:?}: stderr: {stderr}"
        );
        assert!(db.list_macros().expect("list macros").is_empty());
    }
}
