//! World books: the Library's list, details and its switch that attaches a book to every session,
//! rename, duplicate, delete, import and export; the editor with its entry list and form; the
//! composer's World books chip and its menu; and what attached books send with a turn.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::import::{CollisionChoice, ImportKind};
use adamantine_app::sessions_store;
use adamantine_core::config::{Config, SummarizationConfig};
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::session::{Message, Role, Session};
use adamantine_core::worldinfo::{Entry, WorldBook};
use adamantine_gui::app_view::{AppView, FEEDBACK_REVEAL_SELECTOR, FeedbackText};
use adamantine_gui::composer_chips::{
    ACTIVE_ENTRIES_SELECTOR, CHECKED_CHOICE_SELECTOR, ChipKind, WORLD_BOOK_NEW_SELECTOR,
    WORLD_BOOKS_CHIP_SELECTOR, active_entry_open_selector, world_book_edit_selector,
    world_book_every_session_selector, world_book_option_selector,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR, CONFIRM_ERROR_SELECTOR,
    UNSAVED_DISCARD_SELECTOR, UNSAVED_SAVE_SELECTOR,
};
use adamantine_gui::import_view::{collision_option_selector, collision_select_selector};
use adamantine_gui::keyboard::{
    DUPLICATE_ITEM_KEYS, EXPAND_FIELD_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS,
};
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::editor::{
    EDITOR_CANCEL_SELECTOR, EDITOR_ERROR_SELECTOR, EDITOR_NAME_ERROR_SELECTOR,
    EDITOR_NAME_SELECTOR, EDITOR_SAVE_SELECTOR,
};
use adamantine_gui::library::importing::IMPORT_BACK_SELECTOR;
use adamantine_gui::library::item_details::{WORLD_BOOK_GLOBAL_SELECTOR, WORLD_BOOK_NOTE_SELECTOR};
use adamantine_gui::library::row_list::RENAME_ERROR_SELECTOR;
use adamantine_gui::library::world_book_editor::{
    ENTRY_BACK_SELECTOR, ENTRY_CASE_SELECTOR, ENTRY_CONSTANT_SELECTOR, ENTRY_CONTENT_SELECTOR,
    ENTRY_DEPTH_ERROR_SELECTOR, ENTRY_DEPTH_SELECTOR, ENTRY_ENABLED_SELECTOR,
    ENTRY_EXPAND_SELECTOR, ENTRY_FILTER_SELECTOR, ENTRY_HINT_SELECTOR, ENTRY_KEYS_SELECTOR,
    ENTRY_NO_MATCHES_SELECTOR, ENTRY_ORDER_ERROR_SELECTOR, ENTRY_ORDER_SELECTOR,
    ENTRY_SECONDARY_KEYS_SELECTOR, ENTRY_SELECTIVE_SELECTOR, ENTRY_TITLE_SELECTOR, EditorPart,
    NEW_ENTRY_SELECTOR, WorldBookEditor, entry_remove_selector, entry_row_selector,
    key_chip_selector,
};
use adamantine_gui::library::{
    BACK_SELECTOR as LIBRARY_BACK_SELECTOR, CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR, Kind,
    LIBRARY_SELECTOR, NEW_SELECTOR as LIBRARY_NEW_SELECTOR, object_selector, rail_selector,
};
use adamantine_gui::ordered_list::row_selector as ordered_row_selector;
use adamantine_gui::sidebar::row_selector;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use adamantine_storage::ObjectKind;
use adamantine_storage::db::Database;
use gpui::{
    Entity, KeyUpEvent, Keystroke, Modifiers, Pixels, ScrollDelta, ScrollEvent, Size,
    TestAppContext, VisualTestContext, point, px, size,
};
use serde_json::json;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::support::*;

const WORLD_BOOK: ImportKind = ImportKind::Object(ObjectKind::Worldbook);

/// An entry whose content always reaches the prompt. Built from JSON so that fields the entry
/// gains with their defaults leave these tests alone.
fn entry(content: &str, enabled: bool) -> Entry {
    serde_json::from_value(json!({
        "keys": [],
        "secondary_keys": [],
        "selective": false,
        "content": content,
        "constant": true,
        "enabled": enabled,
        "order": 10,
        "depth": 4,
        "case_sensitive": false,
    }))
    .expect("the entry is valid")
}

fn store_book(db: &Database, name: &str, entries: Vec<Entry>) -> Uuid {
    db.insert_worldbook(&WorldBook {
        name: name.to_owned(),
        entries,
    })
    .expect("the book is stored")
}

/// Stores a session with Ada as its character and `worldbooks` attached, named `name`.
fn store_session(db: &mut Database, name: &str, worldbooks: Vec<Uuid>) -> String {
    store_chat(db, name, worldbooks, &[])
}

/// [`store_session`] holding `messages`, a branch in the order given.
fn store_chat(
    db: &mut Database,
    name: &str,
    worldbooks: Vec<Uuid>,
    messages: &[(Role, &str)],
) -> String {
    let mut session = Session {
        characters: vec![CharacterAttachment::new(character_id(ADA_NAME))],
        worldbooks,
        ..Session::default()
    };
    let mut parent = None;
    for (role, text) in messages {
        parent = Some(
            session
                .tree
                .push(parent, Message::new(*role, (*text).to_owned())),
        );
    }
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &session, None)
        .expect("session is stored");
    sessions_store::rename_session(db, &id, name).expect("session is renamed");
    id
}

/// The books the tests share: "Alpha" with three entries, two of them enabled, attached to the
/// session `with_alpha`; "beta" with one entry; "Coastline" with none. The session `without`
/// attaches nothing.
struct Books {
    alpha: Uuid,
    beta: Uuid,
    coastline: Uuid,
    with_alpha: String,
    without: String,
}

/// The text of Alpha's first entry, which reaches the prompt whenever Alpha applies.
const ALPHA_LORE: &str = "ALPHA-ONE";

fn world_books_startup() -> (Startup, Books) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ADA_CARD);
    let alpha = store_book(
        &db,
        "Alpha",
        vec![
            entry(ALPHA_LORE, true),
            entry("ALPHA-TWO", false),
            entry("ALPHA-THREE", true),
        ],
    );
    let beta = store_book(&db, "beta", vec![entry("BETA-ONLY", true)]);
    let coastline = store_book(&db, "Coastline", Vec::new());
    let with_alpha = store_session(&mut db, "With Alpha", vec![alpha]);
    let without = store_session(&mut db, "Without books", Vec::new());
    drop(db);
    let books = Books {
        alpha,
        beta,
        coastline,
        with_alpha,
        without,
    };
    (launch::acquire(&Target::explicit(&dir)), books)
}

fn show_world_books(visual: &mut VisualTestContext) {
    click(visual, leak(rail_selector(Kind::WorldBook)));
}

fn book_row(id: Uuid) -> &'static str {
    leak(object_selector(Kind::WorldBook, id))
}

#[gpui::test]
async fn the_world_book_list_is_in_name_order_filtered_and_driven_by_the_keyboard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);

    assert_eq!(
        row_labels(&view, &visual),
        [
            "Alpha, 3 entries, 2 enabled",
            "beta, 1 entry, 1 enabled",
            "Coastline, 0 entries, 0 enabled"
        ]
    );
    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "COAST");
    assert_eq!(
        row_labels(&view, &visual),
        ["Coastline, 0 entries, 0 enabled"]
    );
    press(&mut visual, "ctrl-a backspace");

    click(&mut visual, book_row(books.alpha));
    assert_eq!(selected_row(&view, &visual), Some(books.alpha));
    press(&mut visual, "down");
    assert_eq!(selected_row(&view, &visual), Some(books.beta));
    press(&mut visual, "down");
    assert_eq!(selected_row(&view, &visual), Some(books.coastline));
    press(&mut visual, "up up");
    assert_eq!(selected_row(&view, &visual), Some(books.alpha));
}

fn global_entries() -> Vec<String> {
    saved_config().worldbooks
}

fn chats_with(book: Uuid) -> usize {
    stored_database()
        .count_sessions_with_worldbook(book)
        .expect("the attachments are counted")
}

/// Opens the Library on the World books from the chat, flips the switch of `book` and closes it.
fn flip_global_switch(visual: &mut VisualTestContext, book: Uuid) {
    press_library_button(visual);
    show_world_books(visual);
    click(visual, book_row(book));
    click(visual, WORLD_BOOK_GLOBAL_SELECTOR);
    press(visual, "escape");
}

#[gpui::test]
async fn attaching_a_book_to_every_chat_reaches_another_chat_and_detaching_keeps_a_chats_own(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    click_row(&mut visual, &books.without);

    flip_global_switch(&mut visual, books.alpha);
    assert_eq!(global_entries(), [books.alpha.to_string()]);
    assert_eq!(
        chats_with(books.alpha),
        1,
        "the session's own attachment stays"
    );
    send_message(&view, &mut visual, "Hello");

    flip_global_switch(&mut visual, books.alpha);
    assert!(global_entries().is_empty());
    send_message(&view, &mut visual, "Again");
    click_row(&mut visual, &books.with_alpha);
    send_message(&view, &mut visual, "Hello");

    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 3);
    assert!(prompts[0].contains(ALPHA_LORE), "{}", prompts[0]);
    assert!(!prompts[1].contains(ALPHA_LORE), "{}", prompts[1]);
    assert!(prompts[2].contains(ALPHA_LORE), "{}", prompts[2]);
}

#[gpui::test]
async fn an_exported_conversation_names_a_book_attached_to_every_chat_just_before(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let hello = [(Role::User, "Hello")];
    let chat = store_chat(&mut stored_database(), "Talk", Vec::new(), &hello);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = out.path().join("conversation.md");

    flip_global_switch(&mut visual, books.alpha);
    right_click(&mut visual, leak(row_selector(&chat)));
    keys(&mut visual, "down down right down enter");
    settle_stored_work(&mut visual);
    answer_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |_| file.exists());

    let written = std::fs::read_to_string(&file).expect("the file is written");
    assert!(written.contains("Alpha"), "{written}");
}

fn stored_book(id: Uuid) -> WorldBook {
    stored_database()
        .get_worldbook(id)
        .expect("the book is stored")
}

fn contents(book: &WorldBook) -> Vec<String> {
    book.entries
        .iter()
        .map(|entry| entry.content.clone())
        .collect()
}

#[gpui::test]
async fn a_duplicate_takes_the_next_free_copy_name_and_no_attachments(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    store_book(&stored_database(), "alpha (COPY)", Vec::new());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.alpha));

    press(&mut visual, DUPLICATE_ITEM_KEYS);

    let copy = selected_row(&view, &visual).expect("the copy is selected");
    assert_ne!(copy, books.alpha);
    assert_eq!(stored_book(copy).name, "Alpha (copy 2)");
    assert_eq!(
        contents(&stored_book(copy)),
        contents(&stored_book(books.alpha))
    );
    assert_eq!(chats_with(copy), 0);
    assert_eq!(chats_with(books.alpha), 1);

    click(&mut visual, book_row(books.alpha));
    click(&mut visual, action(Kind::WorldBook, Act::Duplicate));
    assert_eq!(
        row_labels(&view, &visual),
        [
            "Alpha, 3 entries, 2 enabled",
            "Alpha (copy 2), 3 entries, 2 enabled",
            "Alpha (copy 3), 3 entries, 2 enabled",
            "alpha (COPY), 0 entries, 0 enabled",
            "beta, 1 entry, 1 enabled",
            "Coastline, 0 entries, 0 enabled"
        ]
    );
}

/// Saves a configuration that attaches `books` to every session.
fn attach_to_every_chat(books: &[Uuid]) {
    adamantine_config::save(&Config {
        worldbooks: books.iter().map(Uuid::to_string).collect(),
        ..Config::default()
    })
    .expect("config is saved");
}

#[gpui::test]
async fn renaming_a_book_keeps_its_attachments_and_refuses_a_name_taken_in_any_capitalisation(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    attach_to_every_chat(&[books.alpha]);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.alpha));

    press(&mut visual, "f2");
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "BETA");
    activate_focused(&mut visual);

    assert!(rendered(&mut visual, RENAME_ERROR_SELECTOR).is_some());
    assert_eq!(
        rename_error(&view, &visual).as_deref(),
        Some("a World book named \"BETA\" already exists")
    );
    assert_eq!(stored_book(books.alpha).name, "Alpha");
    press(&mut visual, "escape");
    assert_eq!(rename_error(&view, &visual), None);
    assert!(!library_closed(&view, &visual));

    press(&mut visual, "f2");
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Middle Earth");
    activate_focused(&mut visual);

    assert_eq!(stored_book(books.alpha).name, "Middle Earth");
    assert_eq!(selected_row(&view, &visual), Some(books.alpha));
    assert_eq!(chats_with(books.alpha), 1);
    assert_eq!(global_entries(), [books.alpha.to_string()]);
    assert_eq!(
        row_labels(&view, &visual),
        [
            "beta, 1 entry, 1 enabled",
            "Coastline, 0 entries, 0 enabled",
            "Middle Earth, 3 entries, 2 enabled"
        ]
    );
    press(&mut visual, "up");
    assert_eq!(
        selected_row(&view, &visual),
        Some(books.coastline),
        "the list has the keyboard again"
    );
}

#[gpui::test]
async fn an_editor_opened_before_a_rename_is_stored_starts_from_the_new_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.alpha));
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, "f2");
    press_unsettled(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Middle Earth");
    press_unsettled(&mut visual, "enter");

    click_unsettled(&mut visual, action(Kind::WorldBook, Act::Edit));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    assert!(editor_open(&view, &visual));
    save(&mut visual);

    assert_eq!(stored_book(books.alpha).name, "Middle Earth");
}

/// The books the session `session` attaches itself, in the order it attached them.
fn attached_books(session: &str) -> Vec<Uuid> {
    sessions_store::open_session(&stored_database(), session)
        .expect("the session opens")
        .worldbooks
}

#[gpui::test]
async fn deleting_a_book_asks_with_its_counts_and_removes_it_from_every_chat_and_the_configuration(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, books) = world_books_startup();
    let both = {
        let mut db = stored_database();
        store_session(&mut db, "Alpha again", vec![books.alpha]);
        store_session(&mut db, "Both", vec![books.alpha, books.beta])
    };
    attach_to_every_chat(&[books.beta, books.alpha]);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.alpha));

    press(&mut visual, "delete");

    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Delete World book",
            body: "Delete the World book \"Alpha\"? Attached to 3 sessions and to every session; it is \
                   removed from them. This cannot be undone."
                .into(),
        })
    );
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        stored_book(books.alpha).name,
        "Alpha",
        "Cancel has the focus"
    );

    click(&mut visual, action(Kind::WorldBook, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        row_labels(&view, &visual),
        [
            "beta, 1 entry, 1 enabled",
            "Coastline, 0 entries, 0 enabled"
        ]
    );
    assert_eq!(chats_with(books.alpha), 0);
    assert!(attached_books(&books.with_alpha).is_empty());
    assert_eq!(attached_books(&both), [books.beta]);
    assert_eq!(global_entries(), [books.beta.to_string()]);
    assert!(!library_closed(&view, &visual));
}

#[gpui::test]
async fn after_deleting_the_last_book_the_keys_still_reach_the_library(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let only = store_book(&db, "Only", Vec::new());
    drop(db);
    let startup = launch::acquire(&Target::explicit(&dir));
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(only));
    press(&mut visual, "delete");

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    press(&mut visual, NEW_ITEM_KEYS);
    assert!(editor_open(&view, &visual));
}

#[gpui::test]
async fn a_configuration_that_cannot_be_read_after_a_delete_is_reported_in_the_confirmation(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, books) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.alpha));
    press(&mut visual, "delete");
    std::fs::write(adamantine_config::config_path(), "worldbooks = [")
        .expect("the config is overwritten");
    let cancel = bounds_of(&mut visual, CONFIRM_CANCEL_SELECTOR);

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(
        bounds_of(&mut visual, CONFIRM_CANCEL_SELECTOR).top(),
        cancel.top()
    );
    assert!(rendered(&mut visual, CONFIRM_ERROR_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    let reported = shown.borrow().last().map(|text| match text {
        FeedbackText::Report { title, body } => (*title, body.to_string()),
        other => panic!("not a report: {other:?}"),
    });
    let (title, body) = reported.expect("the failure is reported");
    assert_eq!(title, "Delete World book");
    assert!(
        body.starts_with(
            "the World book was deleted, but config.toml could not be checked or updated to \
             stop attaching it to every session: failed to parse"
        ),
        "{body}"
    );
    assert_eq!(chats_with(books.alpha), 0);
    assert!(
        stored_database()
            .find_worldbook("Alpha")
            .expect("the books are read")
            .is_none()
    );

    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ERROR_SELECTOR), None);
    assert!(!library_closed(&view, &visual));
}

#[gpui::test]
async fn each_book_row_has_a_context_menu_by_pointer_and_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);

    right_click(&mut visual, book_row(books.beta));
    assert_eq!(menu_row(&view, &visual), Some(books.beta));
    assert_eq!(selected_row(&view, &visual), Some(books.beta));
    press(&mut visual, "escape");
    assert_eq!(menu_row(&view, &visual), None);
    assert!(!library_closed(&view, &visual));

    press(&mut visual, "shift-f10");
    assert_eq!(menu_row(&view, &visual), Some(books.beta));
    press(&mut visual, "down down down");
    activate_focused(&mut visual);
    assert_eq!(menu_row(&view, &visual), None);
    assert!(
        row_labels(&view, &visual).contains(&"beta (copy), 1 entry, 1 enabled".to_owned()),
        "{:?}",
        row_labels(&view, &visual)
    );

    right_click(&mut visual, book_row(books.beta));
    press(&mut visual, "down down");
    activate_focused(&mut visual);
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Gamma");
    activate_focused(&mut visual);
    assert_eq!(stored_book(books.beta).name, "Gamma");

    right_click(&mut visual, book_row(books.beta));
    press(&mut visual, "up");
    activate_focused(&mut visual);
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
}

#[gpui::test]
async fn a_narrow_library_shows_a_books_details_on_enter(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, NARROW_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.alpha));
    assert!(rendered(&mut visual, WORLD_BOOK_GLOBAL_SELECTOR).is_some());

    press(&mut visual, "escape");

    assert!(rendered(&mut visual, WORLD_BOOK_GLOBAL_SELECTOR).is_none());
    assert_eq!(selected_row(&view, &visual), Some(books.alpha));
    press(&mut visual, "enter");
    assert!(rendered(&mut visual, WORLD_BOOK_GLOBAL_SELECTOR).is_some());
}

#[gpui::test]
async fn a_switch_that_cannot_save_the_configuration_says_why_beside_it_until_it_saves(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.alpha));
    std::fs::write(adamantine_config::config_path(), "worldbooks = [")
        .expect("the config is overwritten");

    for width in [WIDE_WINDOW, NARROW_WINDOW] {
        visual.simulate_resize(size(px(width), px(720.)));
        click(&mut visual, WORLD_BOOK_GLOBAL_SELECTOR);

        assert!(rendered(&mut visual, WORLD_BOOK_NOTE_SELECTOR).is_some());
        let note = list_note(&view, &visual);
        assert!(
            note.as_deref()
                .is_some_and(|note| note.starts_with("failed to parse")),
            "{note:?}"
        );
    }

    std::fs::remove_file(adamantine_config::config_path()).expect("the config is removed");
    click(&mut visual, WORLD_BOOK_GLOBAL_SELECTOR);

    assert_eq!(rendered(&mut visual, WORLD_BOOK_NOTE_SELECTOR), None);
    assert_eq!(global_entries(), [books.alpha.to_string()]);
}

#[gpui::test]
async fn a_switch_that_fails_once_its_book_is_off_the_screen_says_so_in_a_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, books) = world_books_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    for (width, away) in [
        (NARROW_WINDOW, LIBRARY_BACK_SELECTOR),
        (WIDE_WINDOW, book_row(books.beta)),
        (WIDE_WINDOW, leak(rail_selector(Kind::Macro))),
        (WIDE_WINDOW, LIBRARY_CLOSE_SELECTOR),
    ] {
        shown.borrow_mut().clear();
        visual.simulate_resize(size(px(width), px(720.)));
        show_world_books(&mut visual);
        click(&mut visual, book_row(books.alpha));
        let held = HeldConfigWrite::new();
        click_unsettled(&mut visual, WORLD_BOOK_GLOBAL_SELECTOR);

        click_unsettled(&mut visual, away);
        std::fs::write(adamantine_config::config_path(), "worldbooks = [")
            .expect("the config is overwritten");
        assert!(held.release(), "the switch waited for the config");
        settle_stored_work(&mut visual);

        assert_toast_text(&shown, "Could not attach the World book to every session");
        std::fs::remove_file(adamantine_config::config_path()).expect("the config is removed");
    }
}

/// An entry that activates on `keys`, built from JSON like [`entry`].
fn lore(title: &str, keys: &[&str], content: &str) -> Entry {
    serde_json::from_value(json!({
        "title": title,
        "keys": keys,
        "secondary_keys": [],
        "selective": false,
        "content": content,
        "constant": false,
        "enabled": true,
        "order": 10,
        "depth": 4,
        "case_sensitive": false,
    }))
    .expect("the entry is valid")
}

/// "Atlas", whose three entries show the row labels: titled, keyed only, and neither.
fn store_atlas(db: &Database) -> Uuid {
    store_book(
        db,
        "Atlas",
        vec![
            lore("Harbour", &["harbour", "docks"], "HARBOUR-LORE"),
            lore("", &["lighthouse"], "LIGHTHOUSE-LORE"),
            lore("", &[], "KEYLESS-LORE"),
        ],
    )
}

fn editor_of(view: &Entity<AppView>, visual: &VisualTestContext) -> Entity<WorldBookEditor> {
    library(view, visual).read_with(visual, |library, _| {
        library
            .editor::<WorldBookEditor>()
            .expect("the World book editor is open")
            .clone()
    })
}

fn editor_value<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&WorldBookEditor, &gpui::App) -> T,
) -> T {
    let editor = editor_of(view, visual);
    editor.read_with(visual, read)
}

fn editor_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    library(view, visual).read_with(visual, |library, _| {
        library.editor::<WorldBookEditor>().is_some()
    })
}

fn entry_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    editor_value(view, visual, |editor, cx| editor.entry_labels(cx))
}

fn editor_entries(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<Entry> {
    editor_value(view, visual, |editor, _| editor.entries())
}

fn editor_part(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Option<EditorPart> {
    let editor = editor_of(view, visual);
    visual.update(|window, cx| editor.read(cx).focused_part(window, cx))
}

fn edit_book(visual: &mut VisualTestContext, id: Uuid) {
    click(visual, book_row(id));
    click(visual, action(Kind::WorldBook, Act::Edit));
}

/// Replaces what a field holds without pressing Enter, which a multi-line field takes as a new line.
fn replace_text(visual: &mut VisualTestContext, selector: &'static str, text: &str) {
    click(visual, selector);
    visual.simulate_keystrokes("ctrl-a");
    if text.is_empty() {
        visual.simulate_keystrokes("backspace");
    } else {
        visual.simulate_input(text);
    }
    visual.run_until_parked();
}

fn select_entry(visual: &mut VisualTestContext, index: usize) {
    click(visual, leak(entry_row_selector(index)));
}

#[gpui::test]
async fn edit_opens_the_book_in_place_and_every_field_of_an_entry_is_saved(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);

    click(&mut visual, book_row(atlas));
    click(&mut visual, action(Kind::WorldBook, Act::Edit));

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / Atlas")
    );
    assert_eq!(editor_name(&view, &visual), "Atlas");
    assert_eq!(
        entry_labels(&view, &visual),
        [
            "Harbour, entry 1 of 3",
            "lighthouse, entry 2 of 3",
            "No keys, entry 3 of 3, never activates"
        ]
    );
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        Some(0)
    );

    type_into(&mut visual, ENTRY_TITLE_SELECTOR, "The harbour");
    type_into(&mut visual, ENTRY_KEYS_SELECTOR, "pier");
    replace_text(&mut visual, ENTRY_CONTENT_SELECTOR, "Ships come and go.");
    click(&mut visual, ENTRY_CONSTANT_SELECTOR);
    click(&mut visual, ENTRY_CASE_SELECTOR);
    click(&mut visual, ENTRY_ENABLED_SELECTOR);
    click(&mut visual, ENTRY_SELECTIVE_SELECTOR);
    type_into(&mut visual, ENTRY_SECONDARY_KEYS_SELECTOR, "ships");
    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "6");
    type_into(&mut visual, ENTRY_ORDER_SELECTOR, "-3");
    assert_eq!(stored_book(atlas).entries[0].title, "Harbour");

    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(!editor_open(&view, &visual), "Save leaves the editor");
    let saved = stored_book(atlas);
    assert_eq!(saved.name, "Atlas");
    assert_eq!(saved.entries.len(), 3);
    let first = &saved.entries[0];
    assert_eq!(first.title, "The harbour");
    assert_eq!(first.keys, ["harbour", "docks", "pier"]);
    assert_eq!(first.secondary_keys, ["ships"]);
    assert_eq!(first.content, "Ships come and go.");
    assert!(first.constant && first.case_sensitive && first.selective);
    assert!(!first.enabled);
    assert_eq!((first.depth, first.order), (6, -3));
    assert_eq!(saved.entries[1].keys, ["lighthouse"]);
    assert_eq!(selected_row(&view, &visual), Some(atlas));
    let _ = books;
}

#[gpui::test]
async fn a_book_opens_in_the_editor_from_its_menu_its_row_and_a_double_click(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);

    right_click(&mut visual, book_row(atlas));
    press(&mut visual, "down");
    activate_focused(&mut visual);
    assert!(
        editor_open(&view, &visual),
        "the menu's first entry is Edit"
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(
        !editor_open(&view, &visual),
        "an unchanged draft leaves at once"
    );

    click(&mut visual, book_row(atlas));
    press(&mut visual, "enter");
    assert!(editor_open(&view, &visual), "Enter on the list edits");
    click(&mut visual, EDITOR_CANCEL_SELECTOR);

    double_click(&mut visual, book_row(atlas));
    assert!(editor_open(&view, &visual), "a double click edits");
}

#[gpui::test]
async fn a_name_that_is_empty_or_taken_is_refused_inline_and_nothing_is_stored(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);

    replace_text(&mut visual, EDITOR_NAME_SELECTOR, "");
    let below = bounds_of(&mut visual, ENTRY_FILTER_SELECTOR);
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert_eq!(bounds_of(&mut visual, ENTRY_FILTER_SELECTOR), below);
    assert!(editor_open(&view, &visual));
    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("a World book needs a name")
    );
    assert!(rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_some());
    assert_eq!(
        editor_error(&view, &visual),
        None,
        "the foot is left to other errors"
    );
    assert!(rendered(&mut visual, EDITOR_ERROR_SELECTOR).is_none());
    assert_eq!(stored_book(atlas).name, "Atlas");

    replace_text(&mut visual, EDITOR_NAME_SELECTOR, "BETA");
    assert_eq!(name_error(&view, &visual), None, "typing dismisses it");
    click(&mut visual, EDITOR_SAVE_SELECTOR);

    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("a World book named \"BETA\" already exists")
    );
    assert_eq!(
        editor_part(&view, &mut visual),
        Some(EditorPart::Name),
        "the refusal takes the focus back to the name"
    );
    assert_eq!(stored_book(atlas).name, "Atlas");

    replace_text(&mut visual, EDITOR_NAME_SELECTOR, "Atlas of the coast");
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_book(atlas).name, "Atlas of the coast");
    assert!(
        row_labels(&view, &visual).contains(&"Atlas of the coast, 3 entries, 3 enabled".to_owned()),
        "{:?}",
        row_labels(&view, &visual)
    );
}

#[gpui::test]
async fn new_opens_an_unsaved_draft_with_a_free_name_and_stores_nothing_until_save(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);

    click(&mut visual, LIBRARY_NEW_SELECTOR);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / New World book")
    );
    assert_eq!(editor_name(&view, &visual), "New World book");
    assert!(entry_labels(&view, &visual).is_empty());
    assert_eq!(stored_database().list_worldbooks().expect("books").len(), 3);

    click(&mut visual, NEW_ENTRY_SELECTOR);

    assert_eq!(editor_entries(&view, &visual), [Entry::blank()]);
    assert_eq!(
        entry_labels(&view, &visual),
        ["No keys, entry 1 of 1, never activates"]
    );
    assert_eq!(stored_database().list_worldbooks().expect("books").len(), 3);
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(!editor_open(&view, &visual));
    let saved = stored_database()
        .find_worldbook("new World book")
        .expect("books are read")
        .expect("the draft is stored");
    assert_eq!(stored_book(saved.id).entries, [Entry::blank()]);
    assert_eq!(selected_row(&view, &visual), Some(saved.id));

    press(&mut visual, NEW_ITEM_KEYS);

    assert_eq!(
        editor_name(&view, &visual),
        "New World book 2",
        "the key works in the focused list"
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(
        !editor_open(&view, &visual),
        "an untouched draft leaves at once"
    );
    assert_eq!(stored_database().list_worldbooks().expect("books").len(), 4);
}

#[gpui::test]
async fn leaving_a_changed_draft_by_any_route_asks_first(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);

    for route in [Route::Cancel, Route::Escape, Route::CloseButton] {
        edit_book(&mut visual, atlas);
        type_into(&mut visual, ENTRY_TITLE_SELECTOR, "Changed");

        take_route(&mut visual, route, EDITOR_CANCEL_SELECTOR);
        assert!(guard_open(&mut visual), "{route:?}");

        activate_focused(&mut visual);
        assert!(!guard_open(&mut visual), "Cancel has the focus: {route:?}");
        assert!(editor_open(&view, &visual), "{route:?}");

        take_route(&mut visual, route, EDITOR_CANCEL_SELECTOR);
        press(&mut visual, "escape");
        assert!(!guard_open(&mut visual), "{route:?}");
        assert!(editor_open(&view, &visual), "{route:?}");

        take_route(&mut visual, route, EDITOR_CANCEL_SELECTOR);
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert_eq!(stored_book(atlas).entries[0].title, "Harbour", "{route:?}");
        if matches!(route, Route::CloseButton) {
            assert!(library_closed(&view, &visual));
        } else {
            assert!(!editor_open(&view, &visual), "{route:?}");
        }
    }
}

#[gpui::test]
async fn saving_from_the_guard_stores_the_draft_and_returns_to_the_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    type_into(&mut visual, ENTRY_TITLE_SELECTOR, "Changed");

    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    click(&mut visual, UNSAVED_SAVE_SELECTOR);

    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_book(atlas).entries[0].title, "Changed");
}

fn tied_entry(title: &str, content: &str) -> Entry {
    let mut entry = entry(content, true);
    entry.title = title.to_owned();
    entry
}

#[gpui::test]
async fn reordering_two_entries_with_equal_order_swaps_them_in_the_next_request(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let tie = store_book(
        &stored_database(),
        "Tie",
        vec![
            tied_entry("First", "FIRST-LORE"),
            tied_entry("Second", "SECOND-LORE"),
        ],
    );
    let session = store_session(&mut stored_database(), "Tied", vec![tie]);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    click_row(&mut visual, &session);
    send_message(&view, &mut visual, "Hello");

    press_library_button(&mut visual);
    show_world_books(&mut visual);
    edit_book(&mut visual, tie);
    select_entry(&mut visual, 0);
    press(&mut visual, "alt-down");
    assert_eq!(
        entry_labels(&view, &visual),
        ["Second, entry 1 of 2", "First, entry 2 of 2"]
    );
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        Some(1),
        "the selection follows the moved entry"
    );
    press(&mut visual, SAVE_DRAFT_KEYS);
    press(&mut visual, "escape");
    send_message(&view, &mut visual, "Again");

    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 2);
    let first_leads = |prompt: &str| {
        let position = |lore| {
            prompt
                .find(lore)
                .unwrap_or_else(|| panic!("{lore} is missing from {prompt}"))
        };
        position("FIRST-LORE") < position("SECOND-LORE")
    };
    assert_ne!(
        first_leads(&prompts[0]),
        first_leads(&prompts[1]),
        "{prompts:?}"
    );
}

#[gpui::test]
async fn the_filter_hides_rows_and_the_reorder_keys_while_it_is_not_empty(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    let contents = |view: &Entity<AppView>, visual: &VisualTestContext| -> Vec<String> {
        editor_entries(view, visual)
            .iter()
            .map(|entry| entry.content.clone())
            .collect()
    };
    let original = contents(&view, &visual);

    click(&mut visual, ENTRY_TITLE_SELECTOR);
    press(&mut visual, filter_shortcut());
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Filter));
    type_into_focus(&mut visual, "LIGHT");

    assert_eq!(entry_labels(&view, &visual), ["lighthouse, entry 2 of 3"]);
    select_entry(&mut visual, 1);
    press(&mut visual, "alt-up alt-down");
    assert_eq!(contents(&view, &visual), original, "no move while filtered");

    press(&mut visual, filter_shortcut());
    press(&mut visual, "ctrl-a backspace");
    assert_eq!(entry_labels(&view, &visual).len(), 3);
    select_entry(&mut visual, 1);
    press(&mut visual, "alt-up");
    assert_eq!(
        entry_labels(&view, &visual),
        [
            "lighthouse, entry 1 of 3",
            "Harbour, entry 2 of 3",
            "No keys, entry 3 of 3, never activates"
        ]
    );
}

#[gpui::test]
async fn an_entry_that_never_activates_is_marked_and_still_saves(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    let hint = |view: &Entity<AppView>, visual: &VisualTestContext| {
        editor_value(view, visual, |editor, _| editor.hint())
    };

    assert_eq!(hint(&view, &visual), None);
    select_entry(&mut visual, 2);
    assert!(hint(&view, &visual).is_some_and(|hint| hint.contains("without a key")));
    assert!(rendered(&mut visual, ENTRY_HINT_SELECTOR).is_some());

    click(&mut visual, ENTRY_CONSTANT_SELECTOR);
    assert_eq!(hint(&view, &visual), None);
    assert!(rendered(&mut visual, ENTRY_HINT_SELECTOR).is_none());
    assert_eq!(entry_labels(&view, &visual)[2], "No keys, entry 3 of 3");

    select_entry(&mut visual, 0);
    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "0");
    assert!(hint(&view, &visual).is_some_and(|hint| hint.contains("at depth 0")));
    assert_eq!(
        entry_labels(&view, &visual)[0],
        "Harbour, entry 1 of 3, never activates"
    );

    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_book(atlas).entries[0].depth, 0);
    assert!(stored_book(atlas).entries[2].constant);
}

#[gpui::test]
async fn a_number_that_is_not_one_refuses_the_save_and_keeps_the_last_valid_value(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);

    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "-1");
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(editor_open(&view, &visual));
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Harbour: Depth must be a whole number, 0 or more")
    );
    assert_eq!(editor_entries(&view, &visual)[0].depth, 4);
    type_into(&mut visual, ENTRY_ORDER_SELECTOR, "ten");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Harbour: Depth must be a whole number, 0 or more"),
        "the depth is still not a number"
    );
    assert!(rendered(&mut visual, ENTRY_DEPTH_ERROR_SELECTOR).is_some());
    assert!(
        rendered(&mut visual, ENTRY_ORDER_ERROR_SELECTOR).is_some(),
        "each field's error shows beside the other's"
    );
}

#[gpui::test]
async fn a_number_that_is_not_one_stays_with_its_entry_when_another_is_selected(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "-1");

    select_entry(&mut visual, 1);
    assert!(rendered(&mut visual, ENTRY_DEPTH_ERROR_SELECTOR).is_none());
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(editor_open(&view, &visual), "the save is refused");
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Harbour: Depth must be a whole number, 0 or more")
    );
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        Some(0),
        "the entry holding the text is selected to show it"
    );
    assert!(rendered(&mut visual, ENTRY_DEPTH_ERROR_SELECTOR).is_some());
    assert_eq!(editor_entries(&view, &visual)[0].depth, 4);

    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "6");
    press(&mut visual, SAVE_DRAFT_KEYS);
    wait_until(&mut visual, |visual| !editor_open(&view, visual));
    assert_eq!(stored_book(atlas).entries[0].depth, 6);
}

#[gpui::test]
async fn secondary_keys_are_disabled_while_selective_is_off_and_keep_their_keys(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    let secondary = |view: &Entity<AppView>, visual: &VisualTestContext| {
        editor_entries(view, visual)[0].secondary_keys.clone()
    };

    type_into(&mut visual, ENTRY_SECONDARY_KEYS_SELECTOR, "refused");
    assert!(
        secondary(&view, &visual).is_empty(),
        "the field takes no typing"
    );

    click(&mut visual, ENTRY_SELECTIVE_SELECTOR);
    type_into(&mut visual, ENTRY_SECONDARY_KEYS_SELECTOR, "ships");
    assert_eq!(secondary(&view, &visual), ["ships"]);

    let announced_keys = |visual: &mut VisualTestContext| {
        list_item_labels(visual)
            .into_iter()
            .filter(|label| label.starts_with("Key ships"))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        announced_keys(&mut visual),
        ["Key ships, remove with Delete"]
    );

    click(&mut visual, ENTRY_SELECTIVE_SELECTOR);
    assert_eq!(
        announced_keys(&mut visual),
        ["Key ships"],
        "a disabled chip promises no key"
    );
    let chip = "world-book-entry-secondary-key-0";
    let remove = bounds_of(&mut visual, chip);
    click_at(
        &mut visual,
        point(remove.right() - px(12.), remove.center().y),
        1,
    );
    assert_eq!(secondary(&view, &visual), ["ships"], "Remove is disabled");
    press(&mut visual, "delete");
    assert_eq!(secondary(&view, &visual), ["ships"], "Delete does nothing");

    click(&mut visual, ENTRY_SELECTIVE_SELECTOR);
    click(&mut visual, chip);
    press(&mut visual, "delete");
    assert!(secondary(&view, &visual).is_empty());
}

#[gpui::test]
async fn selective_and_the_first_and_last_key_move_nothing_in_the_smallest_or_a_wide_window(
    cx: &mut TestAppContext,
) {
    const FIELDS: [&str; 6] = [
        ENTRY_TITLE_SELECTOR,
        ENTRY_KEYS_SELECTOR,
        ENTRY_SELECTIVE_SELECTOR,
        ENTRY_SECONDARY_KEYS_SELECTOR,
        ENTRY_CONTENT_SELECTOR,
        ENTRY_DEPTH_SELECTOR,
    ];
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    let places = |visual: &mut VisualTestContext| FIELDS.map(|field| bounds_of(visual, field));

    // The entry with no keys, whose first one is the change. A narrow window shows its form in
    // place of the list, as the focus is in it.
    select_entry(&mut visual, 2);
    click(&mut visual, ENTRY_TITLE_SELECTOR);
    for window in [(1200., 720.), (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)] {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        draw_again(&mut visual);
        let before = places(&mut visual);

        click(&mut visual, ENTRY_SELECTIVE_SELECTOR);
        assert_eq!(places(&mut visual), before, "{window:?}: Selective on");
        type_into(&mut visual, ENTRY_SECONDARY_KEYS_SELECTOR, "ships");
        assert_eq!(
            places(&mut visual),
            before,
            "{window:?}: first secondary key"
        );
        type_into(&mut visual, ENTRY_KEYS_SELECTOR, "pier");
        assert_eq!(places(&mut visual), before, "{window:?}: first key");

        for chip in [
            key_chip_selector(0),
            "world-book-entry-secondary-key-0".to_owned(),
        ] {
            click(&mut visual, leak(chip));
            press(&mut visual, "delete");
        }
        assert!(editor_entries(&view, &visual)[2].keys.is_empty());
        assert!(editor_entries(&view, &visual)[2].secondary_keys.is_empty());
        assert_eq!(places(&mut visual), before, "{window:?}: last keys removed");
        click(&mut visual, ENTRY_SELECTIVE_SELECTOR);
        assert_eq!(places(&mut visual), before, "{window:?}: Selective off");
    }
}

/// The names of the list items assistive technology is told of.
fn list_item_labels(visual: &mut VisualTestContext) -> Vec<String> {
    visual.simulate_accessibility_activation();
    draw_again(visual);
    let tree = visual
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("the window has an accessibility tree");
    let tree: serde_json::Value = serde_json::from_str(&tree).expect("the tree is JSON");
    let nodes = tree["nodes"].as_object().expect("the tree has nodes");
    nodes
        .values()
        .map(|node| &node["aria"])
        .filter(|aria| aria["role"] == "ListItem")
        .filter_map(|aria| aria["label"].as_str().map(str::to_owned))
        .collect()
}

#[gpui::test]
async fn the_chips_stand_under_their_box_and_tab_reaches_them_after_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);

    let input = bounds_of(&mut visual, ENTRY_KEYS_SELECTOR);
    let chip = bounds_of(&mut visual, leak(key_chip_selector(0)));
    assert!(chip.top() >= input.bottom(), "{chip:?} under {input:?}");

    click(&mut visual, ENTRY_KEYS_SELECTOR);
    press(&mut visual, "tab");
    press(&mut visual, "delete");

    assert_eq!(editor_entries(&view, &visual)[0].keys, ["docks"]);
}

#[gpui::test]
async fn the_hint_and_the_number_errors_each_keep_their_own_place(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    // The entry with no key, which the hint speaks of.
    select_entry(&mut visual, 2);
    click(&mut visual, ENTRY_TITLE_SELECTOR);
    // Measured from the Depth field, as typing lower down scrolls the form.
    let under_depth = |visual: &mut VisualTestContext, selector| {
        bounds_of(visual, selector).origin - bounds_of(visual, ENTRY_DEPTH_SELECTOR).origin
    };

    // Brings a control of the form to the middle of the smallest window, where a click reaches it.
    let show = |visual: &mut VisualTestContext, selector| {
        let field = bounds_of(visual, ENTRY_DEPTH_SELECTOR).center();
        let position = point(field.x, px(MIN_WINDOW_HEIGHT / 2.));
        let by = position.y - bounds_of(visual, selector).center().y;
        visual.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), by)),
            ..ScrollEvent::default()
        });
        draw_again(visual);
    };

    for window in [(1200., 720.), (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)] {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        draw_again(&mut visual);
        show(&mut visual, ENTRY_DEPTH_SELECTOR);
        type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "4");
        type_into(&mut visual, ENTRY_ORDER_SELECTOR, "first");
        assert_eq!(rendered(&mut visual, ENTRY_DEPTH_ERROR_SELECTOR), None);
        let order = under_depth(&mut visual, ENTRY_ORDER_ERROR_SELECTOR);

        type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "-1");
        assert!(rendered(&mut visual, ENTRY_DEPTH_ERROR_SELECTOR).is_some());
        assert_eq!(
            under_depth(&mut visual, ENTRY_ORDER_ERROR_SELECTOR),
            order,
            "{window:?}: the Depth error takes its own place"
        );

        show(&mut visual, ENTRY_CONSTANT_SELECTOR);
        click(&mut visual, ENTRY_CONSTANT_SELECTOR);
        assert_eq!(
            rendered(&mut visual, ENTRY_HINT_SELECTOR),
            None,
            "{window:?}"
        );
        assert_eq!(
            under_depth(&mut visual, ENTRY_ORDER_ERROR_SELECTOR),
            order,
            "{window:?}: the hint leaving moves nothing"
        );
        click(&mut visual, ENTRY_CONSTANT_SELECTOR);
        assert!(rendered(&mut visual, ENTRY_HINT_SELECTOR).is_some());
        show(&mut visual, ENTRY_DEPTH_SELECTOR);
        type_into(&mut visual, ENTRY_ORDER_SELECTOR, "10");
    }
}

#[gpui::test]
async fn key_chips_announce_themselves_and_delete_removes_the_focused_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);

    assert_eq!(
        editor_value(&view, &visual, |editor, cx| editor.key_labels(cx)),
        [
            "Key harbour, remove with Delete",
            "Key docks, remove with Delete"
        ]
    );
    click(&mut visual, leak(key_chip_selector(0)));
    press(&mut visual, "delete");

    assert_eq!(editor_entries(&view, &visual)[0].keys, ["docks"]);

    click(&mut visual, ENTRY_KEYS_SELECTOR);
    type_text(&mut visual, "pier");
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert_eq!(
        stored_book(atlas).entries[0].keys,
        ["docks", "pier"],
        "a key typed and not yet entered is not lost"
    );
}

#[gpui::test]
async fn tab_goes_from_the_name_to_the_entry_list_to_the_form(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);

    click(&mut visual, EDITOR_NAME_SELECTOR);
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Name));
    press(&mut visual, "tab");
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::EntryList));
    press(&mut visual, "tab");
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Form));
    press(&mut visual, "shift-tab");
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::EntryList));
    press(&mut visual, "down");
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        Some(1),
        "Down moves the selection"
    );
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::EntryList));
}

#[gpui::test]
async fn new_entry_and_delete_work_by_button_and_key_without_asking(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    let selected = |view: &Entity<AppView>, visual: &VisualTestContext| {
        editor_value(view, visual, |editor, _| editor.selected_entry())
    };

    click(&mut visual, NEW_ENTRY_SELECTOR);
    assert_eq!(editor_entries(&view, &visual).len(), 4);
    assert_eq!(editor_entries(&view, &visual)[3], Entry::blank());
    assert_eq!(selected(&view, &visual), Some(3));
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Form));

    press(&mut visual, NEW_ITEM_KEYS);
    assert_eq!(editor_entries(&view, &visual).len(), 5);
    assert_eq!(selected(&view, &visual), Some(4));

    select_entry(&mut visual, 4);
    press(&mut visual, "delete");

    assert_eq!(editor_entries(&view, &visual).len(), 4);
    assert_eq!(
        selected(&view, &visual),
        Some(3),
        "the neighbour is selected"
    );
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::EntryList));
    assert!(!guard_open(&mut visual));
}

#[gpui::test]
async fn expand_fills_the_editor_with_the_content_and_escape_returns_to_the_form(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    let expanded = |view: &Entity<AppView>, visual: &VisualTestContext| {
        editor_value(view, visual, |editor, cx| editor.expanded(cx))
    };

    assert_eq!(
        editor_value(&view, &visual, |editor, cx| editor.token_line(cx)),
        Some("≈4 tokens".to_owned())
    );
    replace_text(
        &mut visual,
        ENTRY_CONTENT_SELECTOR,
        "Ships come and go through the harbour.",
    );
    assert_ne!(
        editor_value(&view, &visual, |editor, cx| editor.token_line(cx)),
        Some("≈4 tokens".to_owned()),
        "the count follows the text"
    );

    click(&mut visual, ENTRY_EXPAND_SELECTOR);
    assert!(expanded(&view, &visual));
    assert!(rendered(&mut visual, ENTRY_TITLE_SELECTOR).is_none());
    press(&mut visual, "escape");
    assert!(!expanded(&view, &visual));
    assert!(
        editor_open(&view, &visual),
        "Escape left only the expanded field"
    );
    assert!(rendered(&mut visual, ENTRY_TITLE_SELECTOR).is_some());

    click(&mut visual, ENTRY_CONTENT_SELECTOR);
    press(&mut visual, EXPAND_FIELD_KEYS);
    assert!(expanded(&view, &visual));
    press(&mut visual, "escape");
    assert!(!expanded(&view, &visual));
    assert_eq!(
        editor_entries(&view, &visual)[0].content,
        "Ships come and go through the harbour."
    );
}

#[gpui::test]
async fn the_expanded_content_field_fills_the_editor_body(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let long = store_book(
        &stored_database(),
        "Long",
        vec![entry(&"ships ".repeat(3000), true)],
    );
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, long);
    // The field grows to its text's rows on the frame after the text is shown, which moves
    // Expand under it.
    draw_again(&mut visual);

    click(&mut visual, ENTRY_EXPAND_SELECTOR);

    let content = rendered(&mut visual, ENTRY_CONTENT_SELECTOR).expect("the field is drawn");
    let save = rendered(&mut visual, EDITOR_SAVE_SELECTOR).expect("Save is drawn");
    let below = save.top() - content.bottom();
    assert!(
        gpui::px(0.) < below && below < gpui::px(BELOW_A_FILLING_FIELD),
        "the field reaches down to the token count, and a long text scrolls inside it: {below:?}"
    );
}

/// Opens a book of `count` entries in the editor.
fn edit_numbered_book(
    cx: &mut TestAppContext,
    count: usize,
) -> (Entity<AppView>, VisualTestContext) {
    let (startup, _) = world_books_startup();
    let entries = (0..count)
        .map(|number| lore(&format!("Entry {number}"), &["key"], "Ships."))
        .collect();
    let book = store_book(&stored_database(), "Long", entries);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, book);
    (view, visual)
}

/// The smallest window that draws no shadow around its content.
const SMALLEST_CONTENT: Size<Pixels> = size(px(480.), px(360.));

#[gpui::test]
async fn a_narrow_editor_shows_its_list_or_its_form(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = edit_numbered_book(cx, 3);
    visual.simulate_resize(SMALLEST_CONTENT);
    visual.run_until_parked();
    let shown = |visual: &mut VisualTestContext| {
        [ENTRY_FILTER_SELECTOR, ENTRY_ORDER_SELECTOR].map(|s| rendered(visual, s).is_some())
    };
    let (list, form) = ([true, false], [false, true]);
    assert_eq!(shown(&mut visual), list);

    select_entry(&mut visual, 1);
    assert_eq!(shown(&mut visual), form, "a click on a row opens its form");
    type_into(&mut visual, ENTRY_TITLE_SELECTOR, "Renamed");
    let library = bounds_of(&mut visual, LIBRARY_SELECTOR);
    let content = bounds_of(&mut visual, ENTRY_CONTENT_SELECTOR);
    assert!(content.size.width > library.size.width * 0.8, "{content:?}");

    click(&mut visual, ENTRY_BACK_SELECTOR);
    assert_eq!(shown(&mut visual), list, "the button goes back");
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::EntryList));

    press(&mut visual, "down enter");
    assert_eq!(shown(&mut visual), form, "Enter on a row opens its form");
    press(&mut visual, "escape");
    assert_eq!(shown(&mut visual), list, "Escape goes back");
    assert!(editor_open(&view, &visual));

    click(&mut visual, NEW_ENTRY_SELECTOR);
    assert_eq!(shown(&mut visual), form, "a new entry opens its form");
    visual.simulate_event(ScrollEvent {
        position: library.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-2000.))),
        ..ScrollEvent::default()
    });
    type_into(&mut visual, ENTRY_ORDER_SELECTOR, "first");
    press(&mut visual, "escape");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        shown(&mut visual),
        form,
        "a number that is refused is shown"
    );
    assert_eq!(
        entry_labels(&view, &visual)[1],
        "Renamed, entry 2 of 4",
        "the form that was left keeps its changes"
    );
}

#[gpui::test]
async fn a_narrow_list_of_entries_scrolls_with_the_name_and_follows_the_arrows(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = edit_numbered_book(cx, 12);
    visual.simulate_resize(SMALLEST_CONTENT);
    visual.run_until_parked();
    press(&mut visual, "tab");
    for _ in 1..12 {
        press(&mut visual, "down");
    }

    let header = bounds_of(&mut visual, LIBRARY_CLOSE_SELECTOR);
    let tools = bounds_of(&mut visual, NEW_ENTRY_SELECTOR);
    let top = header.bottom().max(tools.bottom());
    let save = bounds_of(&mut visual, EDITOR_SAVE_SELECTOR).top();
    let on_show = (0..12)
        .map(|entry| bounds_of(&mut visual, leak(entry_row_selector(entry))))
        .filter(|row| row.top() >= top && row.bottom() <= save)
        .count();
    assert!(
        on_show >= 4,
        "{on_show} entries between {top:?} and {save:?}"
    );
    let last = bounds_of(&mut visual, leak(entry_row_selector(11)));
    assert!(last.bottom() <= save, "{last:?} above {save:?}");
}

/// Whether `selector` is drawn whole between the Library's header and the editor's footer.
fn on_show_in_the_editor(visual: &mut VisualTestContext, selector: &'static str) -> bool {
    let header = bounds_of(visual, LIBRARY_CLOSE_SELECTOR);
    let footer = bounds_of(visual, EDITOR_SAVE_SELECTOR);
    let shown = bounds_of(visual, selector);
    shown.top() >= header.bottom() && shown.bottom() <= footer.top()
}

#[gpui::test]
async fn a_name_refused_from_far_down_a_narrow_list_is_scrolled_into_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = edit_numbered_book(cx, 12);
    visual.simulate_resize(SMALLEST_CONTENT);
    visual.run_until_parked();
    press(&mut visual, SELECT_ALL_KEYS);
    press(&mut visual, "backspace tab");
    for _ in 1..12 {
        press(&mut visual, "down");
    }
    assert!(!on_show_in_the_editor(&mut visual, EDITOR_NAME_SELECTOR));

    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(on_show_in_the_editor(&mut visual, EDITOR_NAME_SELECTOR));
    assert!(on_show_in_the_editor(
        &mut visual,
        EDITOR_NAME_ERROR_SELECTOR
    ));
}

#[gpui::test]
async fn a_number_refused_from_the_top_of_a_narrow_form_is_scrolled_into_view(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = edit_numbered_book(cx, 3);
    select_entry(&mut visual, 0);
    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "deep");
    click(&mut visual, ENTRY_TITLE_SELECTOR);
    visual.simulate_resize(SMALLEST_CONTENT);
    visual.run_until_parked();
    assert!(!on_show_in_the_editor(&mut visual, ENTRY_DEPTH_SELECTOR));

    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(on_show_in_the_editor(&mut visual, ENTRY_DEPTH_SELECTOR));
    assert!(on_show_in_the_editor(
        &mut visual,
        ENTRY_DEPTH_ERROR_SELECTOR
    ));

    press(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, ENTRY_DEPTH_SELECTOR), None);
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(on_show_in_the_editor(&mut visual, ENTRY_DEPTH_SELECTOR));
}

#[gpui::test]
async fn escape_keeps_the_focus_in_the_form_or_takes_it_to_the_list_across_the_width_limit(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = edit_numbered_book(cx, 3);
    select_entry(&mut visual, 1);
    click(&mut visual, ENTRY_EXPAND_SELECTOR);
    visual.simulate_resize(SMALLEST_CONTENT);
    visual.run_until_parked();

    press(&mut visual, "escape");
    assert!(rendered(&mut visual, ENTRY_BACK_SELECTOR).is_some());
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Form));

    press(&mut visual, "escape");
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::EntryList));

    // Escape outside the form still goes to the entry list.
    for steps in 3..=4 {
        press(&mut visual, "enter");
        press(&mut visual, &["shift-tab"; 4][..steps].join(" "));
        assert_eq!(editor_part(&view, &mut visual), None, "{steps} back");
        press(&mut visual, "escape");
        assert!(editor_open(&view, &visual), "{steps} back");
        let part = editor_part(&view, &mut visual);
        assert_eq!(part, Some(EditorPart::EntryList), "{steps} back");
    }
}

#[gpui::test]
async fn a_number_refused_while_the_content_is_expanded_is_shown_with_the_focus_in_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = edit_numbered_book(cx, 3);
    type_into(&mut visual, ENTRY_ORDER_SELECTOR, "first");
    click(&mut visual, ENTRY_EXPAND_SELECTOR);

    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(rendered(&mut visual, ENTRY_ORDER_SELECTOR).is_some());
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "7");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert!(!editor_open(&view, &visual), "the refused number is mended");
}

#[gpui::test]
async fn the_number_fields_show_100_whole_and_the_arrows_keep_the_entry_on_show(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = edit_numbered_book(cx, 30);
    for number in [ENTRY_DEPTH_SELECTOR, ENTRY_ORDER_SELECTOR] {
        let field = bounds_of(&mut visual, number);
        assert!(field.size.width >= px(80.), "{number} at {field:?}");
    }

    select_entry(&mut visual, 0);
    for _ in 0..25 {
        press(&mut visual, "down");
    }

    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        Some(25)
    );
    let row = bounds_of(&mut visual, leak(entry_row_selector(25)));
    let save = bounds_of(&mut visual, EDITOR_SAVE_SELECTOR);
    assert!(row.bottom() <= save.top(), "{row:?} above {save:?}");
}

#[gpui::test]
async fn a_name_refused_while_the_content_is_expanded_is_shown_at_the_name_field(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    replace_text(&mut visual, EDITOR_NAME_SELECTOR, "BETA");
    click(&mut visual, ENTRY_EXPAND_SELECTOR);

    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(
        rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_some(),
        "the refusal is on screen"
    );
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Name));
    assert_eq!(stored_book(atlas).name, "Atlas");
}

/// The token count's line, the gaps around it and the padding of the footer, the most an expanded
/// field leaves above Save.
const BELOW_A_FILLING_FIELD: f32 = 72.;

/// Asserts that the focused row is the one announced as `label`: the element that carries the
/// label wraps the entry's row, and the entry is the one selected.
fn assert_focused_row(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    index: usize,
    label: &str,
) {
    assert_eq!(editor_part(view, visual), Some(EditorPart::EntryList));
    let labelled = rendered(visual, leak(ordered_row_selector(label)))
        .unwrap_or_else(|| panic!("no row is announced as {label:?}"));
    let content = rendered(visual, leak(entry_row_selector(index))).expect("the row is drawn");
    assert!(
        labelled.contains(&content.center()),
        "{label:?} names entry {index}"
    );
    assert_eq!(
        editor_value(view, visual, |editor, _| editor.selected_entry()),
        Some(index),
        "the focused row is the selected entry"
    );
}

#[gpui::test]
async fn the_list_keys_act_on_the_focused_row_when_the_filter_hides_the_selected_entry(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    // Focus listeners, which select the row Tab lands on, only hear an active window.
    activate_window(&mut visual);
    let contents = |view: &Entity<AppView>, visual: &VisualTestContext| -> Vec<String> {
        editor_entries(view, visual)
            .into_iter()
            .map(|entry| entry.content)
            .collect()
    };

    select_entry(&mut visual, 2);
    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "O");
    assert_eq!(
        entry_labels(&view, &visual),
        ["Harbour, entry 1 of 3", "lighthouse, entry 2 of 3"],
        "the selected entry is hidden"
    );
    click(&mut visual, EDITOR_NAME_SELECTOR);
    press(&mut visual, "tab");
    assert_focused_row(&view, &mut visual, 0, "Harbour, entry 1 of 3");

    press(&mut visual, "down");
    assert_focused_row(&view, &mut visual, 1, "lighthouse, entry 2 of 3");
    press(&mut visual, "enter");
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Form));
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        Some(1),
        "Enter opens the focused entry's form"
    );

    press(&mut visual, filter_shortcut());
    press(&mut visual, "ctrl-a backspace");
    select_entry(&mut visual, 0);
    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "LIGHT");
    click(&mut visual, EDITOR_NAME_SELECTOR);
    press(&mut visual, "tab");
    assert_focused_row(&view, &mut visual, 1, "lighthouse, entry 2 of 3");

    press(&mut visual, "delete");

    assert_eq!(
        contents(&view, &visual),
        ["HARBOUR-LORE", "KEYLESS-LORE"],
        "the focused entry, not the hidden one, is removed"
    );
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        None,
        "with nothing left shown, no hidden entry is selected"
    );
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Filter));
    assert_eq!(form_placeholder(&view, &visual), Some(NO_ENTRY_SELECTED));
    press(&mut visual, "ctrl-a backspace");
    assert_eq!(
        form_placeholder(&view, &visual),
        Some(NO_ENTRY_SELECTED),
        "the cleared filter shows entries, none of them selected"
    );

    type_into_focus(&mut visual, "O");
    click(&mut visual, EDITOR_NAME_SELECTOR);
    press(&mut visual, "tab");
    assert_focused_row(&view, &mut visual, 0, "Harbour, entry 1 of 2");
    press(&mut visual, "delete");
    assert_eq!(contents(&view, &visual), ["KEYLESS-LORE"]);
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        None,
        "the hidden neighbour is not selected after a delete"
    );
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Filter));
    assert_eq!(form_placeholder(&view, &visual), Some(NO_ENTRY_SELECTED));
}

const NO_ENTRY_SELECTED: &str = "No entry selected.";

fn form_placeholder(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<&'static str> {
    editor_value(view, visual, |editor, _| editor.form_placeholder())
}

#[gpui::test]
async fn deleting_under_a_filter_selects_the_next_shown_entry(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, books.coastline);
    assert_eq!(
        form_placeholder(&view, &visual),
        Some("No entries."),
        "a book without entries says so"
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    edit_book(&mut visual, atlas);
    activate_window(&mut visual);

    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "O");
    click(&mut visual, EDITOR_NAME_SELECTOR);
    press(&mut visual, "tab");
    assert_focused_row(&view, &mut visual, 0, "Harbour, entry 1 of 3");
    press(&mut visual, "delete");

    assert_focused_row(&view, &mut visual, 0, "lighthouse, entry 1 of 2");
    assert_eq!(form_placeholder(&view, &visual), None);
}

/// A legacy SillyTavern lorebook of two entries, named "Lore".
const LORE_FILE: &str = r#"{"name": "Lore", "entries": {"1": {"key": ["l"], "content": "d"}, "0": {"key": ["k"], "content": "c", "comment": "First"}}}"#;

fn import_row_summaries(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) -> Vec<(Option<ImportKind>, String, String, Option<CollisionChoice>)> {
    import_rows(view, visual)
        .into_iter()
        .map(|row| (row.kind, row.name, row.preview, row.collision))
        .collect()
}

fn stored_book_named(name: &str) -> Option<WorldBook> {
    let db = stored_database();
    let id = db.find_worldbook(name).expect("the books are read")?.id;
    Some(db.get_worldbook(id).expect("the book is stored"))
}

#[gpui::test]
async fn import_in_world_books_reads_the_files_as_world_books_and_lists_the_new_book(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    let (_files, paths) = files_to_import(&[("lore.json", LORE_FILE)]);

    import_through_the_dialog(&mut visual, &paths);

    assert_eq!(
        import_row_summaries(&view, &mut visual),
        [(
            Some(WORLD_BOOK),
            "Lore".to_owned(),
            "2 entries".to_owned(),
            None
        )]
    );
    commit_import(&view, &mut visual);
    click(&mut visual, IMPORT_BACK_SELECTOR);
    wait_until(&mut visual, |visual| {
        row_labels(&view, visual).contains(&"Lore, 2 entries, 2 enabled".to_owned())
    });
    assert_eq!(
        stored_book_named("lore").map(|book| contents(&book)),
        Some(vec!["d".to_owned(), "c".to_owned()])
    );
}

#[gpui::test]
async fn a_name_collision_defaults_to_rename_and_skip_stores_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    let taken = LORE_FILE.replace("Lore", "alpha");
    let (_files, paths) = files_to_import(&[("alpha.json", &taken)]);

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_row_summaries(&view, &mut visual);
    assert_eq!(
        rows,
        [(
            Some(WORLD_BOOK),
            "alpha (2)".to_owned(),
            "2 entries".to_owned(),
            Some(CollisionChoice::Rename)
        )]
    );
    commit_import(&view, &mut visual);
    assert_eq!(
        stored_book_named("alpha (2)").map(|book| contents(&book)),
        Some(vec!["d".to_owned(), "c".to_owned()])
    );
    assert_eq!(contents(&stored_book(books.alpha))[0], ALPHA_LORE);

    click(&mut visual, IMPORT_BACK_SELECTOR);
    import_through_the_dialog(&mut visual, &paths);
    import_rows(&view, &mut visual);
    pick(
        &mut visual,
        leak(collision_select_selector(0, 0)),
        collision_option_selector(0, 0, CollisionChoice::Skip),
    );
    let before = row_labels(&view, &visual);
    commit_import(&view, &mut visual);
    assert_eq!(row_labels(&view, &visual), before);
    assert_eq!(stored_database().list_worldbooks().unwrap().len(), 4);
}

#[gpui::test]
async fn replace_overwrites_the_book_in_place_and_keeps_its_attachments(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    attach_to_every_chat(&[books.alpha]);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    let replacement = LORE_FILE.replace("Lore", "ALPHA");
    let (_files, paths) = files_to_import(&[("alpha.json", &replacement)]);

    import_through_the_dialog(&mut visual, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    commit_import(&view, &mut visual);

    let replaced = stored_book(books.alpha);
    assert_eq!(replaced.name, "ALPHA");
    assert_eq!(contents(&replaced), ["d", "c"]);
    assert_eq!(chats_with(books.alpha), 1);
    assert_eq!(attached_books(&books.with_alpha), [books.alpha]);
    assert_eq!(global_entries(), [books.alpha.to_string()]);
    assert_eq!(stored_database().list_worldbooks().unwrap().len(), 3);
}

fn store_exportable(db: &Database) -> Uuid {
    let mut disabled = lore("Hidden", &["secret"], "HIDDEN-LORE");
    disabled.enabled = false;
    disabled.selective = true;
    disabled.secondary_keys = vec!["moon".to_owned()];
    disabled.case_sensitive = true;
    disabled.order = 3;
    disabled.depth = 7;
    store_book(
        db,
        "Atlas",
        vec![
            lore("Harbour", &["harbour", "docks"], "HARBOUR-LORE"),
            disabled,
        ],
    )
}

#[gpui::test]
async fn export_in_the_detail_panel_writes_the_normalized_json_and_toasts_the_path(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let revealed = reveals(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_exportable(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(atlas));
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = exported_path(&out, "atlas.json");

    click(&mut visual, action(Kind::WorldBook, Act::Export));
    answer_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("the file is written"))
            .expect("the file is JSON");
    assert_eq!(written["name"], "Atlas");
    assert!(
        written.get("id").is_none() && written.get("uuid").is_none(),
        "{written}"
    );
    let entries = written["entries"]
        .as_array()
        .expect("the entries are a list");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1]["title"], "Hidden");
    assert_eq!(entries[1]["enabled"], false);
    assert_toast_mentions(&shown, &[&file.display().to_string()]);

    assert!(revealed.borrow().is_empty());
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_REVEAL_SELECTOR);
    assert_eq!(*revealed.borrow(), [file]);
    assert!(view.read_with(&visual, |view, _| view.library().is_some()));
}

#[gpui::test]
async fn export_in_the_row_menu_saves_the_book_where_the_dialog_chooses(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = exported_path(&out, "beta.json");

    right_click(&mut visual, book_row(books.beta));
    press(&mut visual, "down down down down");
    activate_focused(&mut visual);
    answer_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    let exported: WorldBook =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("the file is written"))
            .expect("the file is a World book");
    assert_eq!(exported.name, "beta");
    assert_eq!(contents(&exported), ["BETA-ONLY"]);
    assert_toast_mentions(&shown, &["beta", &file.display().to_string()]);
}

#[gpui::test]
async fn an_export_neither_waits_for_a_write_nor_holds_one_up(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.beta));
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = out.path().join("beta.json");
    let (release, holder) = hold_write_lock();
    visual.simulate_keystrokes(DUPLICATE_ITEM_KEYS);
    visual.run_until_parked();

    // `click` would wait for the write, so the click is dispatched without it.
    let export = bounds_of(&mut visual, action(Kind::WorldBook, Act::Export));
    visual.simulate_click(export.center(), Modifiers::none());
    wait_until(&mut visual, |visual| visual.did_prompt_for_new_path());
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    assert!(stored_book_named("beta (copy)").is_some());

    answer_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |_| file.exists());
}

#[gpui::test]
async fn cancelling_the_save_dialog_writes_nothing_and_shows_no_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.beta));

    click(&mut visual, action(Kind::WorldBook, Act::Export));
    answer_save_dialog(&mut visual, None);
    visual.run_until_parked();

    assert_eq!(toast_count(&mut visual), 0);
}

#[gpui::test]
async fn an_export_failure_is_reported_and_the_library_stays_usable(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.beta));
    let out = tempfile::tempdir().expect("a directory to save in");
    let unwritable = out.path().join("missing").join("beta.json");

    click(&mut visual, action(Kind::WorldBook, Act::Export));
    answer_save_dialog(&mut visual, Some(unwritable.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert!(!unwritable.exists());
    assert_eq!(
        shown.borrow().first(),
        Some(&FeedbackText::Toast(
            "Could not export the World book".into()
        ))
    );
    assert!(!view.read_with(&visual, |view, _| view.work_busy()));
}

#[gpui::test]
async fn an_exported_file_dropped_on_the_window_is_detected_as_a_world_book_and_comes_back_intact(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_exportable(&stored_database());
    let original = stored_book(atlas);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(atlas));
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = exported_path(&out, "atlas.json");
    click(&mut visual, action(Kind::WorldBook, Act::Export));
    answer_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    press(&mut visual, "escape");
    delete_stored_book(atlas);

    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &[file]);

    assert_eq!(
        import_row_summaries(&view, &mut visual),
        [(
            Some(WORLD_BOOK),
            "Atlas".to_owned(),
            "2 entries".to_owned(),
            None
        )]
    );
    commit_import(&view, &mut visual);
    let restored = stored_book_named("Atlas").expect("the book is imported");
    assert_eq!(restored.entries, original.entries);
    assert_eq!(restored.name, original.name);
}

/// Deletes the book `id` straight from the database, with the attachments it had.
fn delete_stored_book(id: Uuid) {
    stored_database()
        .delete_worldbook(id)
        .expect("the book is deleted");
}

fn option(book: Uuid) -> &'static str {
    leak(world_book_option_selector(book))
}

fn chip_description(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    chip_label(view, visual, ChipKind::WorldBooks)
}

fn open_world_books_menu(visual: &mut VisualTestContext) {
    allow_library_reads(visual);
    click(visual, WORLD_BOOKS_CHIP_SELECTOR);
}

#[gpui::test]
async fn toggling_a_book_in_the_chip_changes_the_next_request_and_the_count(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    click_row(&mut visual, &books.without);
    assert_eq!(chip_description(&view, &visual), "0 in this session");
    send_message(&view, &mut visual, "first");

    open_world_books_menu(&mut visual);
    click(&mut visual, option(books.alpha));
    assert_eq!(chip_description(&view, &visual), "1 in this session");
    assert_eq!(attached_books(&books.without), [books.alpha]);
    assert_eq!(
        open_menu(&view, &visual),
        Some(ChipKind::WorldBooks),
        "a multi-select stays open"
    );
    click(&mut visual, option(books.beta));
    click(&mut visual, option(books.alpha));
    assert_eq!(chip_description(&view, &visual), "1 in this session");
    assert_eq!(attached_books(&books.without), [books.beta]);
    press(&mut visual, "escape");
    assert!(chip_focused(&view, &mut visual, ChipKind::WorldBooks));
    send_message(&view, &mut visual, "second");

    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 2);
    assert!(!prompts[0].contains("BETA-ONLY"), "{}", prompts[0]);
    assert!(prompts[1].contains("BETA-ONLY"), "{}", prompts[1]);
    assert!(!prompts[1].contains(ALPHA_LORE), "{}", prompts[1]);
}

#[gpui::test]
async fn a_chat_without_a_card_sends_its_entries_with_char_left_as_written(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let mut db = stored_database();
    let book = store_book(
        &db,
        "Keepers",
        vec![entry("{{char}} keeps the lighthouse.", true)],
    );
    let session = Session {
        worldbooks: vec![book],
        ..Session::default()
    };
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &session, None)
        .expect("session is stored");
    sessions_store::rename_session(&db, &id, "No card").expect("session is renamed");
    drop(db);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    click_row(&mut visual, &id);

    send_message(&view, &mut visual, "hello");

    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("{{char}} keeps the lighthouse."),
        "{}",
        prompts[0]
    );
}

#[gpui::test]
async fn a_global_book_is_checked_disabled_captioned_and_still_offers_edit(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    attach_to_every_chat(&[books.alpha]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.without);
    assert_eq!(
        chip_description(&view, &visual),
        "1 in this session",
        "the global book applies"
    );

    open_world_books_menu(&mut visual);

    let row = rendered(&mut visual, option(books.alpha)).expect("the row renders");
    let check = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("one row is checked");
    assert!(row.contains(&check.center()), "the global book is checked");
    let caption = rendered(
        &mut visual,
        leak(world_book_every_session_selector(books.alpha)),
    )
    .expect("the global book is captioned");
    assert!(row.contains(&caption.center()));
    for other in [books.beta, books.coastline] {
        assert!(
            rendered(&mut visual, leak(world_book_every_session_selector(other))).is_none(),
            "only a global book says All sessions"
        );
    }

    click(&mut visual, option(books.alpha));
    assert_eq!(attached_books(&books.without), Vec::<Uuid>::new());
    assert_eq!(chip_description(&view, &visual), "1 in this session");
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::WorldBooks));

    click(&mut visual, leak(world_book_edit_selector(books.alpha)));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / Alpha")
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_composer(&view, &mut visual));

    open_world_books_menu(&mut visual);
    press(&mut visual, "down enter");
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::WorldBooks));
    press(&mut visual, "f2");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / Alpha"),
        "F2 on the global book's row opens its editor"
    );
    assert_eq!(attached_books(&books.without), Vec::<Uuid>::new());
}

#[gpui::test]
async fn a_chat_that_also_attaches_a_global_book_counts_it_once_and_keeps_its_own_link(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    attach_to_every_chat(&[books.alpha]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.with_alpha);

    assert_eq!(
        chip_description(&view, &visual),
        "1 in this session",
        "counted once"
    );
    open_world_books_menu(&mut visual);
    click(&mut visual, option(books.beta));
    assert_eq!(chip_description(&view, &visual), "2 in this session");
    press(&mut visual, "escape");

    attach_to_every_chat(&[]);
    click_row(&mut visual, &books.without);
    click_row(&mut visual, &books.with_alpha);
    assert_eq!(chip_description(&view, &visual), "2 in this session");
    assert_eq!(attached_books(&books.with_alpha), [books.alpha, books.beta]);
}

#[gpui::test]
async fn edit_opens_the_editor_by_click_and_by_f2_and_save_or_cancel_returns_to_the_chat(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.without);

    open_world_books_menu(&mut visual);
    click(&mut visual, leak(world_book_edit_selector(books.beta)));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / beta")
    );
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(attached_books(&books.without), Vec::<Uuid>::new());
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_composer(&view, &mut visual));

    open_world_books_menu(&mut visual);
    press(&mut visual, "down down f2");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / beta"),
        "F2 opens the highlighted book"
    );
    click(&mut visual, EDITOR_NAME_SELECTOR);
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Beta renamed");
    click(&mut visual, EDITOR_SAVE_SELECTOR);
    assert!(back_on_the_chip(&view, &mut visual, ChipKind::WorldBooks));
    assert_eq!(stored_book(books.beta).name, "Beta renamed");
    assert_eq!(attached_books(&books.without), Vec::<Uuid>::new());
    open_world_books_menu(&mut visual);
    assert!(rendered(&mut visual, option(books.beta)).is_some());
}

#[gpui::test]
async fn a_new_book_from_the_chip_is_attached_when_saved_and_nothing_is_attached_by_cancel(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    click_row(&mut visual, &books.without);

    open_world_books_menu(&mut visual);
    click(&mut visual, WORLD_BOOK_NEW_SELECTOR);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / New World book")
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_composer(&view, &mut visual));
    assert_eq!(
        stored_database().list_worldbooks().expect("listed").len(),
        3
    );
    assert_eq!(attached_books(&books.without), Vec::<Uuid>::new());

    open_world_books_menu(&mut visual);
    click(&mut visual, WORLD_BOOK_NEW_SELECTOR);
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Harbour");
    click(&mut visual, NEW_ENTRY_SELECTOR);
    type_into_focus(&mut visual, "ignored");
    click(&mut visual, EDITOR_SAVE_SELECTOR);

    assert!(back_in_the_composer(&view, &mut visual));
    let harbour = stored_database()
        .find_worldbook("Harbour")
        .expect("books are searched")
        .expect("the new book is stored")
        .id;
    assert_eq!(attached_books(&books.without), [harbour]);
    assert_eq!(chip_description(&view, &visual), "1 in this session");
    assert_eq!(
        stored_database().list_worldbooks().expect("listed").len(),
        4
    );
    open_world_books_menu(&mut visual);
    assert!(rendered(&mut visual, option(harbour)).is_some());
    let check = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("the new book is checked");
    let row = rendered(&mut visual, option(harbour)).expect("the row renders");
    assert!(row.contains(&check.center()));
    assert_eq!(
        attached_books(&books.with_alpha),
        [books.alpha],
        "another session is left alone"
    );
}

#[gpui::test]
async fn a_new_book_from_the_chip_that_is_stored_but_not_attached_says_so(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let shown = capture_feedback(cx);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.without);
    open_world_books_menu(&mut visual);
    click(&mut visual, WORLD_BOOK_NEW_SELECTOR);
    stored_database()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON session_worldbooks
             BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;",
        )
        .expect("the trigger is created");

    click(&mut visual, EDITOR_SAVE_SELECTOR);

    assert_toast_text(
        &shown,
        "The World book was saved but not attached to this session",
    );
}

#[gpui::test]
async fn the_menu_filters_and_enter_picks_as_space_does_unless_the_filter_needs_it_as_a_character(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.without);
    open_world_books_menu(&mut visual);

    press(&mut visual, "space");
    assert_eq!(
        attached_books(&books.without),
        Vec::<Uuid>::new(),
        "Space with nothing highlighted picks nothing"
    );
    press(&mut visual, "down");
    press(&mut visual, "space");
    assert_eq!(attached_books(&books.without), [books.alpha]);
    assert_eq!(chip_description(&view, &visual), "1 in this session");

    type_into_focus(&mut visual, "coa");
    assert!(rendered(&mut visual, option(books.alpha)).is_none());
    press(&mut visual, "space");
    assert_eq!(
        attached_books(&books.without),
        [books.alpha],
        "Space typed into the filter"
    );
    press(&mut visual, "down");
    press(&mut visual, "space");
    assert_eq!(
        attached_books(&books.without),
        [books.alpha, books.coastline]
    );
    assert!(rendered(&mut visual, option(books.coastline)).is_some());
    assert_eq!(chip_description(&view, &visual), "2 in this session");
    press(&mut visual, "space");
    assert_eq!(
        attached_books(&books.without),
        [books.alpha],
        "the highlight is still there after a pick"
    );

    press(&mut visual, "enter");
    assert_eq!(
        attached_books(&books.without),
        [books.alpha, books.coastline]
    );
    press(&mut visual, "enter");
    assert_eq!(attached_books(&books.without), [books.alpha]);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::WorldBooks));
}

#[gpui::test]
async fn space_after_the_pointer_moved_the_highlight_types_into_a_filter_holding_text(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.without);
    open_world_books_menu(&mut visual);
    type_into_focus(&mut visual, "a");
    press(&mut visual, "down");

    let row = rendered(&mut visual, option(books.coastline)).expect("the row renders");
    visual.simulate_mouse_move(row.center(), None, Modifiers::none());
    press(&mut visual, "space");

    assert_eq!(
        attached_books(&books.without),
        Vec::<Uuid>::new(),
        "Space typed into the filter"
    );
}

#[gpui::test]
async fn a_config_that_cannot_be_read_disables_the_chip_and_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    click(&mut visual, WORLD_BOOKS_CHIP_SELECTOR);

    assert_eq!(open_menu(&view, &visual), None);
    let error = chips_value(&view, &visual, |chips| chips.error().map(str::to_owned));
    assert!(
        error.is_some_and(|error| error.contains("config.toml")),
        "the footer says what could not be read"
    );
}

#[gpui::test]
async fn while_another_sessions_books_load_the_chip_says_so(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.without);
    let chips = composer_chips(&view, &visual);
    let labels = Rc::new(RefCell::new(Vec::new()));
    let seen = labels.clone();
    let _watch = visual.update(|_, cx| {
        cx.observe(&chips, move |chips, cx| {
            let loading = chips.read(cx).is_loading(ChipKind::WorldBooks);
            let label = chips.read(cx).label(ChipKind::WorldBooks).to_string();
            seen.borrow_mut().push((loading, label));
        })
    });

    click_row(&mut visual, &books.with_alpha);

    assert_eq!(chip_description(&view, &visual), "1 in this session");
    let labels = labels.borrow();
    assert!(
        labels.contains(&(true, "The World books are loading".to_owned())),
        "{labels:?}"
    );
    assert!(
        labels
            .iter()
            .all(|(loading, label)| *loading || label == "1 in this session"),
        "{labels:?}"
    );
    assert_eq!(open_menu(&view, &visual), None);
}

/// Presses and releases Space on the focused element, as a click on a button needs both.
fn activate_focused_with_space(visual: &mut VisualTestContext) {
    press(visual, "space");
    visual.simulate_event(KeyUpEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::none(),
            key: "space".to_owned(),
            key_char: Some(" ".to_owned()),
        },
    });
    settle_stored_work(visual);
}

#[gpui::test]
async fn space_still_picks_a_row_after_a_row_was_clicked(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.without);
    open_world_books_menu(&mut visual);

    click(&mut visual, option(books.alpha));
    assert_eq!(attached_books(&books.without), [books.alpha]);
    press(&mut visual, "space");

    assert_eq!(
        attached_books(&books.without),
        Vec::<Uuid>::new(),
        "Space toggles the clicked row again"
    );
}

#[gpui::test]
async fn space_picks_a_row_clicked_while_the_filter_holds_text(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.without);
    open_world_books_menu(&mut visual);
    type_into_focus(&mut visual, "coa");

    click(&mut visual, option(books.coastline));
    assert_eq!(attached_books(&books.without), [books.coastline]);
    press(&mut visual, "space");

    assert_eq!(
        attached_books(&books.without),
        Vec::<Uuid>::new(),
        "Space toggles the clicked row again"
    );
}

#[gpui::test]
async fn space_on_a_focused_button_of_the_menu_activates_it_and_picks_no_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &books.without);

    // The books are Alpha, beta and Coastline, so the second Tab stop after the filter is the
    // Edit button of beta, while the highlight is on Alpha.
    open_world_books_menu(&mut visual);
    press(&mut visual, "down tab tab");
    activate_focused_with_space(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / beta")
    );
    assert_eq!(attached_books(&books.without), Vec::<Uuid>::new());
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_on_the_chip(&view, &mut visual, ChipKind::WorldBooks));

    // Three Edit buttons, then "New World book…".
    open_world_books_menu(&mut visual);
    press(&mut visual, "down tab tab tab tab");
    activate_focused_with_space(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / New World book")
    );
    assert_eq!(attached_books(&books.without), Vec::<Uuid>::new());
}

/// What each row of the open World books menu's "Active in last turn" section announces.
fn active_entries(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    chips_value(view, visual, |chips| chips.active_entry_labels())
}

fn open_active_entry(visual: &mut VisualTestContext, position: usize) {
    click(visual, leak(active_entry_open_selector(position)));
}

/// Starts the shared books with "Atlas" stored too, attached to a session of its own, and opens
/// the app on that session talking to `server`.
fn open_atlas_chat(
    cx: &mut TestAppContext,
    server: &wiremock::MockServer,
    config: Config,
    messages: &[(Role, &str)],
) -> (Entity<AppView>, VisualTestContext, Books, Uuid) {
    let (startup, books) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let session = store_chat(&mut stored_database(), "Atlas chat", vec![atlas], messages);
    let (view, mut visual) =
        open_chatting_configured(cx, config, &mock_backend_url(server), startup);
    click_row(&mut visual, &session);
    (view, visual, books, atlas)
}

#[gpui::test]
async fn after_a_send_the_chip_counts_and_lists_the_entries_of_the_request_sent(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_atlas_chat(cx, &server, Config::default(), &[]);
    assert_eq!(chip_description(&view, &visual), "1 in this session");

    send_message(&view, &mut visual, "Past the lighthouse to the harbour");

    let prompts = completion_prompts(&runtime, &server);
    assert!(prompts[0].contains("HARBOUR-LORE"), "{}", prompts[0]);
    assert!(prompts[0].contains("LIGHTHOUSE-LORE"), "{}", prompts[0]);
    assert!(!prompts[0].contains("KEYLESS-LORE"), "{}", prompts[0]);
    assert_eq!(
        chip_description(&view, &visual),
        "1 in this session, 2 entries active in the last turn"
    );
    open_world_books_menu(&mut visual);
    assert!(rendered(&mut visual, "Active in last turn (2)").is_some());
    assert_eq!(
        active_entries(&view, &visual),
        ["Harbour, Atlas", "lighthouse, Atlas"]
    );
}

#[gpui::test]
async fn an_entry_whose_key_fitting_left_out_of_the_request_is_not_listed(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    // The character estimate puts the first message near 600 tokens, more than the whole context,
    // so fitting leaves it out, though the first render tried keeps it and activates its key.
    let oldest = format!("By the lighthouse {}", "x".repeat(2000));
    let config = Config {
        summarization: SummarizationConfig {
            context_size: 400,
            ..SummarizationConfig::default()
        },
        ..Config::default()
    };
    let (view, mut visual, _, _) = open_atlas_chat(
        cx,
        &server,
        config,
        &[(Role::User, &oldest), (Role::Assistant, "Indeed.")],
    );

    send_message(&view, &mut visual, "Now the harbour");

    let prompts = completion_prompts(&runtime, &server);
    assert!(!prompts[0].contains("By the lighthouse"), "{}", prompts[0]);
    assert!(prompts[0].contains("Indeed."), "{}", prompts[0]);
    assert!(prompts[0].contains("HARBOUR-LORE"), "{}", prompts[0]);
    assert!(!prompts[0].contains("LIGHTHOUSE-LORE"), "{}", prompts[0]);
    assert_eq!(
        chip_description(&view, &visual),
        "1 in this session, 1 entry active in the last turn"
    );
    open_world_books_menu(&mut visual);
    assert_eq!(active_entries(&view, &visual), ["Harbour, Atlas"]);
}

#[gpui::test]
async fn a_later_send_that_activates_nothing_removes_the_active_entries(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, atlas) = open_atlas_chat(cx, &server, Config::default(), &[]);
    send_message(&view, &mut visual, "To the harbour");
    assert_eq!(
        chip_description(&view, &visual),
        "1 in this session, 1 entry active in the last turn"
    );
    open_world_books_menu(&mut visual);
    click(&mut visual, option(atlas));
    press(&mut visual, "escape");
    assert_eq!(
        chip_description(&view, &visual),
        "0 in this session, 1 entry active in the last turn"
    );

    send_message(&view, &mut visual, "Hello");

    let prompts = completion_prompts(&runtime, &server);
    assert!(!prompts[1].contains("HARBOUR-LORE"), "{}", prompts[1]);
    assert_eq!(chip_description(&view, &visual), "0 in this session");
    open_world_books_menu(&mut visual);
    assert!(rendered(&mut visual, ACTIVE_ENTRIES_SELECTOR).is_none());
    assert!(active_entries(&view, &visual).is_empty());
}

#[gpui::test]
async fn open_on_an_active_entry_opens_the_editor_at_that_entry(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, atlas) = open_atlas_chat(cx, &server, Config::default(), &[]);
    send_message(&view, &mut visual, "Watch the lighthouse");

    open_world_books_menu(&mut visual);
    let section = bounds_of(&mut visual, ACTIVE_ENTRIES_SELECTOR);
    let arrow = bounds_of(&mut visual, leak(active_entry_open_selector(0)));
    visual.simulate_click(
        point(section.center().x, arrow.center().y),
        Modifiers::none(),
    );
    settle_stored_work(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / Atlas")
    );
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        Some(1)
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_composer(&view, &mut visual));

    // The book lost the entry since the turn, so the editor opens at its first one.
    let mut shortened = stored_book(atlas);
    shortened.entries.truncate(1);
    stored_database()
        .save_worldbook(atlas, &shortened)
        .expect("the book is saved");
    open_world_books_menu(&mut visual);
    open_active_entry(&mut visual, 0);
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        Some(0)
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_composer(&view, &mut visual));

    // With no entry left, the editor opens with none selected.
    shortened.entries.clear();
    stored_database()
        .save_worldbook(atlas, &shortened)
        .expect("the book is saved");
    open_world_books_menu(&mut visual);
    open_active_entry(&mut visual, 0);
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        None
    );
}

#[gpui::test]
async fn each_chat_shows_its_own_last_active_entries_and_none_before_any(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, books, _) = open_atlas_chat(cx, &server, Config::default(), &[]);
    let atlas_chat = view.read_with(&visual, |view, _| view.open_session_id().map(str::to_owned));
    assert_eq!(
        chip_description(&view, &visual),
        "1 in this session",
        "nothing is active before a send"
    );
    send_message(&view, &mut visual, "To the harbour");
    assert_eq!(
        chip_description(&view, &visual),
        "1 in this session, 1 entry active in the last turn"
    );

    click_row(&mut visual, &books.without);
    assert_eq!(chip_description(&view, &visual), "0 in this session");
    send_message(&view, &mut visual, "To the harbour");
    assert_eq!(
        chip_description(&view, &visual),
        "0 in this session",
        "nothing applies, so nothing is active"
    );
    open_world_books_menu(&mut visual);
    assert!(rendered(&mut visual, ACTIVE_ENTRIES_SELECTOR).is_none());
    assert!(active_entries(&view, &visual).is_empty());
    press(&mut visual, "escape");

    click_row(&mut visual, &books.with_alpha);
    send_message(&view, &mut visual, "Hello");
    assert_eq!(
        chip_description(&view, &visual),
        "1 in this session, 2 entries active in the last turn"
    );

    click_row(&mut visual, atlas_chat.as_deref().expect("a chat is open"));
    assert_eq!(
        chip_description(&view, &visual),
        "1 in this session, 1 entry active in the last turn"
    );
    open_world_books_menu(&mut visual);
    assert!(rendered(&mut visual, ACTIVE_ENTRIES_SELECTOR).is_some());
    assert_eq!(active_entries(&view, &visual), ["Harbour, Atlas"]);
}

#[gpui::test]
async fn a_number_that_cannot_be_read_does_not_move_the_hint(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    click(&mut visual, NEW_ENTRY_SELECTOR);
    let hint = bounds_of(&mut visual, ENTRY_HINT_SELECTOR);

    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "-1");

    assert!(rendered(&mut visual, ENTRY_DEPTH_ERROR_SELECTOR).is_some());
    assert_eq!(bounds_of(&mut visual, ENTRY_HINT_SELECTOR), hint);
}

#[gpui::test]
async fn an_entry_under_the_pointer_is_filled_apart_from_the_selected_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    select_entry(&mut visual, 1);
    let rows = [0, 1].map(|index| bounds_of(&mut visual, leak(entry_row_selector(index))));

    hover(&mut visual, leak(entry_row_selector(0)));
    draw_again(&mut visual);

    let hovered = fill_of(&mut visual, rows[0]).expect("the hovered entry is filled");
    let selected = fill_of(&mut visual, rows[1]).expect("the selected entry is filled");
    assert_ne!(hovered, selected);
}

#[gpui::test]
async fn the_x_at_the_end_of_a_row_removes_that_entry_and_leaves_the_selected_one_as_typed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    let selected = |view: &Entity<AppView>, visual: &VisualTestContext| {
        editor_value(view, visual, |editor, _| editor.selected_entry())
    };
    for index in 0..3 {
        let row = bounds_of(&mut visual, leak(entry_row_selector(index)));
        let remove = bounds_of(&mut visual, leak(entry_remove_selector(index)));
        assert!(remove.left() >= row.right(), "{row:?} then {remove:?}");
    }
    select_entry(&mut visual, 1);
    click(&mut visual, ENTRY_KEYS_SELECTOR);
    type_into_focus(&mut visual, "pending");

    click(&mut visual, leak(entry_remove_selector(0)));

    assert_eq!(editor_entries(&view, &visual).len(), 2);
    assert_eq!(selected(&view, &visual), Some(0), "the same entry");
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Form));
    assert!(!guard_open(&mut visual));

    click(&mut visual, leak(entry_remove_selector(1)));
    assert_eq!(selected(&view, &visual), Some(0));
    press(&mut visual, SAVE_DRAFT_KEYS);
    let stored = stored_book(atlas);
    assert_eq!(contents(&stored), ["LIGHTHOUSE-LORE"]);
    assert_eq!(stored.entries[0].keys, ["lighthouse", "pending"]);

    edit_book(&mut visual, atlas);
    click(&mut visual, leak(entry_remove_selector(0)));
    assert_eq!(form_placeholder(&view, &visual), Some("No entries."));
}

#[gpui::test]
async fn deleting_an_entry_withdraws_the_refusal_of_its_number(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "x");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert!(editor_error(&view, &visual).is_some());

    select_entry(&mut visual, 0);
    press(&mut visual, "delete");

    assert_eq!(editor_entries(&view, &visual).len(), 2);
    assert_eq!(editor_error(&view, &visual), None);
}

#[gpui::test]
async fn renaming_an_entry_withdraws_the_refusal_that_names_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "x");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert!(editor_error(&view, &visual).is_some());

    type_into(&mut visual, ENTRY_TITLE_SELECTOR, "Renamed");

    assert_eq!(editor_error(&view, &visual), None);
}

/// The filter hides the selected entry, so the row shown has the focus without being selected.
#[gpui::test]
async fn removing_a_focused_row_that_is_not_selected_leaves_the_keyboard_somewhere(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    select_entry(&mut visual, 1);
    click(&mut visual, ENTRY_FILTER_SELECTOR);
    type_into_focus(&mut visual, "harbour");
    assert_eq!(entry_labels(&view, &visual).len(), 1);
    while editor_part(&view, &mut visual) != Some(EditorPart::EntryList) {
        press(&mut visual, "tab");
    }

    click(&mut visual, leak(entry_remove_selector(0)));

    assert_eq!(editor_entries(&view, &visual).len(), 2);
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Filter));
}

#[gpui::test]
async fn filtering_keeps_the_rows_in_place_and_says_when_nothing_matches(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    let first = leak(entry_row_selector(0));
    let row = bounds_of(&mut visual, first);

    click(&mut visual, ENTRY_FILTER_SELECTOR);
    type_into_focus(&mut visual, "harbour");

    assert_eq!(bounds_of(&mut visual, first), row);
    assert!(rendered(&mut visual, ENTRY_NO_MATCHES_SELECTOR).is_none());

    type_into_focus(&mut visual, "zzz");

    assert!(entry_labels(&view, &visual).is_empty());
    assert!(rendered(&mut visual, ENTRY_NO_MATCHES_SELECTOR).is_some());
    assert!(
        rendered(&mut visual, ENTRY_TITLE_SELECTOR).is_some(),
        "the form keeps its entry"
    );
}

#[gpui::test]
async fn a_change_of_its_keys_withdraws_the_refusal_that_names_an_entry_by_them(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = edit_numbered_book(cx, 1);
    replace_text(&mut visual, ENTRY_TITLE_SELECTOR, "");
    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "deep");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("key: Depth must be a whole number, 0 or more")
    );

    click(&mut visual, ENTRY_KEYS_SELECTOR);
    type_into_focus(&mut visual, "pier");
    press(&mut visual, "enter");

    assert_eq!(editor_error(&view, &visual), None);

    replace_text(&mut visual, EDITOR_NAME_SELECTOR, "");
    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "4");
    press(&mut visual, SAVE_DRAFT_KEYS);
    let refused = name_error(&view, &visual);
    assert!(refused.is_some());
    click(&mut visual, ENTRY_KEYS_SELECTOR);
    type_into_focus(&mut visual, "quay");
    press(&mut visual, "enter");

    assert_eq!(name_error(&view, &visual), refused, "it is not about keys");
}
