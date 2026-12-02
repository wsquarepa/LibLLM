//! World books in the Library: the list, the details with the switch that attaches a book to
//! every chat, and rename, duplicate and delete.

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::sessions_store;
use adamantine_core::config::Config;
use adamantine_core::session::Session;
use adamantine_core::worldinfo::{Entry, WorldBook};
use adamantine_gui::app_view::{AppView, FeedbackText};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, CONFIRM_ERROR_SELECTOR};
use adamantine_gui::confirm::{UNSAVED_DISCARD_SELECTOR, UNSAVED_SAVE_SELECTOR};
use adamantine_gui::keyboard::{
    DUPLICATE_ITEM_KEYS, EXPAND_FIELD_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS,
};
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::{
    EDITOR_BACK_SELECTOR, ENTRY_CASE_SELECTOR, ENTRY_CONSTANT_SELECTOR, ENTRY_CONTENT_SELECTOR,
    ENTRY_DEPTH_SELECTOR, ENTRY_ENABLED_SELECTOR, ENTRY_EXPAND_SELECTOR, ENTRY_HINT_SELECTOR,
    ENTRY_KEYS_SELECTOR, ENTRY_ORDER_SELECTOR, ENTRY_SECONDARY_KEYS_SELECTOR,
    ENTRY_SELECTIVE_SELECTOR, ENTRY_TITLE_SELECTOR, EditorPart, Kind, NEW_ENTRY_SELECTOR,
    NEW_SELECTOR as LIBRARY_NEW_SELECTOR, WORLD_BOOK_DELETE_SELECTOR,
    WORLD_BOOK_DUPLICATE_SELECTOR, WORLD_BOOK_EDIT_SELECTOR, WORLD_BOOK_EDITOR_CANCEL_SELECTOR,
    WORLD_BOOK_EDITOR_ERROR_SELECTOR, WORLD_BOOK_EDITOR_NAME_SELECTOR,
    WORLD_BOOK_EDITOR_SAVE_SELECTOR, WORLD_BOOK_GLOBAL_SELECTOR, WORLD_BOOK_NOTE_SELECTOR,
    WORLD_BOOK_RENAME_ERROR_SELECTOR, WorldBookEditor, entry_row_selector, key_chip_selector,
    ordered_row_selector, rail_selector, world_book_row_selector,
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
    press(&mut visual, "down down down");
    activate_focused(&mut visual);
    assert_eq!(book_menu(&view, &visual), None);
    assert!(
        book_labels(&view, &visual).contains(&"beta (copy), 1 entry".to_owned()),
        "{:?}",
        book_labels(&view, &visual)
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
            .world_book_editor()
            .expect("the world book editor is open")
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
    library(view, visual).read_with(visual, |library, _| library.world_book_editor().is_some())
}

fn entry_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    editor_value(view, visual, |editor, cx| editor.entry_labels(cx))
}

fn editor_entries(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<Entry> {
    editor_value(view, visual, |editor, _| editor.entries())
}

fn editor_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    editor_value(view, visual, |editor, _| editor.error().map(str::to_owned))
}

fn editor_part(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Option<EditorPart> {
    let editor = editor_of(view, visual);
    visual.update(|window, cx| editor.read(cx).focused_part(window, cx))
}

fn edit_book(visual: &mut VisualTestContext, id: Uuid) {
    click(visual, book_row(id));
    click(visual, WORLD_BOOK_EDIT_SELECTOR);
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
    click(&mut visual, WORLD_BOOK_EDIT_SELECTOR);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / World books / Atlas")
    );
    assert_eq!(
        editor_value(&view, &visual, |editor, cx| editor.name(cx)),
        "Atlas"
    );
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
    assert_eq!(selected_book(&view, &visual), Some(atlas));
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
    click(&mut visual, EDITOR_BACK_SELECTOR);
    assert!(
        !editor_open(&view, &visual),
        "an unchanged draft leaves at once"
    );

    click(&mut visual, book_row(atlas));
    press(&mut visual, "enter");
    assert!(editor_open(&view, &visual), "Enter on the list edits");
    click(&mut visual, EDITOR_BACK_SELECTOR);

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

    replace_text(&mut visual, WORLD_BOOK_EDITOR_NAME_SELECTOR, "");
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(editor_open(&view, &visual));
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("a world book needs a name")
    );
    assert!(rendered(&mut visual, WORLD_BOOK_EDITOR_ERROR_SELECTOR).is_some());
    assert_eq!(stored_book(atlas).name, "Atlas");

    replace_text(&mut visual, WORLD_BOOK_EDITOR_NAME_SELECTOR, "BETA");
    assert_eq!(editor_error(&view, &visual), None, "typing dismisses it");
    click(&mut visual, WORLD_BOOK_EDITOR_SAVE_SELECTOR);

    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("a world book named \"BETA\" already exists")
    );
    assert_eq!(stored_book(atlas).name, "Atlas");

    replace_text(
        &mut visual,
        WORLD_BOOK_EDITOR_NAME_SELECTOR,
        "Atlas of the coast",
    );
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_book(atlas).name, "Atlas of the coast");
    assert!(
        book_labels(&view, &visual).contains(&"Atlas of the coast, 3 entries".to_owned()),
        "{:?}",
        book_labels(&view, &visual)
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
        Some("Library / World books / New world book")
    );
    assert_eq!(
        editor_value(&view, &visual, |editor, cx| editor.name(cx)),
        "New world book"
    );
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
        .find_worldbook("new world book")
        .expect("books are read")
        .expect("the draft is stored");
    assert_eq!(stored_book(saved.id).entries, [Entry::blank()]);
    assert_eq!(selected_book(&view, &visual), Some(saved.id));

    press(&mut visual, NEW_ITEM_KEYS);

    assert_eq!(
        editor_value(&view, &visual, |editor, cx| editor.name(cx)),
        "New world book 2",
        "the key works in the focused list"
    );
    click(&mut visual, WORLD_BOOK_EDITOR_CANCEL_SELECTOR);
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

    for route in [
        Route::Back,
        Route::Cancel,
        Route::Escape,
        Route::CloseButton,
    ] {
        edit_book(&mut visual, atlas);
        type_into(&mut visual, ENTRY_TITLE_SELECTOR, "Changed");

        take_route(&mut visual, route, WORLD_BOOK_EDITOR_CANCEL_SELECTOR);
        assert!(guard_open(&mut visual), "{route:?}");

        activate_focused(&mut visual);
        assert!(!guard_open(&mut visual), "Cancel has the focus: {route:?}");
        assert!(editor_open(&view, &visual), "{route:?}");

        take_route(&mut visual, route, WORLD_BOOK_EDITOR_CANCEL_SELECTOR);
        press(&mut visual, "escape");
        assert!(!guard_open(&mut visual), "{route:?}");
        assert!(editor_open(&view, &visual), "{route:?}");

        take_route(&mut visual, route, WORLD_BOOK_EDITOR_CANCEL_SELECTOR);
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

    click(&mut visual, EDITOR_BACK_SELECTOR);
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

    submit(&mut visual, "/library");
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
    let first_leads = |prompt: &str| prompt.find("FIRST-LORE") < prompt.find("SECOND-LORE");
    assert!(prompts[0].contains("SECOND-LORE"), "{}", prompts[0]);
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
    let titles = |view: &Entity<AppView>, visual: &VisualTestContext| -> Vec<String> {
        editor_entries(view, visual)
            .iter()
            .map(|entry| entry.content.clone())
            .collect()
    };
    let original = titles(&view, &visual);

    click(&mut visual, ENTRY_TITLE_SELECTOR);
    press(&mut visual, filter_shortcut());
    assert_eq!(editor_part(&view, &mut visual), Some(EditorPart::Filter));
    type_into_focus(&mut visual, "LIGHT");

    assert_eq!(entry_labels(&view, &visual), ["lighthouse, entry 2 of 3"]);
    select_entry(&mut visual, 1);
    press(&mut visual, "alt-up alt-down");
    assert_eq!(titles(&view, &visual), original, "no move while filtered");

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
    assert!(hint(&view, &visual).is_some_and(|hint| hint.contains("no key")));
    assert!(rendered(&mut visual, ENTRY_HINT_SELECTOR).is_some());

    click(&mut visual, ENTRY_CONSTANT_SELECTOR);
    assert_eq!(hint(&view, &visual), None);
    assert!(rendered(&mut visual, ENTRY_HINT_SELECTOR).is_none());
    assert_eq!(entry_labels(&view, &visual)[2], "No keys, entry 3 of 3");

    select_entry(&mut visual, 0);
    type_into(&mut visual, ENTRY_DEPTH_SELECTOR, "0");
    assert!(hint(&view, &visual).is_some_and(|hint| hint.contains("depth is 0")));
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
        Some("Depth must be a whole number, 0 or more")
    );
    assert_eq!(editor_entries(&view, &visual)[0].depth, 4);
    type_into(&mut visual, ENTRY_ORDER_SELECTOR, "ten");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Depth must be a whole number, 0 or more"),
        "the depth is still not a number"
    );
}

#[gpui::test]
async fn secondary_keys_hide_and_survive_while_selective_is_off(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = world_books_startup();
    let atlas = store_atlas(&stored_database());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_world_books(&mut visual);
    edit_book(&mut visual, atlas);
    let shown = |view: &Entity<AppView>, visual: &VisualTestContext| {
        editor_value(view, visual, |editor, _| editor.secondary_shown())
    };

    assert!(!shown(&view, &visual));
    assert!(rendered(&mut visual, ENTRY_SECONDARY_KEYS_SELECTOR).is_none());
    click(&mut visual, ENTRY_SELECTIVE_SELECTOR);
    assert!(shown(&view, &visual));
    type_into(&mut visual, ENTRY_SECONDARY_KEYS_SELECTOR, "ships");

    click(&mut visual, ENTRY_SELECTIVE_SELECTOR);
    assert!(!shown(&view, &visual));
    assert!(rendered(&mut visual, ENTRY_SECONDARY_KEYS_SELECTOR).is_none());
    assert_eq!(editor_entries(&view, &visual)[0].secondary_keys, ["ships"]);

    click(&mut visual, ENTRY_SELECTIVE_SELECTOR);
    assert_eq!(
        editor_value(&view, &visual, |editor, cx| editor.secondary_key_labels(cx)),
        ["Key ships, remove with Delete"]
    );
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

    click(&mut visual, WORLD_BOOK_EDITOR_NAME_SELECTOR);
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
        editor_value(view, visual, |editor, _| editor.expanded())
    };

    assert_eq!(
        editor_value(&view, &visual, |editor, cx| editor.token_line(cx)),
        "~4 tokens"
    );
    replace_text(
        &mut visual,
        ENTRY_CONTENT_SELECTOR,
        "Ships come and go through the harbour.",
    );
    assert_ne!(
        editor_value(&view, &visual, |editor, cx| editor.token_line(cx)),
        "~4 tokens",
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
    click(&mut visual, WORLD_BOOK_EDITOR_NAME_SELECTOR);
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
    click(&mut visual, WORLD_BOOK_EDITOR_NAME_SELECTOR);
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

    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "O");
    click(&mut visual, WORLD_BOOK_EDITOR_NAME_SELECTOR);
    press(&mut visual, "tab");
    assert_focused_row(&view, &mut visual, 0, "Harbour, entry 1 of 2");
    press(&mut visual, "delete");
    assert_eq!(contents(&view, &visual), ["KEYLESS-LORE"]);
    assert_eq!(
        editor_value(&view, &visual, |editor, _| editor.selected_entry()),
        None,
        "the hidden neighbour is not selected after a delete"
    );
}
