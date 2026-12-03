#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::{Path, PathBuf};

use adamantine_app::backup_points::list_backup_points;
use adamantine_app::characters::character_picture;
use adamantine_app::import::{
    BatchEntry, CollisionChoice, CommitError, CommitRow, ImportError, ImportItem, ImportKind,
    ImportSurface, ItemResult, Resolution, StoredNames, Taken, commit, find_by_name,
    import_without_overwrite, insert, list_names, read_file, replace, resolve, session_count,
};
use adamantine_app::sessions_store::{NewChat, create_chat, create_session_with, open_session};
use adamantine_app::theme_store::ThemeStore;
use adamantine_core::config::BackupConfig;
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::persona::PersonaFile;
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
    read_file(path, None, ImportSurface::DesktopApp).map(|parsed| parsed.kind())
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
fn a_preset_json_is_not_a_character_card() {
    let dir = tempfile::tempdir().unwrap();
    let preset = write(
        &dir,
        "ChatML.json",
        br#"{"name": "ChatML", "input_sequence": "<|im_start|>user", "output_sequence": "<|im_start|>assistant"}"#,
    );

    let error = detected_kind(&preset).unwrap_err();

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

    assert_eq!(parsed.kind(), ImportKind::CharacterCard);
    let [ImportItem::CharacterCard { card, picture }] = parsed.items() else {
        panic!("expected one card, got {:?}", parsed.items());
    };
    assert_eq!(card.name, "Ada");
    assert_eq!(picture.as_deref(), Some(original.as_slice()));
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

    assert_eq!(parsed.kind(), ImportKind::CharacterCard);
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
fn a_cards_preview_counts_its_greetings_and_a_world_books_its_entries() {
    let dir = tempfile::tempdir().unwrap();
    let previews = [
        (
            "none.json",
            r#"{"spec": "chara_card_v2", "data": {"name": "None", "description": "d"}}"#,
            "0 greetings",
        ),
        (
            "one.json",
            r#"{"spec": "chara_card_v2", "data": {"name": "One", "first_mes": "Hi"}}"#,
            "1 greeting",
        ),
        (
            "three.json",
            r#"{"spec": "chara_card_v2", "data": {"name": "Three", "first_mes": "Hi",
                "alternate_greetings": ["Hello", "Hey"]}}"#,
            "3 greetings",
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
fn a_name_that_produces_an_empty_slug_is_rejected_for_a_slug_keyed_kind() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "日本.txt", b"text");

    let error = read_file(&path, Some(ImportKind::Persona), ImportSurface::DesktopApp).unwrap_err();

    assert!(
        matches!(error, ImportError::NameWithoutKey { ref name, .. } if name == "日本"),
        "{error:?}"
    );
}

#[test]
fn a_system_prompt_is_keyed_by_uuid_so_a_name_without_a_slug_is_stored() {
    let (dir, db) = database();
    let path = write(&dir, "日本.txt", b"text");

    let stored = insert(&db, &only_item(&path, Some(ImportKind::SystemPrompt))).unwrap();

    assert_eq!(stored.name(), "日本");
    assert_eq!(
        find_by_name(&db, ImportKind::SystemPrompt, "日本").unwrap(),
        Some(stored)
    );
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

#[test]
fn an_inserted_item_is_found_by_name_case_insensitively_and_listed() {
    let (dir, db) = database();
    let path = write(&dir, "ada.json", br#"{"name": "Ada", "description": "d"}"#);

    let stored = insert(&db, &only_item(&path, None)).unwrap();

    let found = find_by_name(&db, ImportKind::CharacterCard, "ADA")
        .unwrap()
        .expect("found by name");
    assert_eq!(found, stored);
    assert_eq!(found.name(), "Ada");
    assert_eq!(
        find_by_name(&db, ImportKind::WorldBook, "Ada").unwrap(),
        None
    );
    assert_eq!(list_names(&db, ImportKind::CharacterCard).unwrap(), ["Ada"]);
}

#[test]
fn every_kind_lists_the_names_it_stores() {
    let (dir, db) = database();
    let card = write(&dir, "card.json", br#"{"name": "Ada", "description": "d"}"#);
    let book = write(&dir, "Lore.json", br#"{"entries": {}}"#);
    let text = write(&dir, "Muse.txt", b"text");
    insert(&db, &only_item(&card, None)).unwrap();
    insert(&db, &only_item(&book, None)).unwrap();
    insert(&db, &only_item(&text, Some(ImportKind::Persona))).unwrap();
    insert(&db, &only_item(&text, Some(ImportKind::SystemPrompt))).unwrap();

    assert_eq!(list_names(&db, ImportKind::CharacterCard).unwrap(), ["Ada"]);
    assert_eq!(list_names(&db, ImportKind::WorldBook).unwrap(), ["Lore"]);
    assert_eq!(list_names(&db, ImportKind::Persona).unwrap(), ["Muse"]);
    assert!(
        list_names(&db, ImportKind::SystemPrompt)
            .unwrap()
            .contains(&"Muse".to_owned())
    );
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
            character: stored.key(),
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .unwrap();

    let found = find_by_name(&db, ImportKind::CharacterCard, "ada")
        .unwrap()
        .unwrap();
    replace(&mut db, &found, &only_item(&json, None)).unwrap();

    let card = db.load_character(stored.key()).unwrap();
    assert_eq!(card.name, "ada");
    assert_eq!(card.description, "Replaced definition");
    assert_eq!(character_picture(&db, stored.key()).unwrap(), None);
    assert_eq!(
        open_session(&db, &session).unwrap().character.as_deref(),
        Some(stored.key())
    );
}

#[test]
fn every_other_kind_replaces_a_stored_item_in_place() {
    let (dir, mut db) = database();
    let old_book = write(&dir, "Lore.json", br#"{"entries": {}}"#);
    let new_book = write(
        &dir,
        "new.json",
        br#"{"name": "LORE", "entries": {"0": {"key": ["k"], "content": "c"}}}"#,
    );
    let old_text = write(&dir, "Muse.txt", b"old");
    let new_text = write(&dir, "muse .txt", b"new");

    let book = insert(&db, &only_item(&old_book, None)).unwrap();
    replace(&mut db, &book, &only_item(&new_book, None)).unwrap();
    let stored = db
        .get_worldbook(uuid::Uuid::parse_str(book.key()).unwrap())
        .unwrap();
    assert_eq!((stored.name.as_str(), stored.entries.len()), ("LORE", 1));

    let persona = insert(&db, &only_item(&old_text, Some(ImportKind::Persona))).unwrap();
    replace(
        &mut db,
        &persona,
        &only_item(&new_text, Some(ImportKind::Persona)),
    )
    .unwrap();
    let stored = db.load_persona(persona.key()).unwrap();
    assert_eq!(
        (stored.name.as_str(), stored.persona.as_str()),
        ("muse", "new")
    );

    let prompt = insert(&db, &only_item(&old_text, Some(ImportKind::SystemPrompt))).unwrap();
    replace(
        &mut db,
        &prompt,
        &only_item(&new_text, Some(ImportKind::SystemPrompt)),
    )
    .unwrap();
    let stored = db
        .load_system_prompt(prompt.key().parse().unwrap())
        .unwrap();
    assert_eq!(
        (stored.name.as_str(), stored.content.as_str()),
        ("muse", "new")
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
    assert_eq!(db.load_persona(persona.key()).unwrap().persona, "text");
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
    assert_eq!(db.load_character("ada").unwrap().description, "first");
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

fn store_card(dir: &TempDir, db: &Database, file: &str, name: &str) {
    let card = format!(r#"{{"name": "{name}", "description": "d"}}"#);
    insert(db, &only_item(&write(dir, file, card.as_bytes()), None)).unwrap();
}

#[test]
fn a_name_that_shares_a_stored_items_key_is_taken() {
    let (dir, db) = database();
    store_card(&dir, &db, "ada.json", "Ada Lovelace");
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[entry(
            ImportKind::CharacterCard,
            "Ada-Lovelace",
            CollisionChoice::Rename,
        )],
        &names,
    );

    assert_eq!(resolutions, [renamed("Ada-Lovelace (2)")]);
}

#[test]
fn a_name_that_shares_an_earlier_rows_key_is_taken() {
    let (dir, db) = database();
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[
            entry(ImportKind::Persona, "Ada Lovelace", CollisionChoice::Rename),
            entry(ImportKind::Persona, "ada_lovelace!", CollisionChoice::Skip),
            entry(ImportKind::Persona, "Ada-Lovelace", CollisionChoice::Rename),
        ],
        &names,
    );

    assert_eq!(
        resolutions,
        [
            stored("Ada Lovelace"),
            skipped(Taken::ByEarlierRow),
            renamed_in_batch("Ada-Lovelace (2)"),
        ]
    );
}

#[test]
fn rename_passes_over_a_suffix_whose_key_a_stored_item_has() {
    let (dir, db) = database();
    store_card(&dir, &db, "a.json", "Ada");
    store_card(&dir, &db, "b.json", "Ada 2");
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
        stored.key(),
        include_bytes!("../../cli/tests/fixtures/ada-card.png"),
    )
    .unwrap();
    let session = create_session_with(&mut db, Some(stored.key())).unwrap();

    replace(
        &mut db,
        &stored,
        &only_item(&write(&dir, "dana.txt", b"new"), Some(ImportKind::Persona)),
    )
    .unwrap();

    let persona = db.load_persona(stored.key()).unwrap();
    assert_eq!(
        (persona.name.as_str(), persona.persona.as_str()),
        ("dana", "new")
    );
    assert_eq!(db.load_persona_picture(stored.key()).unwrap(), None);
    assert_eq!(db.load_persona_picture_key(stored.key()).unwrap(), None);
    assert_eq!(
        open_session(&db, &session).unwrap().persona.as_deref(),
        Some(stored.key())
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
    db.insert_session(&session, &Session::default()).unwrap();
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
    store_card(&dir, &db, "ada.json", "Ada");
    store_card(&dir, &db, "bob.json", "Bob");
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
            character: "ada",
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .unwrap();
    create_chat(
        &mut db,
        &NewChat {
            character: "ada",
            persona: Some(dana.key()),
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .unwrap();
    // A group chat led by Bob with Ada in its cast, and a book attached.
    let group = Session {
        character: Some("bob".to_owned()),
        characters: vec![
            CharacterAttachment::new("bob"),
            CharacterAttachment::new("ada"),
        ],
        worldbooks: vec![uuid::Uuid::parse_str(lore.key()).unwrap()],
        ..Session::default()
    };
    db.insert_session(&generate_session_id(), &group).unwrap();
    // A session links Roleplay when it has a character, a group chat included, and Assistant
    // otherwise.
    let solo = Session {
        character: Some("bob".to_owned()),
        characters: vec![CharacterAttachment::new("bob")],
        ..Session::default()
    };
    db.insert_session(&generate_session_id(), &solo).unwrap();
    db.insert_session(&generate_session_id(), &Session::default())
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
    let card = db.load_character(ada.key()).unwrap();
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
    assert_eq!(db.load_character(ada.key()).unwrap().description, "d");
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

#[test]
fn a_name_is_taken_exactly_when_find_by_name_finds_it_even_where_a_key_is_not_its_names_slug() {
    let (dir, db) = database();
    let renamed_since = PersonaFile {
        name: "Dana".to_owned(),
        persona: String::new(),
    };
    db.insert_persona("muse", &renamed_since).unwrap();
    let names = StoredNames::read(&db, &ThemeStore::new(dir.path(), &[])).unwrap();

    let resolutions = resolve(
        &[
            entry(ImportKind::Persona, "Dana", CollisionChoice::Rename),
            entry(ImportKind::Persona, "Muse", CollisionChoice::Rename),
        ],
        &names,
    );

    assert!(
        find_by_name(&db, ImportKind::Persona, "Dana")
            .unwrap()
            .is_none()
    );
    assert!(
        find_by_name(&db, ImportKind::Persona, "Muse")
            .unwrap()
            .is_some()
    );
    assert_eq!(resolutions, [stored("Dana"), renamed("Muse (2)")]);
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
fn a_commit_stores_a_macro_and_replaces_one_in_place() {
    let (dir, mut db) = database();
    insert(&db, &macro_item(&dir, "Greet", "old")).unwrap();

    let (committed, outcomes) = commit_rows(
        &dir,
        &mut db,
        vec![
            CommitRow {
                item: macro_item(&dir, "GREET", "new {{1}}"),
                replaces: true,
            },
            CommitRow {
                item: macro_item(&dir, "Bye", "bye"),
                replaces: false,
            },
        ],
    );

    committed.unwrap();
    assert_eq!(outcomes, [Ok(()), Ok(())]);
    assert_eq!(list_backup_points(dir.path(), None).unwrap().len(), 1);
    let stored: Vec<_> = adamantine_app::macros::list(&db)
        .unwrap()
        .into_iter()
        .map(|stored| (stored.name, stored.template))
        .collect();
    assert_eq!(
        stored,
        [
            ("Bye".to_owned(), "bye".to_owned()),
            ("GREET".to_owned(), "new {{1}}".to_owned())
        ]
    );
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
