//! What a modal leaves behind when it goes, whatever makes it go.

use adamantine_app::sessions_store;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_gui::app_view::{OPEN_SETTINGS_KEYS, REMEMBERED_DEVICE_SETTINGS_SELECTOR};
use adamantine_gui::composer_chips::{
    PROMPT_CHIP_SELECTOR, PROMPT_EDIT_SELECTOR, WORLD_BOOK_NEW_SELECTOR, WORLD_BOOKS_CHIP_SELECTOR,
};
use adamantine_gui::keyboard::{NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::{EDITOR_BACK_SELECTOR, Kind, rail_selector};
use adamantine_gui::new_chat::{
    NewChatWizard, WIZARD_NEW_PRESET_SELECTOR, WIZARD_NEXT_SELECTOR, WIZARD_PRESET_SELECTOR,
};
use adamantine_storage::db::Database;
use gpui::{TestAppContext, VisualTestContext};

use crate::composer_chips::{prompt_option, startup_with_prompts, write_note};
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

#[gpui::test]
async fn settings_opened_while_the_library_reads_is_the_only_one_to_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, "Speak up.");
    let held = hold_write_lock();

    click_unsettled(&mut visual, PROMPT_EDIT_SELECTOR);
    press_unsettled(&mut visual, OPEN_SETTINGS_KEYS);
    store_what_waits(held, &mut visual);

    let open = view.read_with(&visual, |view, _| {
        (view.library().is_some(), view.settings_modal().is_some())
    });
    assert_eq!(open, (false, true));
}

#[cfg(unix)]
#[gpui::test]
async fn settings_in_place_of_a_rebuilds_question_keeps_the_old_index(cx: &mut TestAppContext) {
    use adamantine_app::backup_points::back_up_now;
    use adamantine_core::config::BackupConfig;
    use adamantine_gui::confirm::CONFIRM_BODY_SELECTOR;
    use adamantine_gui::settings_modal::{REBUILD_INDEX_SELECTOR, Section};

    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_app_with_settings_toast(cx, |_| {});
    let data_dir = adamantine_config::data_dir();
    for _ in 0..3 {
        back_up_now(
            &data_dir,
            Some(&derived_keys(PASSKEY)),
            &BackupConfig::default(),
        )
        .expect("a point is taken");
    }
    std::fs::remove_file(point_file(2)).expect("a point's file is removed");
    let mut held = HeldFile::new(point_file(1));
    let index = backup_index_bytes();
    allow_library_reads(&visual);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, REBUILD_INDEX_SELECTOR);
    press(&mut visual, "escape");
    held.release();
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_BODY_SELECTOR).is_some()
    });

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    let running = view.read_with(&visual, |view, _| view.data_operations().running());
    assert_eq!(
        running, None,
        "nothing can begin while the rebuild holds its operation"
    );
    assert_eq!(backup_index_bytes(), index);
}
