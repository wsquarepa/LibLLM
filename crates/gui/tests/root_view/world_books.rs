//! World books in the Library: the list, the details with the switch that attaches a book to
//! every chat, and rename, duplicate and delete.

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::sessions_store;
use adamantine_core::config::Config;
use adamantine_core::session::Session;
use adamantine_core::worldinfo::{Entry, WorldBook};
use adamantine_gui::app_view::{AppView, FeedbackText};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, CONFIRM_ERROR_SELECTOR};
use adamantine_gui::keyboard::DUPLICATE_ITEM_KEYS;
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::{
    Kind, WORLD_BOOK_DELETE_SELECTOR, WORLD_BOOK_DUPLICATE_SELECTOR, WORLD_BOOK_GLOBAL_SELECTOR,
    WORLD_BOOK_NOTE_SELECTOR, WORLD_BOOK_RENAME_ERROR_SELECTOR, rail_selector,
    world_book_row_selector,
};
use adamantine_storage::db::Database;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::support::*;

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
    let session = Session {
        character: Some(ADA_SLUG.to_owned()),
        worldbooks,
        ..Session::default()
    };
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &session).expect("session is stored");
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
    leak(world_book_row_selector(id))
}

fn book_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    library(view, visual).read_with(visual, |library, _| library.world_book_labels())
}

fn selected_book(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Uuid> {
    library(view, visual).read_with(visual, |library, _| library.selected_world_book())
}

fn book_details(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<[String; 3]> {
    library(view, visual).read_with(visual, |library, _| library.world_book_details())
}

fn details(counts: &str, chats: &str, switch: &str) -> Option<[String; 3]> {
    Some([counts.to_owned(), chats.to_owned(), switch.to_owned()])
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
        book_labels(&view, &visual),
        ["Alpha, 3 entries", "beta, 1 entry", "Coastline, 0 entries"]
    );
    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "COAST");
    assert_eq!(book_labels(&view, &visual), ["Coastline, 0 entries"]);
    press(&mut visual, "ctrl-a backspace");

    click(&mut visual, book_row(books.alpha));
    assert_eq!(selected_book(&view, &visual), Some(books.alpha));
    assert_eq!(
        book_details(&view, &visual),
        details(
            "3 entries, 2 enabled",
            "Used in 1 chat",
            "Attach Alpha to every chat"
        )
    );
    press(&mut visual, "down");
    assert_eq!(selected_book(&view, &visual), Some(books.beta));
    assert_eq!(
        book_details(&view, &visual),
        details(
            "1 entry, 1 enabled",
            "Used in 0 chats",
            "Attach beta to every chat"
        )
    );
    press(&mut visual, "down");
    assert_eq!(selected_book(&view, &visual), Some(books.coastline));
    press(&mut visual, "up up");
    assert_eq!(selected_book(&view, &visual), Some(books.alpha));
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
    submit(visual, "/library");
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
        "the chat's own attachment stays"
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

    let copy = selected_book(&view, &visual).expect("the copy is selected");
    assert_ne!(copy, books.alpha);
    assert_eq!(stored_book(copy).name, "Alpha (copy 2)");
    assert_eq!(
        contents(&stored_book(copy)),
        contents(&stored_book(books.alpha))
    );
    assert_eq!(chats_with(copy), 0);
    assert_eq!(chats_with(books.alpha), 1);

    click(&mut visual, book_row(books.alpha));
    click(&mut visual, WORLD_BOOK_DUPLICATE_SELECTOR);
    assert_eq!(
        book_labels(&view, &visual),
        [
            "Alpha, 3 entries",
            "Alpha (copy 2), 3 entries",
            "Alpha (copy 3), 3 entries",
            "alpha (COPY), 0 entries",
            "beta, 1 entry",
            "Coastline, 0 entries"
        ]
    );
}

fn rename_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, _| {
        library.world_book_rename_error().map(str::to_owned)
    })
}

/// Saves a configuration that attaches `books` to every chat.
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

    assert!(rendered(&mut visual, WORLD_BOOK_RENAME_ERROR_SELECTOR).is_some());
    assert_eq!(
        rename_error(&view, &visual).as_deref(),
        Some("a world book named \"BETA\" already exists")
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
    assert_eq!(selected_book(&view, &visual), Some(books.alpha));
    assert_eq!(chats_with(books.alpha), 1);
    assert_eq!(global_entries(), [books.alpha.to_string()]);
    assert_eq!(
        book_labels(&view, &visual),
        [
            "beta, 1 entry",
            "Coastline, 0 entries",
            "Middle Earth, 3 entries"
        ]
    );
    press(&mut visual, "up");
    assert_eq!(
        selected_book(&view, &visual),
        Some(books.coastline),
        "the list has the keyboard again"
    );
}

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
            title: "Delete world book",
            body: "Delete the world book \"Alpha\"? Attached to 3 chats and to every chat; it is \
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

    click(&mut visual, WORLD_BOOK_DELETE_SELECTOR);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        book_labels(&view, &visual),
        ["beta, 1 entry", "Coastline, 0 entries"]
    );
    assert_eq!(chats_with(books.alpha), 0);
    assert!(attached_books(&books.with_alpha).is_empty());
    assert_eq!(attached_books(&both), [books.beta]);
    assert_eq!(global_entries(), [books.beta.to_string()]);
    assert!(!library_closed(&view, &visual));
}

#[gpui::test]
async fn a_configuration_left_unwritten_by_a_delete_is_reported_in_the_confirmation(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, books) = world_books_startup();
    attach_to_every_chat(&[books.alpha]);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    click(&mut visual, book_row(books.alpha));
    press(&mut visual, "delete");
    std::fs::write(adamantine_config::config_path(), "worldbooks = [")
        .expect("the config is overwritten");

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert!(rendered(&mut visual, CONFIRM_ERROR_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    let reported = shown.borrow().last().map(|text| match text {
        FeedbackText::Report { title, body } => (*title, body.to_string()),
        other => panic!("not a report: {other:?}"),
    });
    let (title, body) = reported.expect("the failure is reported");
    assert_eq!(title, "Delete world book");
    assert!(
        body.starts_with(
            "the world book was deleted, but config.toml still lists it as attached to every \
             chat, where it is skipped: failed to parse"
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

fn book_menu(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Uuid> {
    library(view, visual).read_with(visual, |library, cx| library.world_book_menu(cx))
}

#[gpui::test]
async fn each_book_row_has_a_context_menu_by_pointer_and_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, books) = world_books_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);

    right_click(&mut visual, book_row(books.beta));
    assert_eq!(book_menu(&view, &visual), Some(books.beta));
    assert_eq!(selected_book(&view, &visual), Some(books.beta));
    press(&mut visual, "escape");
    assert_eq!(book_menu(&view, &visual), None);
    assert!(!library_closed(&view, &visual));

    press(&mut visual, "shift-f10");
    assert_eq!(book_menu(&view, &visual), Some(books.beta));
    press(&mut visual, "down down");
    activate_focused(&mut visual);
    assert_eq!(book_menu(&view, &visual), None);
    assert!(
        book_labels(&view, &visual).contains(&"beta (copy), 1 entry".to_owned()),
        "{:?}",
        book_labels(&view, &visual)
    );

    right_click(&mut visual, book_row(books.beta));
    press(&mut visual, "down");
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
    assert_eq!(selected_book(&view, &visual), Some(books.alpha));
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

    click(&mut visual, WORLD_BOOK_GLOBAL_SELECTOR);

    assert!(rendered(&mut visual, WORLD_BOOK_NOTE_SELECTOR).is_some());
    let note = library(&view, &visual).read_with(&visual, |library, _| {
        library.world_book_note().map(str::to_owned)
    });
    assert!(
        note.as_deref()
            .is_some_and(|note| note.starts_with("failed to parse")),
        "{note:?}"
    );

    std::fs::remove_file(adamantine_config::config_path()).expect("the config is removed");
    click(&mut visual, WORLD_BOOK_GLOBAL_SELECTOR);

    assert_eq!(rendered(&mut visual, WORLD_BOOK_NOTE_SELECTOR), None);
    assert_eq!(global_entries(), [books.alpha.to_string()]);
}
