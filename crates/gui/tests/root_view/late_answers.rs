//! What the answer of background work finds once the user has closed or reopened what asked for it.

#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(unix)]
use adamantine_app::characters::encode_picture;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::macros::Macro;
use adamantine_core::preset::DEFAULT_INSTRUCT_PRESET_ID;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::session::{Session, generate_session_id};
use adamantine_core::worldinfo::WorldBook;
use adamantine_gui::app_view::{AppView, REMEMBERED_DEVICE_SETTINGS_SELECTOR};
use adamantine_gui::composer_chips::{
    CAST_EDIT_GROUP_SELECTOR, CHARACTER_CHIP_SELECTOR, SAMPLING_CHIP_SELECTOR,
    WORLD_BOOKS_CHIP_SELECTOR, sampling_duplicate_selector, sampling_edit_selector,
    world_book_edit_selector, world_book_option_selector,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, UNSAVED_DISCARD_SELECTOR, UNSAVED_SAVE_SELECTOR,
};
use adamantine_gui::edit_group::{
    EDIT_GROUP_CANCEL_SELECTOR, EDIT_GROUP_PANEL_SELECTOR, EDIT_GROUP_SAVE_SELECTOR,
    EDIT_GROUP_SETTINGS_TAB_SELECTOR,
};
use adamantine_gui::group_settings::{SCENARIO_SELECTOR, speaker_mode_selector};
#[cfg(unix)]
use adamantine_gui::keyboard::SAVE_DRAFT_KEYS;
use adamantine_gui::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS};
#[cfg(unix)]
use adamantine_gui::library::{
    CHANGE_PICTURE_SELECTOR as LIBRARY_CHANGE_PICTURE_SELECTOR, CHARACTER_EDITOR_PICTURE_SELECTOR,
    CharacterEditor, EDITOR_NAME_ERROR_SELECTOR,
};
use adamantine_gui::library::{
    CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR, Kind, card_selector, global_preset_row_selector,
    rail_selector,
};
use adamantine_gui::new_chat::NEW_CHAT_WIZARD_SELECTOR;
use adamantine_gui::sidebar::{LIBRARY_BUTTON_SELECTOR, NEW_CHAT_SELECTOR};
use adamantine_storage::db::Database;
use gpui::{Entity, TestAppContext, VisualTestContext};
use uuid::Uuid;

use crate::support::*;

const PROMPT_ID: Uuid = Uuid::from_u128(0x5a);
const REFUSE_SESSION_CHANGES: &str =
    "CREATE TRIGGER refuse BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT, 'no'); END";
const MACRO_ROW: &str = "library-macro-row-greet";

/// Opens the app on an encrypted directory that `prepare` has filled, with the remembered-device
/// toast shown, whose button opens Settings in place of every dialog. Returns the database's key.
pub(crate) fn open_app_with_settings_toast(
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&mut Database),
) -> (Entity<AppView>, VisualTestContext, DerivedKey) {
    let startup = encrypted_dir_startup();
    let key = derived_keys(PASSKEY).db_key().clone();
    let mut db = Database::open(&adamantine_config::data_dir().join("data.db"), Some(&key))
        .expect("the encrypted database opens");
    prepare(&mut db);
    drop(db);
    let (view, mut visual) = open_visual_app_with_config(cx, remembering_config(), startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    (view, visual, key)
}

fn show_section(visual: &mut VisualTestContext, kind: Kind) {
    click(visual, leak(rail_selector(kind)));
}

/// Asks for the Library while the write that `held` holds up is under way, and shows `kind` in it
/// once that is stored.
fn reopen_library(
    visual: &mut VisualTestContext,
    kind: Kind,
    held: (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>),
) {
    click_unsettled(visual, LIBRARY_BUTTON_SELECTOR);
    store_what_waits(held, visual);
    show_section(visual, kind);
}

#[gpui::test]
async fn a_library_reopened_before_a_preset_is_duplicated_lists_the_presets(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let kind = Kind::InstructPreset;
    show_section(&mut visual, kind);
    let rows = |view: &Entity<AppView>, visual: &VisualTestContext| {
        library(view, visual).read_with(visual, |library, cx| {
            library.global_preset_rows(kind, cx).len()
        })
    };
    let before = rows(&view, &visual);
    click(
        &mut visual,
        leak(global_preset_row_selector(kind, DEFAULT_INSTRUCT_PRESET_ID)),
    );
    let held = hold_write_lock();
    press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);

    press_unsettled(&mut visual, "escape");
    reopen_library(&mut visual, kind, held);

    assert_eq!(rows(&view, &visual), before + 1);
}

#[gpui::test]
async fn a_library_reopened_before_a_system_prompt_is_deleted_lists_the_prompts(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_preset();
    let db = stored_database();
    let kept = Uuid::from_u128(0x5b);
    for (id, name) in [(PROMPT_ID, "Alpha"), (kept, "Beta")] {
        db.insert_system_prompt(id, name, "Talk.")
            .expect("the system prompt is stored");
    }
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let row = |id| leak(format!("library-system-prompt-{id}"));
    show_section(&mut visual, Kind::SystemPrompt);
    click(&mut visual, row(PROMPT_ID));
    press(&mut visual, "delete");
    let held = hold_write_lock();
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    press_unsettled(&mut visual, "escape");
    reopen_library(&mut visual, Kind::SystemPrompt, held);

    assert_eq!(rendered(&mut visual, row(PROMPT_ID)), None);
    assert!(rendered(&mut visual, row(kept)).is_some());
}

#[gpui::test]
async fn a_library_reopened_before_a_macro_is_deleted_lists_the_macros(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, key) = open_app_with_settings_toast(cx, |db| {
        for name in ["greet", "part"] {
            let stored = Macro {
                name: name.to_owned(),
                template: "Hi {{}}".to_owned(),
            };
            db.insert_macro(&stored).expect("the macro is stored");
        }
    });
    allow_library_reads(&visual);
    press_library_button(&mut visual);
    show_section(&mut visual, Kind::Macro);
    click(&mut visual, MACRO_ROW);
    press(&mut visual, "delete");
    let held = hold_write_lock_of(Some(key), String::new());
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    click_unsettled(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    press_unsettled(&mut visual, "escape");
    reopen_library(&mut visual, Kind::Macro, held);

    assert_eq!(rendered(&mut visual, MACRO_ROW), None);
    assert!(rendered(&mut visual, "library-macro-row-part").is_some());
}

/// Stores a group of Ada and Bob, as the session the app opens on.
pub(crate) fn store_group(db: &mut Database) {
    let members = [ADA_CARD, BOB_CARD].map(|card| CharacterAttachment::new(import_card(db, card)));
    let group = Session {
        characters: members.to_vec(),
        ..Session::default()
    };
    db.insert_session(&generate_session_id(), &group, None)
        .expect("the group is stored");
}

/// Opens Edit group… and chooses Directed, which the stored group does not have.
pub(crate) fn change_the_group(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    activate_window(visual);
    allow_library_reads(visual);
    click(visual, CHARACTER_CHIP_SELECTOR);
    click(visual, CAST_EDIT_GROUP_SELECTOR);
    wait_until(visual, |visual| {
        view.read_with(visual, |view, _| view.edit_group_dialog().is_some())
    });
    choose_directed(visual);
}

/// Chooses Directed in the open Edit group….
pub(crate) fn choose_directed(visual: &mut VisualTestContext) {
    click_unsettled(visual, EDIT_GROUP_SETTINGS_TAB_SELECTOR);
    click_unsettled(visual, speaker_mode_selector(ChatMode::Directed));
}

#[gpui::test]
async fn an_edited_group_that_is_not_stored_after_its_dialog_closed_says_so_in_a_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, key) = open_app_with_settings_toast(cx, store_group);
    change_the_group(&view, &mut visual);
    let held = hold_write_lock_of(Some(key), REFUSE_SESSION_CHANGES.to_owned());
    click_unsettled(&mut visual, EDIT_GROUP_SAVE_SELECTOR);

    click_unsettled(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    store_what_waits(held, &mut visual);

    assert_toast_text(&shown, "Could not save the group");
}

#[gpui::test]
async fn edit_group_takes_no_input_while_its_save_runs(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, startup_after(store_group));
    change_the_group(&view, &mut visual);
    click(&mut visual, SCENARIO_SELECTOR);
    type_into_focus(&mut visual, "A workshop.");
    let dialog = view
        .read_with(&visual, |view, _| view.edit_group_dialog().cloned())
        .expect("Edit group\u{2026} is open");
    let shown = |visual: &mut VisualTestContext| {
        dialog.read_with(visual, |dialog, cx| {
            let settings = dialog.settings().read(cx);
            (
                dialog.members(),
                settings.chat_mode(),
                settings.scenario(cx),
            )
        })
    };
    let places = |visual: &mut VisualTestContext| {
        [
            EDIT_GROUP_SAVE_SELECTOR,
            EDIT_GROUP_CANCEL_SELECTOR,
            EDIT_GROUP_PANEL_SELECTOR,
            SCENARIO_SELECTOR,
        ]
        .map(|selector| bounds_of(visual, selector))
    };
    let (asked, before) = (shown(&mut visual), places(&mut visual));
    let held = hold_write_lock();
    click_unsettled(&mut visual, EDIT_GROUP_SAVE_SELECTOR);

    assert_eq!(places(&mut visual), before);
    type_into_focus(&mut visual, " At night.");
    click_unsettled(&mut visual, SCENARIO_SELECTOR);
    type_into_focus(&mut visual, " At night.");
    press_unsettled(&mut visual, "tab enter tab space");
    click_unsettled(&mut visual, speaker_mode_selector(ChatMode::RoundRobin));
    click_unsettled(&mut visual, EDIT_GROUP_CANCEL_SELECTOR);
    press_unsettled(&mut visual, "escape");
    assert_eq!(shown(&mut visual), asked);
    assert_eq!(rendered(&mut visual, UNSAVED_DISCARD_SELECTOR), None);
    store_what_waits(held, &mut visual);

    assert!(!dialog_open(&mut visual));
    assert_typing_reaches_the_composer(&view, &mut visual);
}

#[gpui::test]
async fn edit_group_takes_input_again_once_its_save_has_failed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, startup_after(store_group));
    change_the_group(&view, &mut visual);
    click(&mut visual, SCENARIO_SELECTOR);
    type_into_focus(&mut visual, "A workshop.");
    press(&mut visual, "escape");
    stored_database()
        .execute_batch(REFUSE_SESSION_CHANGES)
        .expect("the trigger is created");
    click(&mut visual, UNSAVED_SAVE_SELECTOR);

    type_into_focus(&mut visual, " At night.");

    let scenario = view.read_with(&visual, |view, cx| {
        let dialog = view
            .edit_group_dialog()
            .expect("the dialog is open")
            .read(cx);
        assert!(dialog.error().is_some());
        dialog.settings().read(cx).scenario(cx)
    });
    assert_eq!(scenario, "A workshop. At night.");
}

#[gpui::test]
async fn a_stored_group_closes_edit_group_and_not_a_dialog_opened_over_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, startup_after(store_group));
    change_the_group(&view, &mut visual);
    let held = hold_write_lock();
    click_unsettled(&mut visual, EDIT_GROUP_SAVE_SELECTOR);

    open_dialog_on_top(&mut visual);
    store_what_waits(held, &mut visual);

    assert!(rendered(&mut visual, OPENED_SINCE_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, EDIT_GROUP_PANEL_SELECTOR), None);
}

#[gpui::test]
async fn a_created_session_closes_the_wizard_and_not_a_dialog_opened_over_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(|db| {
        import_card(db, BOB_CARD);
    });
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(BOB_NAME)));
    press(&mut visual, primary_enter());
    press(&mut visual, primary_enter());
    let held = hold_write_lock();
    press_unsettled(&mut visual, primary_enter());

    open_dialog_on_top(&mut visual);
    store_what_waits(held, &mut visual);

    assert!(rendered(&mut visual, OPENED_SINCE_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, NEW_CHAT_WIZARD_SELECTOR), None);
}

/// Opens the Library on the preset "Creative" and asks for `first` as its name, then, with that
/// still waiting for the write lock, gives up and types `second` into a new rename of the row.
fn rename_twice(
    cx: &mut TestAppContext,
    first: &str,
    second: &str,
) -> (Entity<AppView>, VisualTestContext) {
    let (startup, _, creative) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_section(&mut visual, Kind::SamplingPreset);
    click(&mut visual, preset_row(creative));
    let held = hold_write_lock();
    press_unsettled(&mut visual, "f2 ctrl-a");
    type_into_focus(&mut visual, first);
    press_unsettled(&mut visual, "enter escape f2 ctrl-a");
    type_into_focus(&mut visual, second);
    store_what_waits(held, &mut visual);
    (view, visual)
}

#[gpui::test]
async fn a_stored_rename_leaves_the_name_typed_since_into_the_same_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    let (_view, mut visual) = rename_twice(cx, "Wild", "Second!");
    press(&mut visual, "enter");

    assert_eq!(stored_preset_names(), ["Default", "Second!"]);
}

#[gpui::test]
async fn a_refused_rename_says_so_in_a_toast_and_not_at_the_name_typed_since(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);

    let (view, visual) = rename_twice(cx, "default", "Second!");

    let refusal = library(&view, &visual).read_with(&visual, |library, _| {
        library.rename_error().map(str::to_owned)
    });
    assert_eq!(refusal, None);
    assert_toast_text(&shown, "Could not rename the preset");
}

#[gpui::test]
async fn the_last_row_an_editor_is_asked_for_is_the_one_it_opens_on(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_section(&mut visual, Kind::SamplingPreset);
    click(&mut visual, preset_row(creative));
    let held = hold_write_lock();
    press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);

    for id in [creative, DEFAULT_SAMPLING_PRESET_ID] {
        click_unsettled(&mut visual, preset_row(id));
        press_unsettled(&mut visual, "enter");
    }
    store_what_waits(held, &mut visual);

    assert_eq!(editor_name(&view, &visual), "Default");
}

#[gpui::test]
async fn an_editor_asked_for_in_a_section_left_since_does_not_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let ada = import_card(&stored_database(), ADA_CARD);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let character = leak(card_selector(Kind::Character, ada.uuid()));
    for (kind, row, edit) in [
        (Kind::SamplingPreset, preset_row(creative), "enter"),
        (Kind::Character, character, "f2"),
    ] {
        show_section(&mut visual, Kind::SamplingPreset);
        click(&mut visual, preset_row(creative));
        let held = hold_write_lock();
        press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);
        click_unsettled(&mut visual, leak(rail_selector(kind)));
        click_unsettled(&mut visual, row);
        press_unsettled(&mut visual, edit);

        click_unsettled(&mut visual, leak(rail_selector(Kind::Macro)));
        store_what_waits(held, &mut visual);

        let shown = library(&view, &visual).read_with(&visual, |library, cx| {
            (library.kind(), library.breadcrumb(cx))
        });
        assert_eq!(shown, (Kind::Macro, None), "from {kind:?}");
    }
}

#[gpui::test]
async fn a_question_that_waited_does_not_open_over_an_editor_opened_meanwhile(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_section(&mut visual, Kind::SamplingPreset);
    click(&mut visual, preset_row(creative));
    let held = hold_write_lock();
    press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);

    press_unsettled(&mut visual, "delete");
    press_unsettled(&mut visual, NEW_ITEM_KEYS);
    store_what_waits(held, &mut visual);

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
}

#[gpui::test]
async fn an_editor_that_cannot_open_opens_no_library_nor_the_editor_asked_for_before(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let book = stored_database()
        .insert_worldbook(&WorldBook {
            name: "Lore".to_owned(),
            entries: Vec::new(),
        })
        .expect("the World book is stored");
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    click(&mut visual, WORLD_BOOKS_CHIP_SELECTOR);
    let held = hold_write_lock_then(format!(
        "DELETE FROM sampling_presets WHERE id = '{creative}'"
    ));
    click_unsettled(&mut visual, leak(world_book_option_selector(book)));

    click_unsettled(&mut visual, leak(world_book_edit_selector(book)));
    click_unsettled(&mut visual, SAMPLING_CHIP_SELECTOR);
    click_unsettled(&mut visual, leak(sampling_duplicate_selector(creative)));
    store_what_waits(held, &mut visual);

    assert_toast_text(&shown, "Could not duplicate the preset");
    assert!(library_closed(&view, &visual));
}

#[gpui::test]
async fn of_the_library_the_wizard_and_edit_group_the_last_one_asked_for_opens(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut book = None;
    let startup = startup_after(|db| {
        store_group(db);
        let lore = WorldBook {
            name: "Lore".to_owned(),
            entries: Vec::new(),
        };
        book = Some(db.insert_worldbook(&lore).expect("the book is stored"));
    });
    let book = book.expect("the book has an id");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    activate_window(&mut visual);
    allow_library_reads(&visual);
    let library: &[&str] = &[LIBRARY_BUTTON_SELECTOR];
    let wizard: &[&str] = &[NEW_CHAT_SELECTOR];
    let group: &[&str] = &[CHARACTER_CHIP_SELECTOR, CAST_EDIT_GROUP_SELECTOR];

    let opened = [
        (library, wizard),
        (library, group),
        (wizard, library),
        (wizard, group),
        (group, library),
        (group, wizard),
    ]
    .map(|(first, last)| {
        click(&mut visual, WORLD_BOOKS_CHIP_SELECTOR);
        let held = hold_write_lock();
        click_unsettled(&mut visual, leak(world_book_option_selector(book)));
        press_unsettled(&mut visual, "escape");
        for selector in first.iter().chain(last) {
            click_unsettled(&mut visual, selector);
        }
        store_what_waits(held, &mut visual);
        let open = view.read_with(&visual, |view, _| {
            (
                view.library().is_some(),
                view.new_chat_wizard().is_some(),
                view.edit_group_dialog().is_some(),
            )
        });
        while dialog_open(&mut visual) {
            press(&mut visual, "escape");
        }
        open
    });

    let (library, wizard, group) = (
        (true, false, false),
        (false, true, false),
        (false, false, true),
    );
    assert_eq!(opened, [wizard, group, library, group, library, wizard]);
}

#[gpui::test]
async fn edit_in_the_sampling_menu_says_when_its_preset_was_deleted_since(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let shown = capture_feedback(cx);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    stored_database()
        .delete_sampling_preset(creative)
        .expect("the preset is deleted behind the app");

    click(&mut visual, leak(sampling_edit_selector(creative)));

    assert_toast_text(&shown, "The preset no longer exists");
}

#[gpui::test]
async fn closing_the_library_drops_the_editor_or_question_that_waits_to_open(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let ada = import_card(&stored_database(), ADA_CARD);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    let after_each = ["f2", "delete"].map(|asks| {
        press_library_button(&mut visual);
        show_section(&mut visual, Kind::SamplingPreset);
        click(&mut visual, preset_row(creative));
        let held = hold_write_lock();
        press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);
        click_unsettled(&mut visual, leak(rail_selector(Kind::Character)));
        click_unsettled(
            &mut visual,
            leak(card_selector(Kind::Character, ada.uuid())),
        );
        press_unsettled(&mut visual, asks);

        click_unsettled(&mut visual, LIBRARY_CLOSE_SELECTOR);
        store_what_waits(held, &mut visual);

        type_text(&mut visual, asks);
        (dialog_open(&mut visual), composer_text(&view, &visual))
    });

    assert_eq!(
        after_each,
        [(false, "f2".to_owned()), (false, "f2delete".to_owned())]
    );
}

#[cfg(unix)]
fn picture_of_ada() -> Option<Vec<u8>> {
    stored_database()
        .load_character_picture(&character_id(ADA_NAME))
        .expect("the picture is read")
}

/// Opens the Library on Ada and chooses a picture for her whose file is read only once the hold
/// is released.
#[cfg(unix)]
fn convert_a_held_picture(
    cx: &mut TestAppContext,
    directory: &Path,
) -> (Entity<AppView>, VisualTestContext, HeldFile) {
    let (startup, _) = library_startup();
    let picture = directory.join("ada.png");
    std::fs::write(&picture, ADA_PICTURE).expect("the picture file is written");
    let held = HeldFile::new(picture.clone());
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(library_card(Kind::Character, ADA_NAME)));
    click(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);
    visual.simulate_path_prompt_response(|_| Some(vec![picture]));
    wait_until(&mut visual, |_| held.has_reader());
    (view, visual, held)
}

#[cfg(unix)]
#[gpui::test]
async fn a_picture_being_converted_holds_up_a_close_and_no_write(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (_view, mut visual, mut held) = convert_a_held_picture(cx, data_dir.path());

    click_unsettled(&mut visual, leak(library_card(Kind::Character, BOB_NAME)));
    press_unsettled(&mut visual, "delete");
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    let bob_is_stored = || {
        stored_database()
            .find_character(BOB_NAME)
            .unwrap()
            .is_some()
    };
    wait_until(&mut visual, |_| !bob_is_stored());

    assert!(!visual.simulate_close(), "the picture is not stored yet");
    held.release();
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert!(picture_of_ada().is_some());
}

#[cfg(unix)]
#[gpui::test]
async fn a_cancelled_choice_leaves_the_picture_being_converted(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (_view, mut visual, mut held) = convert_a_held_picture(cx, data_dir.path());
    let ada = leak(library_card(Kind::Character, ADA_NAME));
    click_unsettled(&mut visual, LIBRARY_CLOSE_SELECTOR);
    click_unsettled(&mut visual, LIBRARY_BUTTON_SELECTOR);
    wait_until(&mut visual, |visual| rendered(visual, ada).is_some());
    click_unsettled(&mut visual, ada);
    click_unsettled(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);

    visual.simulate_path_prompt_response(|_| None);
    visual.run_until_parked();
    held.release();
    settle_stored_work(&mut visual);

    assert!(picture_of_ada().is_some());
}

/// Opens Ada's editor while her chosen picture is still being converted, names her `name` there,
/// chooses `later` as her picture and saves.
#[cfg(unix)]
fn save_a_later_picture(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    name: &str,
    later: PathBuf,
) {
    press_unsettled(visual, "f2");
    let has_picture = |visual: &mut VisualTestContext| {
        library(view, visual).read_with(visual, |library, cx| {
            let editor = library.editor::<CharacterEditor>()?.read(cx);
            Some(editor.picture().is_some())
        })
    };
    wait_until(visual, |visual| has_picture(visual).is_some());
    press_unsettled(visual, SELECT_ALL_KEYS);
    type_into_focus(visual, name);
    click_unsettled(visual, CHARACTER_EDITOR_PICTURE_SELECTOR);
    visual.simulate_path_prompt_response(|_| Some(vec![later]));
    wait_until(visual, |visual| has_picture(visual) == Some(true));
    press_unsettled(visual, SAVE_DRAFT_KEYS);
}

#[cfg(unix)]
#[gpui::test]
async fn a_picture_saved_in_the_editor_replaces_the_one_still_being_converted(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();
    let (view, mut visual, mut held) = convert_a_held_picture(cx, data_dir.path());
    let later = data_dir.path().join("later.png");
    let bytes = include_bytes!("../../../../packaging/icons/dev.wsquarepa.Adamantine-256.png");
    std::fs::write(&later, bytes).expect("the picture file is written");

    save_a_later_picture(&view, &mut visual, ADA_NAME, later);
    wait_until(&mut visual, |_| picture_of_ada().is_some());
    held.release();
    settle_stored_work(&mut visual);

    let saved = encode_picture(bytes).expect("the picture converts");
    assert!(
        picture_of_ada() == Some(saved),
        "the earlier choice came last"
    );
}

#[cfg(unix)]
#[gpui::test]
async fn a_refused_save_of_a_later_picture_lets_another_be_chosen(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (view, mut visual, _held) = convert_a_held_picture(cx, data_dir.path());
    let later = data_dir.path().join("later.png");
    std::fs::write(&later, ADA_PICTURE).expect("the picture file is written");

    save_a_later_picture(&view, &mut visual, BOB_NAME, later);
    wait_until(&mut visual, |visual| {
        rendered(visual, EDITOR_NAME_ERROR_SELECTOR).is_some()
    });
    press_unsettled(&mut visual, "escape");
    click_unsettled(&mut visual, UNSAVED_DISCARD_SELECTOR);
    click_unsettled(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);

    assert!(visual.did_prompt_for_paths());
}
