//! What a missing, taken or blank name of each stored kind is refused with. `admc` prints these
//! messages and the desktop app shows them, so their wording is part of both.

#![expect(
    clippy::unwrap_used,
    reason = "a setup step that fails should panic at its call site"
)]

use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::macros::Macro;
use adamantine_core::persona::{PersonaFile, PersonaId};
use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::worldinfo::WorldBook;
use adamantine_storage::db::Database;
use adamantine_storage::error::Result;
use uuid::Uuid;

const MISSING: Uuid = Uuid::from_u128(0x7);

/// Stores a row of one kind named by the argument.
type Insert = fn(&mut Database, &str) -> Result<()>;
/// Writes a row of one kind under an id, or for a macro a name, that nothing has.
type UpdateMissing = fn(&mut Database) -> Result<()>;

fn database() -> (tempfile::TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data.db"), None).unwrap();
    (dir, db)
}

fn card(name: &str) -> CharacterCard {
    CharacterCard {
        name: name.to_owned(),
        ..CharacterCard::default()
    }
}

fn persona(name: &str) -> PersonaFile {
    PersonaFile {
        name: name.to_owned(),
        persona: String::new(),
    }
}

fn book(name: &str) -> WorldBook {
    WorldBook {
        name: name.to_owned(),
        entries: Vec::new(),
    }
}

fn instruct(name: &str) -> InstructPreset {
    InstructPreset {
        name: name.to_owned(),
        ..InstructPreset::raw()
    }
}

fn context(name: &str) -> ContextPreset {
    ContextPreset {
        name: name.to_owned(),
        story_string: String::new(),
    }
}

fn reasoning(name: &str) -> ReasoningPreset {
    ReasoningPreset {
        name: name.to_owned(),
        ..ReasoningPreset::default()
    }
}

fn stored_macro(name: &str) -> Macro {
    Macro {
        name: name.to_owned(),
        template: String::new(),
    }
}

#[test]
fn each_kind_refuses_a_taken_blank_or_missing_name_in_its_own_words() {
    // A taken name is stored as `Ada` and asked for as ` ADA `: characters and personas name the
    // row that has it, the other kinds the name asked for.
    let cases: [(Insert, UpdateMissing, &str, &str, &str); 8] = [
        (
            |db, name| db.insert_character(&card(name)).map(drop),
            |db| db.update_character(&CharacterId::from_uuid(MISSING), &card("Bea")),
            r#"a character named "Ada" already exists"#,
            "a character needs a name",
            "character not found: 00000000-0000-0000-0000-000000000007",
        ),
        (
            |db, name| db.insert_persona(&persona(name)).map(drop),
            |db| db.update_persona(&PersonaId::from_uuid(MISSING), &persona("Bea"), None),
            r#"a persona named "Ada" already exists"#,
            "a persona needs a name",
            "persona not found: 00000000-0000-0000-0000-000000000007",
        ),
        (
            |db, name| db.insert_worldbook(&book(name)).map(drop),
            |db| db.save_worldbook(MISSING, &book("Bea")),
            r#"a World book named "ADA" already exists"#,
            "a World book needs a name",
            "World book not found: 00000000-0000-0000-0000-000000000007",
        ),
        (
            |db, name| db.insert_system_prompt(Uuid::new_v4(), name, ""),
            |db| db.update_system_prompt(MISSING, "Bea", ""),
            r#"a system prompt named "ADA" already exists"#,
            "a system prompt needs a name",
            "system prompt not found: 00000000-0000-0000-0000-000000000007",
        ),
        (
            |db, name| db.insert_preset(Uuid::new_v4(), &instruct(name)),
            |db| db.save_preset(MISSING, &instruct("Bea")),
            r#"another instruct preset is named "ADA""#,
            "the instruct preset needs a name",
            "instruct preset not found: 00000000-0000-0000-0000-000000000007",
        ),
        (
            |db, name| db.insert_preset(Uuid::new_v4(), &context(name)),
            |db| db.save_preset(MISSING, &context("Bea")),
            r#"another context preset is named "ADA""#,
            "the context preset needs a name",
            "context preset not found: 00000000-0000-0000-0000-000000000007",
        ),
        (
            |db, name| db.insert_preset(Uuid::new_v4(), &reasoning(name)),
            |db| db.save_preset(MISSING, &reasoning("Bea")),
            r#"another reasoning preset is named "ADA""#,
            "the reasoning preset needs a name",
            "reasoning preset not found: 00000000-0000-0000-0000-000000000007",
        ),
        (
            |db, name| db.insert_sampling_preset(Uuid::new_v4(), name, &SamplingParams::default()),
            |db| db.save_sampling_preset(MISSING, "Bea", &SamplingParams::default()),
            r#"a sampling preset named "ADA" already exists"#,
            "a sampling preset needs a name",
            "sampling preset not found: 00000000-0000-0000-0000-000000000007",
        ),
    ];
    let (_dir, mut db) = database();
    for (insert, update_missing, taken, blank, missing) in cases {
        insert(&mut db, " Ada ").unwrap();

        assert_eq!(insert(&mut db, " ADA ").unwrap_err().to_string(), taken);
        assert_eq!(insert(&mut db, " \t ").unwrap_err().to_string(), blank);
        assert_eq!(update_missing(&mut db).unwrap_err().to_string(), missing);
    }
}

#[test]
fn a_macro_refuses_a_taken_invalid_or_missing_name_in_its_own_words() {
    let (_dir, db) = database();
    db.insert_macro(&stored_macro("ada")).unwrap();

    for (refused, message) in [
        (
            db.insert_macro(&stored_macro("ADA")),
            r#"a macro named "ADA" already exists"#,
        ),
        (
            db.insert_macro(&stored_macro("")),
            r#""" cannot be a macro name"#,
        ),
        (
            db.update_macro("Bea", &stored_macro("bea")),
            r#"no macro named "Bea""#,
        ),
    ] {
        assert_eq!(refused.unwrap_err().to_string(), message);
    }
}
