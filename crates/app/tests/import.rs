#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::{Path, PathBuf};

use adamantine_app::backup_points::list_backup_points;
use adamantine_app::characters::character_picture;
use adamantine_app::import::{
    Batch, BatchEntry, CollisionChoice, CommitError, CommitRow, ImportError, ImportItem,
    ImportKind, ImportSurface, ItemResult, Resolution, StoredItem, StoredNames, Taken, commit,
    find_by_name, import_without_overwrite, insert, list_names, read_file, replace, session_count,
};
use adamantine_app::preset_store;
use adamantine_app::sampling_presets;
use adamantine_app::sessions_store::{NewChat, create_chat, create_session_with, open_session};
use adamantine_app::theme_store::ThemeStore;
use adamantine_core::character::CharacterId;
use adamantine_core::config::BackupConfig;
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::persona::PersonaId;
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::session::{Session, generate_session_id};
use adamantine_core::system_prompt::{ROLEPLAY_SYSTEM_PROMPT_ID, SystemPrompt};
use adamantine_core::text::error_chain;
use adamantine_storage::db::Database;
use tempfile::TempDir;
use uuid::Uuid;

fn write(dir: &TempDir, file_name: &str, contents: &[u8]) -> PathBuf {
    let path = dir.path().join(file_name);
    std::fs::write(&path, contents).unwrap();
    path
}

fn detected_kind(path: &Path) -> Result<ImportKind, ImportError> {
    read_file(path, None, ImportSurface::DesktopApp).map(|parsed| parsed.kind().unwrap())
}

#[test]
fn a_named_json_object_without_a_card_signature_is_not_a_character_card() {
    let dir = tempfile::tempdir().unwrap();
    let macro_file = write(
        &dir,
        "greet.json",
        br#"{"name": "greet", "kind": "text", "body": "Hello"}"#,
    );

    let error = detected_kind(&macro_file).unwrap_err();

    assert!(
        matches!(error, ImportError::KindNotDetected { .. }),
        "{error:?}"
    );
}

#[test]
fn a_named_world_book_is_a_world_book_and_not_a_character_card() {
    let dir = tempfile::tempdir().unwrap();
    let book = write(
        &dir,
        "lore.json",
        br#"{"name": "Lore", "entries": {"0": {"key": ["k"], "content": "c"}}}"#,
    );

    assert_eq!(detected_kind(&book).unwrap(), ImportKind::WorldBook);
}

#[test]
fn detection_tries_the_world_book_signature_before_the_card_signature() {
    let dir = tempfile::tempdir().unwrap();
    let both = write(
        &dir,
        "both.json",
        br#"{"name": "Both", "description": "d", "entries": {}}"#,
    );

    assert_eq!(detected_kind(&both).unwrap(), ImportKind::WorldBook);
}

#[test]
fn a_card_is_detected_by_spec_by_a_data_object_or_by_a_v1_field() {
    let dir = tempfile::tempdir().unwrap();
    let cards = [
        ("spec.json", r#"{"spec": "chara_card_v2", "name": "Ada"}"#),
        ("data.json", r#"{"data": {"name": "Ada"}}"#),
        ("v1.json", r#"{"name": "Ada", "first_mes": "Hi"}"#),
    ];

    for (file_name, json) in cards {
        let path = write(&dir, file_name, json.as_bytes());
        assert_eq!(
            detected_kind(&path).unwrap(),
            ImportKind::CharacterCard,
            "{file_name}"
        );
    }
}

#[test]
fn a_data_field_that_is_not_an_object_is_no_card_signature() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "data.json", br#"{"name": "Ada", "data": "text"}"#);

    let error = detected_kind(&path).unwrap_err();

    assert!(
        matches!(error, ImportError::KindNotDetected { .. }),
        "{error:?}"
    );
}

#[test]
fn a_png_is_a_character_card_by_extension_and_keeps_its_bytes_as_the_picture() {
    let dir = tempfile::tempdir().unwrap();
    let original = include_bytes!("../../cli/tests/fixtures/ada-card.png");
    let path = write(&dir, "ada.png", original);

    let parsed = read_file(&path, None, ImportSurface::DesktopApp).unwrap();

    assert_eq!(parsed.kind(), Some(ImportKind::CharacterCard));
    let [ImportItem::CharacterCard { card, picture, .. }] = parsed.items() else {
        panic!("expected one card, got {:?}", parsed.items());
    };
    assert_eq!(card.name, "Ada");
    assert_eq!(picture.as_deref(), Some(original.as_slice()));
}

fn preview_of(dir: &TempDir, file_name: &str, contents: &[u8]) -> String {
    let parsed = read_file(
        &write(dir, file_name, contents),
        None,
        ImportSurface::DesktopApp,
    )
    .unwrap();
    parsed.items()[0].preview()
}

#[test]
fn a_png_cards_preview_says_it_has_a_picture() {
    let dir = tempfile::tempdir().unwrap();

    assert_eq!(
        preview_of(
            &dir,
            "ada.png",
            include_bytes!("../../cli/tests/fixtures/ada-card.png")
        ),
        "0 greetings · picture"
    );
}

#[test]
fn a_png_with_both_chunks_is_read_from_ccv3_and_reports_what_it_drops() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        &dir,
        "ada.png",
        include_bytes!("../../cli/tests/fixtures/ada-card-v3.png"),
    );

    let parsed = read_file(&path, None, ImportSurface::DesktopApp).unwrap();

    let [item] = parsed.items() else {
        panic!("expected one card, got {:?}", parsed.items());
    };
    assert_eq!(item.name(), "Ada V3");
    assert_eq!(
        item.preview(),
        "2 greetings · picture · drops: tags, creator"
    );
}

#[test]
fn a_txt_file_needs_its_kind_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "notes.txt", b"text");

    let error = detected_kind(&path).unwrap_err();

    let ImportError::KindNotDetected { candidates, .. } = error else {
        panic!("expected KindNotDetected, got {error:?}");
    };
    assert_eq!(candidates, [ImportKind::Persona, ImportKind::SystemPrompt]);
}

#[test]
fn a_missing_file_says_it_is_missing_whatever_its_extension() {
    let dir = tempfile::tempdir().unwrap();

    for name in ["gone.txt", "gone.json", "gone"] {
        let error = read_file(&dir.path().join(name), None, ImportSurface::DesktopApp).unwrap_err();

        assert!(
            matches!(error, ImportError::NotFound { .. }),
            "{name}: {error:?}"
        );
    }
}

#[test]
fn a_folder_says_it_is_not_a_file_whatever_its_name() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["folder", "folder.json"] {
        let folder = dir.path().join(name);
        std::fs::create_dir(&folder).unwrap();

        let error = read_file(&folder, None, ImportSurface::DesktopApp).unwrap_err();

        assert!(
            matches!(error, ImportError::NotRegularFile { .. }),
            "{name}: {error:?}"
        );
    }
}

#[test]
fn a_forced_kind_skips_the_signature_check() {
    let dir = tempfile::tempdir().unwrap();
    let named_object = write(&dir, "odd.json", br#"{"name": "Odd", "kind": "text"}"#);

    let parsed = read_file(
        &named_object,
        Some(ImportKind::CharacterCard),
        ImportSurface::DesktopApp,
    )
    .unwrap();

    assert_eq!(parsed.kind(), Some(ImportKind::CharacterCard));
    assert_eq!(parsed.items()[0].name(), "Odd");
}

#[test]
fn a_forced_kind_reports_the_parsers_reason_when_the_file_does_not_parse() {
    let dir = tempfile::tempdir().unwrap();
    let card = write(&dir, "ada.json", br#"{"name": "Ada", "description": "d"}"#);

    let error = read_file(
        &card,
        Some(ImportKind::WorldBook),
        ImportSurface::DesktopApp,
    )
    .unwrap_err();

    assert!(matches!(error, ImportError::WorldBook { .. }), "{error:?}");
    assert!(error_chain(&error).contains("entries"), "{error:?}");
}

#[test]
fn a_forced_kind_reports_malformed_json_as_its_parsers_error() {
    let dir = tempfile::tempdir().unwrap();
    let broken = write(&dir, "broken.json", b"{not json");

    let book = read_file(
        &broken,
        Some(ImportKind::WorldBook),
        ImportSurface::DesktopApp,
    )
    .unwrap_err();
    let card = read_file(
        &broken,
        Some(ImportKind::CharacterCard),
        ImportSurface::DesktopApp,
    )
    .unwrap_err();
    let detected = read_file(&broken, None, ImportSurface::DesktopApp).unwrap_err();

    assert!(matches!(book, ImportError::WorldBook { .. }), "{book:?}");
    assert!(matches!(card, ImportError::Card { .. }), "{card:?}");
    assert!(
        matches!(detected, ImportError::InvalidJson { .. }),
        "{detected:?}"
    );
}

#[test]
fn a_forced_kind_still_needs_an_extension_it_reads() {
    let dir = tempfile::tempdir().unwrap();
    let text = write(&dir, "ada.txt", b"Ada");

    let error = read_file(
        &text,
        Some(ImportKind::CharacterCard),
        ImportSurface::DesktopApp,
    )
    .unwrap_err();

    assert!(
        matches!(error, ImportError::ExtensionNotAccepted { .. }),
        "{error:?}"
    );
}

#[test]
fn a_cards_preview_counts_its_greetings_and_names_what_it_drops_and_a_world_books_its_entries() {
    let dir = tempfile::tempdir().unwrap();
    let previews = [
        (
            "none.json",
            r#"{"spec": "chara_card_v2", "data": {"name": "None", "description": "d"}}"#,
            "0 greetings · no picture",
        ),
        (
            "one.json",
            r#"{"spec": "chara_card_v2", "data": {"name": "One", "first_mes": "Hi"}}"#,
            "1 greeting · no picture",
        ),
        (
            "three.json",
            r#"{"spec": "chara_card_v2", "data": {"name": "Three", "first_mes": "Hi",
                "alternate_greetings": ["Hello", "Hey"]}}"#,
            "3 greetings · no picture",
        ),
        (
            "dropping.json",
            r#"{"spec": "chara_card_v3", "data": {"name": "Dropping", "first_mes": "Hi",
                "tags": ["a"], "creator": "Me", "character_book": {"entries": []},
                "extensions": {"fav": true, "depth_prompt": {"prompt": "p", "depth": 4}}}}"#,
            "1 greeting · no picture · drops: tags, creator, character book, fav",
        ),
        (
            "lore.json",
            r#"{"name": "Lore", "entries": {"0": {"key": ["k"], "content": "c"},
                "1": {"key": ["l"], "content": "d"}}}"#,
            "2 entries",
        ),
    ];

    for (file_name, contents, preview) in previews {
        let parsed = read_file(
            &write(&dir, file_name, contents.as_bytes()),
            None,
            ImportSurface::DesktopApp,
        )
        .unwrap();

        assert_eq!(parsed.items()[0].preview(), preview, "{file_name}");
    }
}

#[test]
fn a_persona_and_a_system_prompt_take_the_trimmed_stem_verbatim() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "  Dr. Who? (v2)  .txt", b"Line one\nLine two");

    for kind in [ImportKind::Persona, ImportKind::SystemPrompt] {
        let parsed = read_file(&path, Some(kind), ImportSurface::DesktopApp).unwrap();
        let [item] = parsed.items() else {
            panic!("expected one item, got {:?}", parsed.items());
        };
        assert_eq!(item.kind(), kind);
        assert_eq!(item.name(), "Dr. Who? (v2)");
        assert_eq!(item.preview(), "Line one");
    }
}

#[cfg(unix)]
#[test]
fn a_world_book_whose_file_name_is_not_utf8_is_rejected_like_the_other_kinds() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join(OsStr::from_bytes(b"lore\xff.json"));
    std::fs::write(
        &book,
        br#"{"entries": {"0": {"key": ["k"], "content": "c"}}}"#,
    )
    .unwrap();

    let error = read_file(&book, None, ImportSurface::DesktopApp).unwrap_err();

    assert!(
        matches!(error, ImportError::FileNameNotUtf8 { .. }),
        "{error:?}"
    );
}

#[test]
fn an_empty_trimmed_stem_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "   .txt", b"text");

    for kind in [ImportKind::Persona, ImportKind::SystemPrompt] {
        let error = read_file(&path, Some(kind), ImportSurface::DesktopApp).unwrap_err();

        assert!(matches!(error, ImportError::EmptyName { .. }), "{error:?}");
    }
}

#[test]
fn a_kind_keyed_by_uuid_stores_a_name_without_letters_or_digits_of_ascii() {
    let (dir, db) = database();
    let path = write(&dir, "日本.txt", b"text");

    for kind in [ImportKind::Persona, ImportKind::SystemPrompt] {
        let stored = insert(&db, &only_item(&path, Some(kind))).unwrap();

        assert_eq!(stored.name(), "日本");
        assert_eq!(find_by_name(&db, kind, "日本").unwrap(), Some(stored));
    }
}

const MIB: u64 = 1024 * 1024;

/// Creates a sparse file of `len` bytes, so a size check sees its length without a large write.
fn sized(dir: &TempDir, file_name: &str, len: u64) -> PathBuf {
    let path = dir.path().join(file_name);
    std::fs::File::create(&path).unwrap().set_len(len).unwrap();
    path
}

fn limit_of(error: ImportError) -> u64 {
    match error {
        ImportError::TooLarge { limit, .. } => limit,
        other => panic!("expected TooLarge, got {other:?}"),
    }
}

#[test]
fn each_kind_checks_its_size_cap() {
    let dir = tempfile::tempdir().unwrap();
    let json = sized(&dir, "big.json", 10 * MIB + 1);
    let png = sized(&dir, "big.png", 50 * MIB + 1);
    let txt = sized(&dir, "big.txt", 10 * MIB + 1);

    assert_eq!(
        limit_of(read_file(&json, None, ImportSurface::DesktopApp).unwrap_err()),
        10 * MIB
    );
    assert_eq!(
        limit_of(
            read_file(
                &json,
                Some(ImportKind::CharacterCard),
                ImportSurface::DesktopApp
            )
            .unwrap_err()
        ),
        10 * MIB
    );
    assert_eq!(
        limit_of(
            read_file(
                &json,
                Some(ImportKind::WorldBook),
                ImportSurface::DesktopApp
            )
            .unwrap_err()
        ),
        10 * MIB
    );
    assert_eq!(
        limit_of(read_file(&png, None, ImportSurface::DesktopApp).unwrap_err()),
        50 * MIB
    );
    for kind in [ImportKind::Persona, ImportKind::SystemPrompt] {
        assert_eq!(
            limit_of(read_file(&txt, Some(kind), ImportSurface::DesktopApp).unwrap_err()),
            10 * MIB
        );
    }
}

#[test]
fn a_png_card_over_the_json_cap_is_within_its_own_cap() {
    let dir = tempfile::tempdir().unwrap();
    let png = sized(&dir, "large.png", 10 * MIB + 1);

    let error = read_file(&png, None, ImportSurface::DesktopApp).unwrap_err();

    assert!(matches!(error, ImportError::Card { .. }), "{error:?}");
}

fn database() -> (TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data.db"), None).unwrap();
    (dir, db)
}

fn only_item(path: &Path, forced: Option<ImportKind>) -> ImportItem {
    let mut items = read_file(path, forced, ImportSurface::DesktopApp)
        .unwrap()
        .into_items();
    assert_eq!(items.len(), 1, "{items:?}");
    items.remove(0)
}

/// Every kind stored in the database, with the extension and contents of a file of it, in which
/// `NAME` and `TEXT` stand for the item's name and the one field the test reads back. A kind
/// whose file holds no name takes the file's.
const STORED_KINDS: [(ImportKind, &str, &str); 9] = [
    (
        ImportKind::CharacterCard,
        "json",
        r#"{"name": "NAME", "description": "TEXT"}"#,
    ),
    (ImportKind::Persona, "txt", "TEXT"),
    (
        ImportKind::WorldBook,
        "json",
        r#"{"name": "NAME", "entries": {"0": {"key": ["k"], "content": "TEXT"}}}"#,
    ),
    (ImportKind::SystemPrompt, "txt", "TEXT"),
    (
        ImportKind::Instruct,
        "json",
        r#"{"name": "NAME", "input_sequence": "TEXT"}"#,
    ),
    (
        ImportKind::Context,
        "json",
        r#"{"name": "NAME", "story_string": "TEXT"}"#,
    ),
    (
        ImportKind::Reasoning,
        "json",
        r#"{"name": "NAME", "prefix": "TEXT", "suffix": ""}"#,
    ),
    (
        ImportKind::Sampling,
        "json",
        r#"{"name": "NAME", "temperature": TEXT}"#,
    ),
    (
        ImportKind::Macro,
        "json",
        r#"{"kind": "macro", "name": "NAME", "template": "TEXT"}"#,
    ),
];

/// The field of `stored` that the files of [`STORED_KINDS`] hold `TEXT` in.
fn stored_text(db: &Database, stored: &StoredItem) -> String {
    let id = || stored.key().parse::<Uuid>().unwrap();
    match stored.kind() {
        ImportKind::CharacterCard => {
            db.load_character(&character_of(stored))
                .unwrap()
                .description
        }
        ImportKind::Persona => db.load_persona(&persona_of(stored)).unwrap().persona,
        ImportKind::WorldBook => {
            let book = db.get_worldbook(id()).unwrap();
            book.entries[0].content.clone()
        }
        ImportKind::SystemPrompt => db.load_system_prompt(id()).unwrap().content,
        ImportKind::Instruct => {
            let row = db.get_preset::<InstructPreset>(id()).unwrap();
            row.preset.input_sequence
        }
        ImportKind::Context => {
            let row = db.get_preset::<ContextPreset>(id()).unwrap();
            row.preset.story_string
        }
        ImportKind::Reasoning => {
            let row = db.get_preset::<ReasoningPreset>(id()).unwrap();
            row.preset.prefix
        }
        ImportKind::Sampling => {
            let preset = sampling_presets::get(db, id()).unwrap();
            preset.params.temperature.to_string()
        }
        ImportKind::Macro => db.find_macro(stored.key()).unwrap().unwrap().template,
        ImportKind::Theme => panic!("a theme is not stored in the database"),
    }
}

#[test]
fn an_item_of_every_kind_is_found_and_listed_by_name_and_replaced_under_its_id() {
    let (dir, mut db) = database();
    let item = |(kind, extension, contents): (ImportKind, &str, &str), name, text| {
        let contents = contents.replace("NAME", name).replace("TEXT", text);
        let path = write(&dir, &format!("{name}.{extension}"), contents.as_bytes());
        only_item(&path, Some(kind))
    };
    let stored = STORED_KINDS.map(|file| {
        let stored = insert(&db, &item(file, "Ada", "0.5")).unwrap();
        let found = find_by_name(&db, file.0, " aDA ").unwrap();
        assert_eq!(found.as_ref(), Some(&stored), "{}", file.0);
        assert_eq!(stored_text(&db, &stored), "0.5", "{}", file.0);
        stored
    });

    let (committed, outcomes) = commit_rows(
        &dir,
        &mut db,
        STORED_KINDS
            .map(|file| CommitRow {
                item: item(file, "ADA", "1.5"),
                replaces: true,
            })
            .into(),
    );

    committed.unwrap();
    assert_eq!(outcomes, [const { Ok(()) }; 9]);
    for before in stored {
        let kind = before.kind();
        let after = find_by_name(&db, kind, "ada").unwrap().unwrap();
        assert_eq!(after.name(), "ADA", "{kind}");
        // A Macro has no id beside its name, which the replacing one gives it.
        let key = match kind {
            ImportKind::Macro => "ADA",
            _ => before.key(),
        };
        assert_eq!(after.key(), key, "{kind}");
        assert_eq!(stored_text(&db, &after), "1.5", "{kind}");
        let names = list_names(&db, kind).unwrap();
        let held = names.iter().filter(|name| name.eq_ignore_ascii_case("ada"));
        assert_eq!(held.collect::<Vec<_>>(), ["ADA"], "{kind}");
    }
}

#[test]
fn replacing_a_png_card_with_a_json_card_keeps_its_identity_and_clears_the_picture() {
    let (dir, mut db) = database();
    let png = write(
        &dir,
        "ada.png",
        include_bytes!("../../cli/tests/fixtures/ada-card.png"),
    );
    let json = write(
        &dir,
        "ada.json",
        br#"{"name": "ada", "description": "Replaced definition"}"#,
    );
    let stored = insert(&db, &only_item(&png, None)).unwrap();
    let session = create_chat(
        &mut db,
        &NewChat {
            character: &character_of(&stored),
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .unwrap();

    let found = find_by_name(&db, ImportKind::CharacterCard, "ada")
        .unwrap()
        .unwrap();
    replace(&mut db, &found, &only_item(&json, None)).unwrap();

    let card = db.load_character(&character_of(&stored)).unwrap();
    assert_eq!(card.name, "ada");
    assert_eq!(card.description, "Replaced definition");
    assert_eq!(
        character_picture(&db, &character_of(&stored)).unwrap(),
        None
    );
    assert_eq!(
        open_session(&db, &session).unwrap().character().cloned(),
        Some(character_of(&stored))
    );
}

#[test]
fn replace_refuses_an_item_of_another_kind() {
    let (dir, mut db) = database();
    let text = write(&dir, "Muse.txt", b"text");
    let persona = insert(&db, &only_item(&text, Some(ImportKind::Persona))).unwrap();

    let error = replace(
        &mut db,
        &persona,
        &only_item(&text, Some(ImportKind::SystemPrompt)),
    )
    .unwrap_err();

    assert!(
        matches!(error, ImportError::KindMismatch { .. }),
        "{error:?}"
    );
    assert_eq!(
        db.load_persona(&persona_of(&persona)).unwrap().persona,
        "text"
    );
}

#[test]
fn import_without_overwrite_reports_a_result_per_item_and_fails_only_the_colliding_one() {
    let (dir, db) = database();
    let first = write(
        &dir,
        "ada.json",
        br#"{"name": "Ada", "description": "first"}"#,
    );
    let second = write(
        &dir,
        "ADA.json",
        br#"{"name": "ADA", "description": "second"}"#,
    );
    let other = write(
        &dir,
        "bob.json",
        br#"{"name": "Bob", "description": "other"}"#,
    );

    let results: Vec<ItemResult> = [&first, &second, &other]
        .into_iter()
        .flat_map(|path| import_without_overwrite(&db, path, None).unwrap())
        .collect();

    let outcomes: Vec<(&str, bool)> = results
        .iter()
        .map(|result| (result.name.as_str(), result.outcome.is_ok()))
        .collect();
    assert_eq!(outcomes, [("Ada", true), ("ADA", false), ("Bob", true)]);
    assert!(
        matches!(&results[1].outcome, Err(ImportError::NameTaken { .. })),
        "{:?}",
        results[1].outcome
    );
    assert_eq!(
        db.load_character(&character_of(
            &find_by_name(&db, ImportKind::CharacterCard, "ada")
                .unwrap()
                .unwrap()
        ))
        .unwrap()
        .description,
        "first"
    );
    assert_eq!(results[2].kind, ImportKind::CharacterCard);
}

#[test]
fn import_without_overwrite_fails_the_file_when_it_does_not_read() {
    let (dir, db) = database();

    let error = import_without_overwrite(&db, &dir.path().join("missing.json"), None).unwrap_err();

    assert!(matches!(error, ImportError::NotFound { .. }), "{error:?}");
}

fn entry(kind: ImportKind, name: &str, choice: CollisionChoice) -> BatchEntry<'_> {
    BatchEntry { kind, name, choice }
}

fn resolve(entries: &[BatchEntry<'_>], names: &StoredNames) -> Vec<Resolution> {
    let mut batch = Batch::new(names);
    entries.iter().map(|&entry| batch.resolve(entry)).collect()
}

fn stored(name: &str) -> Resolution {
    Resolution::Store {
        name: name.to_owned(),
        taken: None,
    }
}

/// Stored under `name` because its own name was taken by a stored item.
fn renamed(name: &str) -> Resolution {
    Resolution::Store {
        name: name.to_owned(),
        taken: Some(Taken::ByStoredItem),
    }
}

/// Stored under `name` because an earlier row of the batch took its own name.
fn renamed_in_batch(name: &str) -> Resolution {
    Resolution::Store {
        name: name.to_owned(),
        taken: Some(Taken::ByEarlierRow),
    }
}

fn skipped(taken: Taken) -> Resolution {
    Resolution::Skip { taken }
}

#[test]
fn rename_suffixes_a_name_taken_by_a_stored_item_until_it_is_free() {
    let (dir, db) = database();
    for (file, name) in [("a.json", "Ada"), ("b.json", "ada (2)")] {
        let card = format!(r#"{{"name": "{name}", "description": "d"}}"#);
        insert(&db, &only_item(&write(&dir, file, card.as_bytes()), None)).unwrap();
    }
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[
            entry(ImportKind::CharacterCard, "ADA", CollisionChoice::Rename),
            entry(ImportKind::CharacterCard, "Bob", CollisionChoice::Rename),
            entry(ImportKind::Persona, "Ada", CollisionChoice::Rename),
        ],
        &names,
    );

    assert_eq!(
        resolutions,
        [renamed("ADA (3)"), stored("Bob"), stored("Ada")]
    );
}

#[test]
fn an_earlier_row_of_the_batch_takes_its_name_from_the_rows_after_it() {
    let (dir, db) = database();
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[
            entry(ImportKind::Persona, "Dana", CollisionChoice::Rename),
            entry(ImportKind::Persona, "dana", CollisionChoice::Rename),
            entry(ImportKind::Persona, "DANA", CollisionChoice::Rename),
            entry(ImportKind::Persona, "Dana (2)", CollisionChoice::Rename),
        ],
        &names,
    );

    assert_eq!(
        resolutions,
        [
            stored("Dana"),
            renamed_in_batch("dana (2)"),
            renamed_in_batch("DANA (3)"),
            renamed_in_batch("Dana (2) (2)"),
        ]
    );
}

#[test]
fn a_skipped_collision_is_left_out_and_frees_nothing_for_the_rows_after_it() {
    let (dir, db) = database();
    insert(
        &db,
        &only_item(
            &write(&dir, "Dana.txt", b"stored"),
            Some(ImportKind::Persona),
        ),
    )
    .unwrap();
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[
            entry(ImportKind::Persona, "Dana", CollisionChoice::Skip),
            entry(ImportKind::Persona, "Eve", CollisionChoice::Skip),
            entry(ImportKind::Persona, "eve", CollisionChoice::Skip),
            entry(ImportKind::Persona, "EVE", CollisionChoice::Rename),
        ],
        &names,
    );

    assert_eq!(
        resolutions,
        [
            skipped(Taken::ByStoredItem),
            stored("Eve"),
            skipped(Taken::ByEarlierRow),
            renamed_in_batch("EVE (2)"),
        ]
    );
}

#[test]
fn a_renamed_item_is_stored_under_its_new_name() {
    let (dir, db) = database();
    let path = write(&dir, "ada.json", br#"{"name": "Ada", "description": "d"}"#);
    insert(&db, &only_item(&path, None)).unwrap();
    let mut item = only_item(&path, None);

    item.set_name("Ada (2)".to_owned());
    let renamed = insert(&db, &item).unwrap();

    assert_eq!(item.name(), "Ada (2)");
    assert_eq!(renamed.name(), "Ada (2)");
    let mut names = list_names(&db, ImportKind::CharacterCard).unwrap();
    names.sort();
    assert_eq!(names, ["Ada", "Ada (2)"]);
}

fn store_card(dir: &TempDir, db: &Database, file: &str, name: &str) -> CharacterId {
    let card = format!(r#"{{"name": "{name}", "description": "d"}}"#);
    character_of(&insert(db, &only_item(&write(dir, file, card.as_bytes()), None)).unwrap())
}

/// The card an import stored as `stored`.
fn character_of(stored: &StoredItem) -> CharacterId {
    CharacterId::from_uuid(Uuid::parse_str(stored.key()).unwrap())
}

/// The persona an import stored as `stored`.
fn persona_of(stored: &StoredItem) -> PersonaId {
    PersonaId::from_uuid(Uuid::parse_str(stored.key()).unwrap())
}

#[test]
fn a_name_that_shares_a_stored_items_key_is_taken() {
    let (dir, db) = database();
    store_card(&dir, &db, "ada.json", "Ada Lovelace");
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[entry(
            ImportKind::CharacterCard,
            "ADA LOVELACE",
            CollisionChoice::Rename,
        )],
        &names,
    );

    assert_eq!(resolutions, [renamed("ADA LOVELACE (2)")]);
}

#[test]
fn a_name_that_shares_an_earlier_rows_key_is_taken() {
    let (dir, db) = database();
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[
            entry(ImportKind::Persona, "Ada Lovelace", CollisionChoice::Rename),
            entry(ImportKind::Persona, "ada lovelace", CollisionChoice::Skip),
            entry(ImportKind::Persona, "ADA LOVELACE", CollisionChoice::Rename),
        ],
        &names,
    );

    assert_eq!(
        resolutions,
        [
            stored("Ada Lovelace"),
            skipped(Taken::ByEarlierRow),
            renamed_in_batch("ADA LOVELACE (2)"),
        ]
    );
}

#[test]
fn rename_passes_over_a_suffix_whose_key_a_stored_item_has() {
    let (dir, db) = database();
    store_card(&dir, &db, "a.json", "Ada");
    store_card(&dir, &db, "b.json", "ADA (2)");
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[entry(
            ImportKind::CharacterCard,
            "Ada",
            CollisionChoice::Rename,
        )],
        &names,
    );

    assert_eq!(resolutions, [renamed("Ada (3)")]);
    let mut item = only_item(
        &write(&dir, "c.json", br#"{"name": "Ada", "description": "d"}"#),
        None,
    );
    item.set_name("Ada (3)".to_owned());
    assert_eq!(insert(&db, &item).unwrap().name(), "Ada (3)");
}

#[test]
fn replace_takes_a_stored_items_name_and_is_offered_only_against_a_stored_item() {
    let (dir, db) = database();
    store_card(&dir, &db, "ada.json", "Ada");
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[
            entry(ImportKind::CharacterCard, "ADA", CollisionChoice::Replace),
            entry(ImportKind::CharacterCard, "ada", CollisionChoice::Replace),
            entry(ImportKind::CharacterCard, "Bob", CollisionChoice::Replace),
            entry(ImportKind::CharacterCard, "bob", CollisionChoice::Replace),
        ],
        &names,
    );

    assert_eq!(
        resolutions,
        [
            Resolution::Replace {
                name: "ADA".to_owned()
            },
            renamed_in_batch("ada (2)"),
            stored("Bob"),
            renamed_in_batch("bob (2)"),
        ],
        "a name an earlier row took offers no Replace, so its Replace falls back to Rename"
    );
    let offered: Vec<bool> = resolutions.iter().map(Resolution::offers_replace).collect();
    assert_eq!(offered, [true, false, false, false]);
    assert!(skipped(Taken::ByStoredItem).offers_replace());
    assert!(renamed("Ada (2)").offers_replace());
    assert!(!skipped(Taken::ByEarlierRow).offers_replace());
}

#[test]
fn a_text_persona_replacing_one_with_a_picture_keeps_its_identity_and_clears_the_picture() {
    let (dir, mut db) = database();
    let stored = insert(
        &db,
        &only_item(&write(&dir, "Dana.txt", b"old"), Some(ImportKind::Persona)),
    )
    .unwrap();
    db.set_persona_picture(
        &persona_of(&stored),
        include_bytes!("../../cli/tests/fixtures/ada-card.png"),
    )
    .unwrap();
    let session = create_session_with(&mut db, Some(&persona_of(&stored))).unwrap();

    replace(
        &mut db,
        &stored,
        &only_item(&write(&dir, "dana.txt", b"new"), Some(ImportKind::Persona)),
    )
    .unwrap();

    let persona = db.load_persona(&persona_of(&stored)).unwrap();
    assert_eq!(
        (persona.name.as_str(), persona.persona.as_str()),
        ("dana", "new")
    );
    assert_eq!(db.load_persona_picture(&persona_of(&stored)).unwrap(), None);
    assert_eq!(
        db.load_persona_picture_key(&persona_of(&stored)).unwrap(),
        None
    );
    assert_eq!(
        open_session(&db, &session).unwrap().persona,
        Some(persona_of(&stored))
    );
}

#[test]
fn a_built_in_system_prompt_is_replaced_in_place_and_keeps_its_name() {
    let (dir, mut db) = database();
    let found = find_by_name(&db, ImportKind::SystemPrompt, "roleplay")
        .unwrap()
        .expect("the built-in prompt is stored");

    replace(
        &mut db,
        &found,
        &only_item(
            &write(&dir, "roleplay.txt", b"Stay in character."),
            Some(ImportKind::SystemPrompt),
        ),
    )
    .unwrap();

    assert_eq!(
        db.load_system_prompt(ROLEPLAY_SYSTEM_PROMPT_ID).unwrap(),
        SystemPrompt {
            id: ROLEPLAY_SYSTEM_PROMPT_ID,
            name: "Roleplay".to_owned(),
            content: "Stay in character.".to_owned(),
            builtin: true,
        }
    );
}

#[test]
fn replacing_a_custom_system_prompt_overwrites_its_name_and_keeps_its_id_and_session_links() {
    let (dir, mut db) = database();
    let muse = insert(
        &db,
        &only_item(
            &write(&dir, "Muse.txt", b"Be poetic."),
            Some(ImportKind::SystemPrompt),
        ),
    )
    .unwrap();
    let id: Uuid = muse.key().parse().unwrap();
    let session = generate_session_id();
    db.insert_session(&session, &Session::default(), None)
        .unwrap();
    db.set_session_system_prompt(&session, id).unwrap();
    let found = find_by_name(&db, ImportKind::SystemPrompt, "MUSE")
        .unwrap()
        .expect("the name matches ignoring case");

    replace(
        &mut db,
        &found,
        &only_item(
            &write(&dir, "MUSE.txt", b"Be loud."),
            Some(ImportKind::SystemPrompt),
        ),
    )
    .unwrap();

    assert_eq!(
        db.load_system_prompt(id).unwrap(),
        SystemPrompt {
            id,
            name: "MUSE".to_owned(),
            content: "Be loud.".to_owned(),
            builtin: false,
        }
    );
    assert_eq!(db.count_sessions_with_system_prompt(id).unwrap(), 1);
}

#[test]
fn the_sessions_that_use_a_stored_item_are_counted_per_kind() {
    let (dir, mut db) = database();
    let ada = store_card(&dir, &db, "ada.json", "Ada");
    let bob = store_card(&dir, &db, "bob.json", "Bob");
    let text = write(&dir, "Dana.txt", b"text");
    let dana = insert(&db, &only_item(&text, Some(ImportKind::Persona))).unwrap();
    let muse = insert(&db, &only_item(&text, Some(ImportKind::SystemPrompt))).unwrap();
    let lore = insert(
        &db,
        &only_item(&write(&dir, "Lore.json", br#"{"entries": {}}"#), None),
    )
    .unwrap();
    create_chat(
        &mut db,
        &NewChat {
            character: &ada,
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .unwrap();
    create_chat(
        &mut db,
        &NewChat {
            character: &ada,
            persona: Some(&persona_of(&dana)),
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .unwrap();
    // A group chat led by Bob with Ada in its cast, and a book attached.
    let group = Session {
        characters: vec![
            CharacterAttachment::new(bob.clone()),
            CharacterAttachment::new(ada.clone()),
        ],
        worldbooks: vec![uuid::Uuid::parse_str(lore.key()).unwrap()],
        ..Session::default()
    };
    db.insert_session(&generate_session_id(), &group, None)
        .unwrap();
    // A session links Roleplay when it has a character, a group chat included, and Assistant
    // otherwise.
    let solo = Session {
        characters: vec![CharacterAttachment::new(bob)],
        ..Session::default()
    };
    db.insert_session(&generate_session_id(), &solo, None)
        .unwrap();
    db.insert_session(&generate_session_id(), &Session::default(), None)
        .unwrap();

    let count = |kind, name| {
        let stored = find_by_name(&db, kind, name).unwrap().unwrap();
        session_count(&db, &stored).unwrap()
    };
    assert_eq!(count(ImportKind::CharacterCard, "Ada"), 3);
    assert_eq!(count(ImportKind::CharacterCard, "Bob"), 2);
    assert_eq!(count(ImportKind::Persona, "Dana"), 1);
    assert_eq!(count(ImportKind::WorldBook, "Lore"), 1);
    assert_eq!(count(ImportKind::SystemPrompt, muse.name()), 0);
    assert_eq!(count(ImportKind::SystemPrompt, "assistant"), 1);
    assert_eq!(count(ImportKind::SystemPrompt, "roleplay"), 4);
}

fn card_item(dir: &TempDir, file: &str, name: &str, description: &str) -> ImportItem {
    let card = format!(r#"{{"name": "{name}", "description": "{description}"}}"#);
    only_item(&write(dir, file, card.as_bytes()), None)
}

/// Commits `rows` to the database in `dir` and returns each row's outcome in order.
fn commit_rows(
    dir: &TempDir,
    db: &mut Database,
    rows: Vec<CommitRow>,
) -> (Result<(), CommitError>, Vec<Result<(), String>>) {
    let mut outcomes = Vec::new();
    let committed = commit(
        dir.path(),
        None,
        &BackupConfig::default(),
        db,
        &ThemeStore::new(dir.path(), &[]),
        rows,
        |row, outcome| {
            assert_eq!(row, outcomes.len(), "rows are reported in order");
            outcomes.push(outcome.map_err(|error| error.to_string()));
        },
    );
    (committed, outcomes)
}

#[test]
fn a_commit_with_a_replace_row_takes_a_backup_first_then_stores_each_row() {
    let (dir, mut db) = database();
    store_card(&dir, &db, "ada.json", "Ada");
    let ada = find_by_name(&db, ImportKind::CharacterCard, "Ada")
        .unwrap()
        .unwrap();

    let (committed, outcomes) = commit_rows(
        &dir,
        &mut db,
        vec![
            CommitRow {
                item: card_item(&dir, "new-ada.json", "ADA", "Replaced"),
                replaces: true,
            },
            CommitRow {
                item: card_item(&dir, "bob.json", "Bob", "New"),
                replaces: false,
            },
        ],
    );

    committed.unwrap();
    assert_eq!(outcomes, [Ok(()), Ok(())]);
    assert_eq!(list_backup_points(dir.path(), None).unwrap().len(), 1);
    let card = db.load_character(&character_of(&ada)).unwrap();
    assert_eq!(
        (card.name.as_str(), card.description.as_str()),
        ("ADA", "Replaced")
    );
    let mut names = list_names(&db, ImportKind::CharacterCard).unwrap();
    names.sort();
    assert_eq!(names, ["ADA", "Bob"]);
}

#[test]
fn a_commit_without_a_replace_row_takes_no_backup() {
    let (dir, mut db) = database();

    let (committed, outcomes) = commit_rows(
        &dir,
        &mut db,
        vec![CommitRow {
            item: card_item(&dir, "bob.json", "Bob", "New"),
            replaces: false,
        }],
    );

    committed.unwrap();
    assert_eq!(outcomes, [Ok(())]);
    assert!(list_backup_points(dir.path(), None).unwrap().is_empty());
}

#[test]
fn a_failed_backup_aborts_the_commit_before_any_row_is_stored() {
    let (dir, mut db) = database();
    store_card(&dir, &db, "ada.json", "Ada");
    // A file where the backups directory belongs cannot hold backup points.
    std::fs::write(dir.path().join("backups"), "").unwrap();

    let (committed, outcomes) = commit_rows(
        &dir,
        &mut db,
        vec![
            CommitRow {
                item: card_item(&dir, "bob.json", "Bob", "New"),
                replaces: false,
            },
            CommitRow {
                item: card_item(&dir, "new-ada.json", "Ada", "Replaced"),
                replaces: true,
            },
        ],
    );

    let error = committed.unwrap_err();
    assert!(matches!(error, CommitError::Backup(_)), "{error:?}");
    assert!(
        error_chain(&error)
            .starts_with("The backup taken before replacing failed, so nothing was imported: "),
        "{error}"
    );
    assert!(outcomes.is_empty(), "{outcomes:?}");
    assert_eq!(list_names(&db, ImportKind::CharacterCard).unwrap(), ["Ada"]);
    let ada = find_by_name(&db, ImportKind::CharacterCard, "Ada")
        .unwrap()
        .unwrap();
    assert_eq!(
        db.load_character(&character_of(&ada)).unwrap().description,
        "d"
    );
}

#[test]
fn a_replace_row_whose_stored_item_is_gone_fails_alone() {
    let (dir, mut db) = database();

    let (committed, outcomes) = commit_rows(
        &dir,
        &mut db,
        vec![
            CommitRow {
                item: card_item(&dir, "ada.json", "Ada", "Replaced"),
                replaces: true,
            },
            CommitRow {
                item: card_item(&dir, "bob.json", "Bob", "New"),
                replaces: false,
            },
        ],
    );

    committed.unwrap();
    let [Err(reason), Ok(())] = outcomes.as_slice() else {
        panic!("{outcomes:?}");
    };
    assert!(reason.contains("\"Ada\""), "{reason}");
    assert_eq!(list_names(&db, ImportKind::CharacterCard).unwrap(), ["Bob"]);
}

const INSTRUCT_FIXTURE: &str = include_str!("../../cli/tests/fixtures/preset-instruct.json");
const CONTEXT_FIXTURE: &str = include_str!("../../cli/tests/fixtures/preset-context.json");
const REASONING_FIXTURE: &str = include_str!("../../cli/tests/fixtures/preset-reasoning.json");
const SAMPLING_FIXTURE: &str = include_str!("../../cli/tests/fixtures/preset-sampling.json");
const MASTER_EXPORT_FIXTURE: &str =
    include_str!("../../cli/tests/fixtures/preset-master-export.json");

const PRESET_KINDS: [ImportKind; 4] = [
    ImportKind::Instruct,
    ImportKind::Context,
    ImportKind::Reasoning,
    ImportKind::Sampling,
];

fn preset_fixtures() -> [(&'static str, ImportKind); 4] {
    [
        (INSTRUCT_FIXTURE, ImportKind::Instruct),
        (CONTEXT_FIXTURE, ImportKind::Context),
        (REASONING_FIXTURE, ImportKind::Reasoning),
        (SAMPLING_FIXTURE, ImportKind::Sampling),
    ]
}

#[test]
fn each_preset_signature_is_detected_as_its_kind_and_never_as_a_card() {
    let dir = tempfile::tempdir().unwrap();

    for (json, kind) in preset_fixtures() {
        let path = write(&dir, &format!("{kind}.json"), json.as_bytes());
        assert_eq!(detected_kind(&path).unwrap(), kind, "{kind}");
        let admc = read_file(&path, None, ImportSurface::Admc).unwrap();
        assert_eq!(admc.kind(), Some(kind), "{kind} on admc");
    }
}

#[test]
fn the_smallest_file_of_each_signature_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let signatures = [
        (r#"{"input_sequence": ""}"#, ImportKind::Instruct),
        (r#"{"output_sequence": ""}"#, ImportKind::Instruct),
        (r#"{"story_string": ""}"#, ImportKind::Context),
        (r#"{"prefix": "", "suffix": ""}"#, ImportKind::Reasoning),
        (r#"{"temperature": 1, "top_k": 4}"#, ImportKind::Sampling),
        (r#"{"temperature": 1, "top_p": 1}"#, ImportKind::Sampling),
        (r#"{"temperature": 1, "min_p": 1}"#, ImportKind::Sampling),
        (
            r#"{"temperature": 1, "repeat_last_n": 1}"#,
            ImportKind::Sampling,
        ),
        (
            r#"{"temperature": 1, "repeat_penalty": 1}"#,
            ImportKind::Sampling,
        ),
        (
            r#"{"temperature": 1, "max_tokens": 1}"#,
            ImportKind::Sampling,
        ),
    ];

    for (index, (json, kind)) in signatures.into_iter().enumerate() {
        let path = write(&dir, &format!("signature-{index}.json"), json.as_bytes());
        assert_eq!(detected_kind(&path).unwrap(), kind, "{json}");
    }
}

#[test]
fn one_key_of_a_two_key_signature_is_no_preset() {
    let dir = tempfile::tempdir().unwrap();
    let lone = [
        r#"{"name": "Half", "prefix": "<think>"}"#,
        r#"{"name": "Half", "suffix": "</think>"}"#,
        r#"{"name": "Half", "temperature": 0.5}"#,
        r#"{"name": "Half", "top_p": 0.5}"#,
    ];

    for (index, json) in lone.into_iter().enumerate() {
        let path = write(&dir, &format!("lone-{index}.json"), json.as_bytes());
        let error = detected_kind(&path).unwrap_err();
        assert!(
            matches!(error, ImportError::KindNotDetected { .. }),
            "{json}: {error:?}"
        );
    }
}

#[test]
fn a_file_with_a_master_key_that_is_no_object_is_no_master_export() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        &dir,
        "nope.json",
        br#"{"instruct": "text", "context": null}"#,
    );

    let error = detected_kind(&path).unwrap_err();

    assert!(
        matches!(error, ImportError::KindNotDetected { .. }),
        "{error:?}"
    );
}

#[test]
fn a_master_export_yields_one_item_per_contained_object_with_its_own_preview() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "master.json", MASTER_EXPORT_FIXTURE.as_bytes());

    let parsed = read_file(&path, None, ImportSurface::DesktopApp).unwrap();

    assert_eq!(parsed.kind(), None);
    let items: Vec<(ImportKind, &str, String)> = parsed
        .items()
        .iter()
        .map(|item| (item.kind(), item.name(), item.preview()))
        .collect();
    assert_eq!(
        items,
        [
            (
                ImportKind::Instruct,
                "Master ChatML",
                "Instruct \u{b7} 1 stop sequence".to_owned()
            ),
            (
                ImportKind::Context,
                "Master Story",
                "Context \u{b7} story string, 2 variables".to_owned()
            ),
            (
                ImportKind::SystemPrompt,
                "Master Prompt",
                "System prompt \u{b7} 28 characters".to_owned()
            ),
            (
                ImportKind::Reasoning,
                "Master Think",
                "Reasoning \u{b7} <think>\u{2026}</think>".to_owned()
            ),
        ]
    );
}

#[test]
fn a_master_exports_system_prompt_is_stored_as_a_system_prompt_row() {
    let (dir, db) = database();
    let path = write(&dir, "master.json", MASTER_EXPORT_FIXTURE.as_bytes());

    let results = import_without_overwrite(&db, &path, None).unwrap();

    assert!(
        results.iter().all(|result| result.outcome.is_ok()),
        "{results:?}"
    );
    let prompt = db
        .list_system_prompts()
        .unwrap()
        .into_iter()
        .find(|prompt| prompt.name == "Master Prompt")
        .expect("the system prompt is stored");
    assert_eq!(prompt.content, "You are a careful assistant.");
    assert!(!prompt.builtin);
    let instruct = db
        .list_presets::<InstructPreset>()
        .unwrap()
        .into_iter()
        .find(|row| row.preset.name == "Master ChatML")
        .expect("the instruct preset is stored");
    assert_eq!(
        instruct.preset.stop_sequence.as_vec(),
        ["<|im_end|>".to_owned()]
    );
}

#[test]
fn a_forced_preset_kind_skips_detection() {
    let dir = tempfile::tempdir().unwrap();
    let nameless = write(&dir, "Loose.json", br#"{"note": "no signature"}"#);
    let sampling_file = write(&dir, "creative.json", SAMPLING_FIXTURE.as_bytes());

    for kind in PRESET_KINDS {
        let item = only_item(&nameless, Some(kind));
        assert_eq!((item.kind(), item.name()), (kind, "Loose"));
    }
    let forced = only_item(&sampling_file, Some(ImportKind::Instruct));
    assert_eq!(forced.kind(), ImportKind::Instruct);
    assert_eq!(forced.name(), "Fixture Creative");
}

#[test]
fn a_forced_preset_kind_reports_a_file_that_is_no_object() {
    let dir = tempfile::tempdir().unwrap();
    let list = write(&dir, "list.json", b"[1, 2]");

    let error = read_file(&list, Some(ImportKind::Context), ImportSurface::Admc).unwrap_err();

    assert!(
        matches!(error, ImportError::NotJsonObject { .. }),
        "{error:?}"
    );
}

#[test]
fn unknown_keys_are_ignored_missing_keys_default_and_a_missing_name_takes_the_file_stem() {
    let (dir, db) = database();
    let instruct = write(
        &dir,
        "Plain Instruct.json",
        br#"{"input_sequence": "U:", "wrap": true}"#,
    );
    let sampling = write(
        &dir,
        "Cool.json",
        br#"{"temperature": 0.3, "top_k": 10, "rep_pen_range": 9}"#,
    );

    let item = only_item(&instruct, None);
    let stored = insert(&db, &item).unwrap();
    let row = db
        .get_preset::<InstructPreset>(stored.key().parse().unwrap())
        .unwrap();
    assert_eq!(row.preset.name, "Plain Instruct");
    assert_eq!(row.preset.input_sequence, "U:");
    assert_eq!(row.preset.output_sequence, "");

    let stored = insert(&db, &only_item(&sampling, None)).unwrap();
    let row = sampling_presets::get(&db, stored.key().parse().unwrap()).unwrap();
    assert_eq!(row.name, "Cool");
    assert!((row.params.temperature - 0.3).abs() < f64::EPSILON);
    assert_eq!(row.params.top_k, 10);
    let defaults = adamantine_core::sampling::SamplingParams::default();
    assert!((row.params.top_p - defaults.top_p).abs() < f64::EPSILON);
    assert_eq!(row.params.max_tokens, defaults.max_tokens);
}

#[test]
fn each_preset_kind_previews_its_content_in_one_line() {
    let dir = tempfile::tempdir().unwrap();
    let previews = [
        (INSTRUCT_FIXTURE, "Instruct \u{b7} 2 stop sequences"),
        (CONTEXT_FIXTURE, "Context \u{b7} story string, 3 variables"),
        (
            REASONING_FIXTURE,
            "Reasoning \u{b7} <think>\u{2026}</think>",
        ),
        (
            SAMPLING_FIXTURE,
            "Sampling \u{b7} temperature 1.2, top-p 0.9",
        ),
    ];

    for (json, preview) in previews {
        let path = write(&dir, "preview.json", json.as_bytes());
        assert_eq!(only_item(&path, None).preview(), preview);
    }
}

#[test]
fn a_preset_file_over_one_mebibyte_is_too_large() {
    let dir = tempfile::tempdir().unwrap();
    let big = sized(&dir, "big.json", MIB + 1);

    for kind in PRESET_KINDS {
        let error = read_file(&big, Some(kind), ImportSurface::Admc).unwrap_err();
        assert_eq!(limit_of(error), MIB, "{kind}");
    }
}

#[test]
fn a_detected_preset_is_held_to_one_mebibyte_though_other_json_may_be_larger() {
    let dir = tempfile::tempdir().unwrap();
    let padding = " ".repeat(usize::try_from(MIB).unwrap());
    let preset = write(
        &dir,
        "padded.json",
        format!(r#"{{"story_string": "x"{padding}}}"#).as_bytes(),
    );

    let error = read_file(&preset, None, ImportSurface::Admc).unwrap_err();

    assert_eq!(limit_of(error), MIB);
}

#[test]
fn an_imported_preset_gets_a_new_uuid_and_replace_keeps_it() {
    let (dir, mut db) = database();
    let first = write(&dir, "first.json", INSTRUCT_FIXTURE.as_bytes());
    let renamed = write(
        &dir,
        "second.json",
        br#"{"name": "FIXTURE CHATML", "input_sequence": "NEW:"}"#,
    );

    let stored = insert(&db, &only_item(&first, None)).unwrap();
    let id: Uuid = stored.key().parse().unwrap();
    assert_eq!(id.get_version_num(), 4);
    assert_ne!(
        id,
        adamantine_core::preset::DEFAULT_INSTRUCT_PRESET_ID,
        "an import never takes a built-in's identity"
    );
    let found = find_by_name(&db, ImportKind::Instruct, "fixture chatml")
        .unwrap()
        .expect("found by name in any case");
    assert_eq!(found, stored);
    assert_eq!(session_count(&db, &found).unwrap(), 0);

    replace(&mut db, &found, &only_item(&renamed, None)).unwrap();

    let row = db.get_preset::<InstructPreset>(id).unwrap();
    assert_eq!(row.preset.name, "FIXTURE CHATML");
    assert_eq!(row.preset.input_sequence, "NEW:");
    assert_eq!(row.preset.output_sequence, "", "every field is overwritten");
    assert!(
        list_names(&db, ImportKind::Instruct)
            .unwrap()
            .contains(&"FIXTURE CHATML".to_owned())
    );
}

#[test]
fn replacing_a_sampling_preset_keeps_its_identity_and_the_sessions_that_link_it() {
    let (dir, mut db) = database();
    let first = write(&dir, "first.json", SAMPLING_FIXTURE.as_bytes());
    let second = write(
        &dir,
        "second.json",
        br#"{"name": "fixture creative", "temperature": 0.1, "top_p": 0.2}"#,
    );
    let stored = insert(&db, &only_item(&first, None)).unwrap();
    let id: Uuid = stored.key().parse().unwrap();
    let session = create_session_with(&mut db, None).unwrap();
    sampling_presets::set_for_session(&db, &session, id).unwrap();
    assert_eq!(session_count(&db, &stored).unwrap(), 1);

    replace(&mut db, &stored, &only_item(&second, None)).unwrap();

    let row = sampling_presets::get(&db, id).unwrap();
    assert_eq!(row.name, "fixture creative");
    assert!((row.params.temperature - 0.1).abs() < f64::EPSILON);
    assert_eq!(sampling_presets::for_session(&db, &session).unwrap().id, id);
}

#[test]
fn a_story_string_with_diagnostics_is_stored_as_given() {
    let (dir, db) = database();
    let path = write(
        &dir,
        "odd.json",
        br#"{"name": "Odd", "story_string": "{{#if system}}{{unknown}}"}"#,
    );

    let stored = insert(&db, &only_item(&path, None)).unwrap();

    let row = db
        .get_preset::<ContextPreset>(stored.key().parse().unwrap())
        .unwrap();
    assert_eq!(row.preset.story_string, "{{#if system}}{{unknown}}");
}

#[test]
fn a_colliding_preset_fails_without_overwriting_and_the_rest_of_a_master_export_is_stored() {
    let (dir, db) = database();
    let own = write(&dir, "own.json", INSTRUCT_FIXTURE.as_bytes());
    import_without_overwrite(&db, &own, None).unwrap();
    let master = write(
        &dir,
        "master.json",
        br#"{"instruct": {"name": "fixture chatml"}, "reasoning": {"name": "Only Think", "prefix": "<a>", "suffix": "</a>"}}"#,
    );

    let results = import_without_overwrite(&db, &master, None).unwrap();

    assert!(
        matches!(&results[0].outcome, Err(ImportError::NameTaken { .. })),
        "{:?}",
        results[0].outcome
    );
    assert!(results[1].outcome.is_ok(), "{:?}", results[1].outcome);
}

/// The JSON file of the stored preset `stored`, as an export writes it.
fn exported_json(db: &Database, kind: ImportKind, stored: &StoredItem) -> String {
    let id: Uuid = stored.key().parse().unwrap();
    let exported = match kind {
        ImportKind::Instruct => preset_store::export::<InstructPreset>(db, id),
        ImportKind::Context => preset_store::export::<ContextPreset>(db, id),
        ImportKind::Reasoning => preset_store::export::<ReasoningPreset>(db, id),
        _ => sampling_presets::export(db, id),
    }
    .unwrap()
    .contents;
    String::from_utf8(exported).unwrap()
}

#[test]
fn a_preset_exported_and_imported_again_is_the_same_preset() {
    let (dir, db) = database();
    let (_other_dir, other) = database();
    for (json, kind) in preset_fixtures() {
        let source = write(&dir, "source.json", json.as_bytes());
        let original = insert(&db, &only_item(&source, None)).unwrap();
        let exported = exported_json(&db, kind, &original);
        let path = write(&dir, "exported.json", exported.as_bytes());

        let again = only_item(&path, None);
        assert_eq!(again.kind(), kind);
        assert_eq!(again.name(), original.name());
        let reimported = insert(&other, &again).unwrap();

        assert_eq!(exported_json(&other, kind, &reimported), exported, "{kind}");
    }
}

#[test]
fn a_sampling_export_is_one_flat_object_of_its_name_and_seven_parameters() {
    let (dir, db) = database();
    let source = write(&dir, "source.json", SAMPLING_FIXTURE.as_bytes());
    let stored = insert(&db, &only_item(&source, None)).unwrap();

    let exported = sampling_presets::export(&db, stored.key().parse().unwrap())
        .unwrap()
        .contents;

    let object: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&exported).unwrap();
    let keys: Vec<&str> = object.keys().map(String::as_str).collect();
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
    assert_eq!(object["name"], "Fixture Creative");
}

fn macro_item(dir: &TempDir, name: &str, template: &str) -> ImportItem {
    let file = serde_json::json!({"kind": "macro", "name": name, "template": template});
    let path = write(dir, &format!("{name}.json"), file.to_string().as_bytes());
    only_item(&path, None)
}

#[test]
fn macro_names_collide_ignoring_case_and_rename_with_a_hyphen_number() {
    let (dir, db) = database();
    insert(&db, &macro_item(&dir, "Greet", "Hi")).unwrap();
    insert(&db, &macro_item(&dir, "greet-2", "Hi")).unwrap();
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[
            entry(ImportKind::Macro, "GREET", CollisionChoice::Rename),
            entry(ImportKind::Macro, "greet", CollisionChoice::Skip),
            entry(ImportKind::Macro, "Other", CollisionChoice::Rename),
            entry(ImportKind::Macro, "OTHER", CollisionChoice::Rename),
        ],
        &names,
    );

    assert_eq!(
        resolutions,
        [
            renamed("GREET-3"),
            skipped(Taken::ByStoredItem),
            stored("Other"),
            renamed_in_batch("OTHER-2"),
        ]
    );
    assert_eq!(
        find_by_name(&db, ImportKind::Macro, "gReEt")
            .unwrap()
            .unwrap()
            .name(),
        "Greet"
    );
    assert_eq!(session_count_of(&db, ImportKind::Macro, "greet"), 0);
}

fn session_count_of(db: &Database, kind: ImportKind, name: &str) -> usize {
    let found = find_by_name(db, kind, name).unwrap().unwrap();
    session_count(db, &found).unwrap()
}

#[test]
fn import_without_overwrite_stores_a_macro_file_and_refuses_a_taken_name() {
    let (dir, db) = database();
    let path = write(
        &dir,
        "m.json",
        br#"{"kind": "macro", "name": "greet", "template": "Hi"}"#,
    );

    let first = import_without_overwrite(&db, &path, None).unwrap();
    let second = import_without_overwrite(&db, &path, None).unwrap();

    assert_eq!(first[0].kind, ImportKind::Macro);
    assert_eq!(first[0].outcome.as_ref().unwrap().key(), "greet");
    assert!(
        matches!(&second[0].outcome, Err(ImportError::NameTaken { .. })),
        "{:?}",
        second[0].outcome
    );
}

#[test]
fn a_preset_name_is_trimmed_and_a_null_one_falls_back_to_the_file_stem() {
    let (dir, _db) = database();
    for (file, body, kind) in [
        (
            "padded.json",
            &br#"{"name": "  Padded  ", "story_string": "{{persona}}"}"#[..],
            ImportKind::Context,
        ),
        (
            "nameless.json",
            br#"{"name": null, "story_string": "{{persona}}"}"#,
            ImportKind::Context,
        ),
        (
            "think.json",
            br#"{"name": null, "prefix": "<think>", "suffix": "</think>"}"#,
            ImportKind::Reasoning,
        ),
        (
            "chat.json",
            br#"{"name": " Chat ", "input_sequence": "<in>", "output_sequence": "<out>"}"#,
            ImportKind::Instruct,
        ),
    ] {
        let path = write(&dir, file, body);

        let parsed = read_file(&path, None, ImportSurface::DesktopApp).unwrap();

        assert_eq!(parsed.kind(), Some(kind), "{file}");
        let expected = match file {
            "padded.json" => "Padded",
            "nameless.json" => "nameless",
            "think.json" => "think",
            _ => "Chat",
        };
        assert_eq!(parsed.items()[0].name(), expected, "{file}");
    }
}
