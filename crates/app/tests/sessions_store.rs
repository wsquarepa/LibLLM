#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use adamantine_app::sessions_store::{
    SessionStoreError, create_session, delete_session, list_sessions, open_session, rename_session,
};
use adamantine_core::character::CharacterCard;
use adamantine_core::session::{Message, Role, Session};
use adamantine_storage::db::Database;
use tempfile::TempDir;

fn database() -> (TempDir, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("data.db"), None).unwrap();
    (dir, db)
}

fn session_with(character: Option<&str>, messages: &[&str]) -> Session {
    let mut session = Session {
        character: character.map(str::to_owned),
        ..Session::default()
    };
    let mut parent = None;
    for text in messages {
        parent = Some(
            session
                .tree
                .push(parent, Message::new(Role::User, (*text).to_owned())),
        );
    }
    session
}

fn card(name: &str) -> CharacterCard {
    CharacterCard {
        name: name.to_owned(),
        ..CharacterCard::default()
    }
}

#[test]
fn a_created_session_is_blank_and_persisted() {
    let (_dir, mut db) = database();

    let id = create_session(&mut db).unwrap();

    let listed = list_sessions(&db).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert_eq!(listed[0].character, None);
    assert!(db.session_exists(&id).unwrap());
    assert_eq!(open_session(&db, &id).unwrap().tree.node_count(), 0);
}

#[test]
fn created_sessions_get_distinct_ids() {
    let (_dir, mut db) = database();

    let first = create_session(&mut db).unwrap();
    let second = create_session(&mut db).unwrap();

    assert_ne!(first, second);
}

#[test]
fn the_list_is_newest_first() {
    let (_dir, mut db) = database();
    let ids: Vec<String> = (0..3).map(|_| create_session(&mut db).unwrap()).collect();

    let listed: Vec<String> = list_sessions(&db)
        .unwrap()
        .into_iter()
        .map(|summary| summary.id)
        .collect();

    assert_eq!(listed, [ids[2].clone(), ids[1].clone(), ids[0].clone()]);
}

#[test]
fn the_list_names_the_character_by_its_card_name() {
    let (_dir, mut db) = database();
    db.insert_character("alice", &card("Alice the Brave"))
        .unwrap();
    db.insert_session("with-card", &session_with(Some("alice"), &["hi"]))
        .unwrap();

    let listed = list_sessions(&db).unwrap();

    assert_eq!(listed[0].character.as_deref(), Some("Alice the Brave"));
}

#[test]
fn the_list_falls_back_to_the_slug_when_the_card_is_gone() {
    let (_dir, mut db) = database();
    db.insert_session("orphan", &session_with(Some("deleted-card"), &[]))
        .unwrap();

    let listed = list_sessions(&db).unwrap();

    assert_eq!(listed[0].character.as_deref(), Some("deleted-card"));
}

#[test]
fn renaming_trims_and_persists() {
    let (_dir, mut db) = database();
    let id = create_session(&mut db).unwrap();

    rename_session(&db, &id, "  Dragon plans \n").unwrap();

    assert_eq!(list_sessions(&db).unwrap()[0].name, "Dragon plans");
}

#[test]
fn a_rename_survives_the_session_being_saved_again() {
    let (_dir, mut db) = database();
    let id = create_session(&mut db).unwrap();
    rename_session(&db, &id, "Kept").unwrap();

    let session = open_session(&db, &id).unwrap();
    db.save_session(&id, &session).unwrap();

    assert_eq!(list_sessions(&db).unwrap()[0].name, "Kept");
}

#[test]
fn renaming_to_nothing_is_refused_and_changes_nothing() {
    let (_dir, mut db) = database();
    let id = create_session(&mut db).unwrap();
    let before = list_sessions(&db).unwrap()[0].name.clone();

    for blank in ["", "   ", "\t\n"] {
        let error = rename_session(&db, &id, blank).unwrap_err();
        assert!(matches!(error, SessionStoreError::EmptyName), "{error:?}");
    }

    assert_eq!(list_sessions(&db).unwrap()[0].name, before);
}

#[test]
fn renaming_a_missing_session_names_the_id() {
    let (_dir, db) = database();

    let error = rename_session(&db, "missing", "Name").unwrap_err();

    assert!(
        matches!(&error, SessionStoreError::NotFound { id } if id == "missing"),
        "{error:?}"
    );
    assert!(error.to_string().contains("missing"));
}

#[test]
fn deleting_removes_the_session_and_its_messages() {
    let (_dir, mut db) = database();
    db.insert_session("gone", &session_with(None, &["a", "b"]))
        .unwrap();
    let kept = create_session(&mut db).unwrap();

    delete_session(&db, "gone").unwrap();

    let listed = list_sessions(&db).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, kept);
    assert!(matches!(
        open_session(&db, "gone"),
        Err(SessionStoreError::NotFound { .. })
    ));
}

#[test]
fn deleting_a_missing_session_names_the_id() {
    let (_dir, db) = database();

    let error = delete_session(&db, "missing").unwrap_err();

    assert!(
        matches!(&error, SessionStoreError::NotFound { id } if id == "missing"),
        "{error:?}"
    );
}

#[test]
fn opening_returns_the_stored_session() {
    let (_dir, mut db) = database();
    db.insert_session("chat", &session_with(Some("alice"), &["one", "two"]))
        .unwrap();

    let session = open_session(&db, "chat").unwrap();

    assert_eq!(session.tree.node_count(), 2);
    assert_eq!(session.character.as_deref(), Some("alice"));
}

#[test]
fn opening_a_missing_session_names_the_id() {
    let (_dir, db) = database();

    let error = open_session(&db, "missing").unwrap_err();

    assert!(
        matches!(&error, SessionStoreError::NotFound { id } if id == "missing"),
        "{error:?}"
    );
}

#[test]
fn operations_persist_across_reopening_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let id = {
        let mut db = Database::open(&path, None).unwrap();
        let id = create_session(&mut db).unwrap();
        rename_session(&db, &id, "Kept").unwrap();
        id
    };

    let db = Database::open(&path, None).unwrap();

    let listed = list_sessions(&db).unwrap();
    assert_eq!(
        (listed[0].id.as_str(), listed[0].name.as_str()),
        (id.as_str(), "Kept")
    );
}
