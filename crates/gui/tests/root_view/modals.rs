//! What a modal leaves behind when it goes, whatever makes it go.

use adamantine_app::sessions_store;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_gui::app_view::REMEMBERED_DEVICE_SETTINGS_SELECTOR;
use adamantine_gui::composer_chips::{WORLD_BOOK_NEW_SELECTOR, WORLD_BOOKS_CHIP_SELECTOR};
use adamantine_gui::keyboard::{NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::{EDITOR_BACK_SELECTOR, Kind, rail_selector};
use adamantine_gui::new_chat::{
    NewChatWizard, WIZARD_NEW_PRESET_SELECTOR, WIZARD_NEXT_SELECTOR, WIZARD_PRESET_SELECTOR,
};
use adamantine_storage::db::Database;
use gpui::{TestAppContext, VisualTestContext};

use crate::late_answers::open_app_with_settings_toast;
use crate::support::*;

/// The stored database of an app that [`open_app_with_settings_toast`] opened with `key`.
fn unlocked_database(key: &DerivedKey) -> Database {
    Database::open(&adamantine_config::data_dir().join("data.db"), Some(key))
        .expect("the encrypted database opens")
}

/// Opens the Library at a new World book from the chat's World books chip.
fn new_book_from_the_chip(visual: &mut VisualTestContext) {
    click(visual, WORLD_BOOKS_CHIP_SELECTOR);
    click(visual, WORLD_BOOK_NEW_SELECTOR);
}

/// Saves a World book named Harbour that the Library's own New starts, and returns the names of
/// the books stored in `db` and how many of them the session `chat` attaches.
fn save_a_book_from_the_library(
    visual: &mut VisualTestContext,
    db: impl Fn() -> Database,
    chat: &str,
) -> (Vec<String>, usize) {
    press(visual, NEW_ITEM_KEYS);
    press(visual, SELECT_ALL_KEYS);
    type_into_focus(visual, "Harbour");
    press(visual, SAVE_DRAFT_KEYS);
    let db = db();
    let books = db.list_worldbooks().expect("the books are listed");
    let session = sessions_store::open_session(&db, chat).expect("the session opens");
    let names = books.into_iter().map(|book| book.name).collect();
    (names, session.worldbooks.len())
}

fn store_a_session(db: &mut Database) {
    sessions_store::create_session(db).expect("a session is created");
}

#[gpui::test]
async fn a_world_book_made_after_settings_took_the_librarys_place_goes_to_no_chat(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, key) = open_app_with_settings_toast(cx, store_a_session);
    allow_library_reads(&visual);
    let chat = open_id(&view, &visual).expect("a chat is open");

    new_book_from_the_chip(&mut visual);
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    press(&mut visual, "escape");
    press_library_button(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::WorldBook)));
    let stored = save_a_book_from_the_library(&mut visual, || unlocked_database(&key), &chat);

    assert_eq!(stored, (vec!["Harbour".to_owned()], 0));
}

#[gpui::test]
async fn a_world_book_made_after_the_chips_editor_was_left_goes_to_no_chat(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(store_a_session);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let chat = open_id(&view, &visual).expect("a chat is open");

    new_book_from_the_chip(&mut visual);
    click(&mut visual, EDITOR_BACK_SELECTOR);
    let stored = save_a_book_from_the_library(&mut visual, stored_database, &chat);

    assert_eq!(stored, (vec!["Harbour".to_owned()], 0));
}

#[gpui::test]
async fn a_preset_is_chosen_in_the_wizard_only_when_the_editor_it_opened_saved_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(
        cx,
        startup_after(|db| {
            import_card(db, BOB_CARD);
        }),
    );
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(BOB_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    pick(
        &mut visual,
        WIZARD_PRESET_SELECTOR,
        WIZARD_NEW_PRESET_SELECTOR.to_owned(),
    );

    click(&mut visual, EDITOR_BACK_SELECTOR);
    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Terse");
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert_eq!(stored_preset_names(), ["Default", "Terse"]);
    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::sampling_preset),
        DEFAULT_SAMPLING_PRESET_ID
    );
}
