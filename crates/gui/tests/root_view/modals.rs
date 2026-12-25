//! What a modal leaves behind when it goes, whatever makes it go.

use std::time::Duration;

use adamantine_app::sessions_store;
use adamantine_core::config::Config;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::regex_rules::Target;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_gui::app_view::{
    AppView, LOAN_PROGRESS_SELECTOR, OPEN_SETTINGS_KEYS, REGEX_RULES_SKIPPED_SELECTOR,
    REMEMBERED_DEVICE_SETTINGS_SELECTOR,
};
use adamantine_gui::composer_chips::{
    PROMPT_CHIP_SELECTOR, WORLD_BOOK_NEW_SELECTOR, WORLD_BOOKS_CHIP_SELECTOR, prompt_edit_selector,
};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, UNSAVED_DISCARD_SELECTOR};
use adamantine_gui::keyboard::{NEW_ITEM_KEYS, PANE_FOCUS_KEYS, SAVE_DRAFT_KEYS};
#[cfg(target_os = "linux")]
use adamantine_gui::library::FILTER_SELECTOR as LIBRARY_FILTER_SELECTOR;
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::editing::EDITOR_BACK_SELECTOR;
use adamantine_gui::library::{CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR, Kind, rail_selector};
use adamantine_gui::new_chat::{
    WIZARD_CLOSE_SELECTOR, WIZARD_NEW_PRESET_SELECTOR, WIZARD_NEXT_SELECTOR, WIZARD_PRESET_SELECTOR,
};
#[cfg(target_os = "linux")]
use adamantine_gui::settings_modal::SEARCH_SELECTOR as SETTINGS_SEARCH_SELECTOR;
use adamantine_gui::settings_modal::{
    CLOSE_SELECTOR as SETTINGS_CLOSE_SELECTOR, Field, OPEN_PASSKEY_DIALOG_SELECTOR, Section,
    restore_selector, section_selector,
};
use adamantine_storage::db::Database;
use gpui::{
    AnyWeakEntity, Entity, Hsla, Modifiers, TestAppContext, VisualTestContext, point, px, size,
};
use gpui_component::ActiveTheme as _;
#[cfg(target_os = "linux")]
use gpui_component::WindowExt as _;

use crate::composer_chips::{prompt_option, startup_with_prompts, write_note};
use crate::late_answers::{open_app_with_settings_toast, store_group};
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

/// Takes the open wizard to its last step and opens the Library from there at a new preset.
fn new_preset_from_the_wizard(visual: &mut VisualTestContext) {
    press(visual, "tab");
    press(visual, "space");
    click(visual, WIZARD_NEXT_SELECTOR);
    click(visual, WIZARD_NEXT_SELECTOR);
    let new = WIZARD_NEW_PRESET_SELECTOR.to_owned();
    pick(visual, WIZARD_PRESET_SELECTOR, new);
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
    new_preset_from_the_wizard(&mut visual);

    click(&mut visual, EDITOR_BACK_SELECTOR);
    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Terse");
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert_eq!(stored_preset_names(), ["Default", "Terse"]);
    assert_eq!(
        wizard_value(&view, &visual, |wizard, _| wizard.sampling_preset()),
        DEFAULT_SAMPLING_PRESET_ID
    );
}

#[gpui::test]
async fn a_value_typed_in_settings_is_saved_when_the_window_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    type_without_leaving(&mut visual, Field::ApiUrl.selector(), "http://left.test/v1");

    assert!(!visual.simulate_close());
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

    assert_eq!(
        saved_config().api_url.as_deref(),
        Some("http://left.test/v1")
    );
}

/// The closing backup has saved what was typed in Settings and waits for a write as more is typed.
/// A refused value is asked about once.
#[gpui::test]
async fn a_value_typed_in_settings_while_the_window_closes_is_saved_too(cx: &mut TestAppContext) {
    for (typed, saved) in [
        ("http://late.test/v1", Some("http://late.test/v1")),
        ("not a url", None),
    ] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
        open_settings_at(&mut visual, Section::Connection);
        type_without_leaving(&mut visual, Field::ApiUrl.selector(), "");
        let (release, holder) = hold_write_lock();
        ask_for_a_session(&view, &mut visual);
        assert!(!visual.simulate_close());
        visual.run_until_parked();

        type_text(&mut visual, typed);
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");

        if saved.is_none() {
            wait_until(&mut visual, |visual| {
                rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
            });
            click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
        }
        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
        assert_eq!(saved_config().api_url.as_deref(), saved);
    }
}

/// Stores a rule that the app skips as it opens, with a toast that opens Library › Regex rules.
fn store_a_skipped_rule(db: &mut Database) {
    adamantine_app::regex_rules::create(db, &display_rule("(", "b", Target::User))
        .expect("the rule is stored");
}

/// Opens the app with a toast that opens Library › Regex rules.
fn open_with_a_library_toast(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let startup = startup_after(|db| {
        store_group(db);
        store_a_skipped_rule(db);
    });
    let (view, visual) = open_visual_app_with_config(cx, Config::default(), startup);
    allow_library_reads(&visual);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    (view, visual)
}

#[gpui::test]
async fn the_library_takes_the_place_of_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_a_library_toast(cx);
    press(&mut visual, OPEN_SETTINGS_KEYS);
    click(&mut visual, REGEX_RULES_SKIPPED_SELECTOR);
    assert!(view.read_with(&visual, |view, _| {
        view.library().is_some() && view.settings_modal().is_none()
    }));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 0);
    press(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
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

    click_unsettled(&mut visual, leak(prompt_edit_selector(muse)));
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
    use adamantine_gui::settings_modal::REBUILD_INDEX_SELECTOR;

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

fn window_colour(visual: &mut VisualTestContext) -> Hsla {
    visual.update(|_, cx| cx.theme().background)
}

#[gpui::test]
async fn settings_in_place_of_the_library_ends_its_theme_preview(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_app_with_settings_toast(cx, |_| {});
    let configured = window_colour(&mut visual);
    allow_library_reads(&visual);
    press_library_button(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::Theme)));
    click(&mut visual, "library-theme-row-Dark");
    click(&mut visual, action(Kind::Theme, Act::Duplicate));
    assert_ne!(window_colour(&mut visual), configured);

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    assert_eq!(window_colour(&mut visual), configured);
}

#[gpui::test]
async fn a_toasts_button_works_over_a_modal_opened_after_others(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_app_with_settings_toast(cx, |_| {});
    allow_library_reads(&visual);
    for _ in 0..3 {
        press(&mut visual, OPEN_SETTINGS_KEYS);
        assert!(dialog_open(&mut visual));
        press(&mut visual, "escape");
        assert!(!dialog_open(&mut visual));
    }
    press_library_button(&mut visual);
    assert!(view.read_with(&visual, |view, _| view.library().is_some()));

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    assert!(view.read_with(&visual, |view, _| {
        view.settings_modal().is_some() && view.library().is_none()
    }));
}

#[gpui::test]
async fn a_toasts_button_pressed_by_key_leaves_the_keyboard_in_the_composer(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_app_with_settings_toast(cx, |_| {});
    activate_window(&mut visual);
    press_until_focused(&mut visual, "tab", "Open Settings");

    activate_focused(&mut visual);

    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_some()));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 0);
    assert!(settings_has_focus(&view, &mut visual));
    press(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    assert!(composer_focused(&view, &mut visual));
}

/// The value of the text field that has the focus and what of it is selected.
#[cfg(target_os = "linux")]
fn focused_field(visual: &mut VisualTestContext) -> Option<(String, String)> {
    visual.update(|window, cx| {
        let field = window.focused_input(cx)?;
        let field = field.as_input()?.read(cx);
        Some((field.value().into(), field.selected_value().into()))
    })
}

/// Linux has no menu of its own for text fields, so the toolkit draws one.
#[cfg(target_os = "linux")]
#[gpui::test]
async fn the_menu_of_a_text_field_lies_over_the_dialog_the_field_is_in(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let all = || Some(("engine".to_owned(), "engine".to_owned()));
    let none = || Some(("engine".to_owned(), String::new()));

    for search in [LIBRARY_FILTER_SELECTOR, SETTINGS_SEARCH_SELECTOR] {
        if search == SETTINGS_SEARCH_SELECTOR {
            click(&mut visual, LIBRARY_CLOSE_SELECTOR);
            open_settings(&mut visual);
        }
        press(&mut visual, filter_shortcut());
        type_text(&mut visual, "engine");
        let pointer = bounds_of(&mut visual, search).center().map(|at| at.round());

        right_click_at(&mut visual, pointer);
        let inside = pointer + point(px(4.), px(4.));
        let menu = visual.update(|window, _| {
            let scale = window.scale_factor();
            let on_top = window.painted_quads().into_iter().rev().find(|quad| {
                quad.bounds
                    .contains(&point(inside.x.scale(scale), inside.y.scale(scale)))
            });
            on_top
                .expect("something is painted")
                .bounds
                .map(|at| px(at.as_f32() / scale))
        });
        assert_eq!(menu.origin, pointer, "{search}: {menu:?}");
        assert_eq!(focused_field(&mut visual), None);
        visual.simulate_click(
            menu.bottom_left() + point(px(20.), px(-16.)),
            Modifiers::none(),
        );
        visual.run_until_parked();
        assert_eq!(focused_field(&mut visual), all(), "{search}");

        press(&mut visual, "end");
        right_click_at(&mut visual, pointer);
        assert_eq!(focused_field(&mut visual), None);
        press(&mut visual, "escape");
        assert_eq!(focused_field(&mut visual), none(), "{search}");
        assert!(dialog_open(&mut visual), "{search}");
    }
}

/// The toolkit binds Shift+Insert too, and a menu names the key bound last.
#[cfg(target_os = "linux")]
#[gpui::test]
async fn the_menu_of_a_text_field_names_ctrl_v_and_shift_insert_pastes_too(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    press(&mut visual, filter_shortcut());
    paste_into_focus(&mut visual, "engine");
    press(&mut visual, "shift-insert");
    assert_eq!(
        focused_field(&mut visual),
        Some(("engineengine".to_owned(), String::new()))
    );

    press(&mut visual, "ctrl-a");
    right_click(&mut visual, LIBRARY_FILTER_SELECTOR);
    for key in ["ctrl-x", "ctrl-c", "ctrl-v", "ctrl-a"] {
        let named = rendered(&mut visual, leak(format!("kbd:{key}")));
        assert!(named.is_some(), "{key}");
    }
}

/// Opens one modal, or one over another, from the sidebar row that has the focus.
struct Opened {
    name: &'static str,
    open: fn(&Entity<AppView>, &mut VisualTestContext),
    /// Whether it is asked for by key, so that the row gets the focus back. One opened by mouse
    /// gives it to the composer.
    by_key: bool,
    /// Whether it has changes to ask about.
    changed: bool,
}

const OPENED: [Opened; 4] = [
    Opened {
        name: "Settings",
        open: |_, visual| press(visual, OPEN_SETTINGS_KEYS),
        by_key: true,
        changed: false,
    },
    Opened {
        name: "Settings at the passkey form",
        open: |_, visual| {
            press(visual, OPEN_SETTINGS_KEYS);
            click(visual, section_selector(Section::DataSecurity));
            click(visual, OPEN_PASSKEY_DIALOG_SELECTOR);
        },
        by_key: true,
        changed: false,
    },
    Opened {
        name: "the wizard",
        open: open_wizard,
        by_key: false,
        changed: false,
    },
    Opened {
        name: "the Library over the wizard",
        open: |view, visual| {
            open_wizard(view, visual);
            new_preset_from_the_wizard(visual);
        },
        by_key: false,
        changed: false,
    },
];

/// The views of the open modals.
fn open_modals(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<AnyWeakEntity> {
    view.read_with(visual, |view, cx| {
        let views: [Option<AnyWeakEntity>; 4] = [
            view.library().map(|view| view.downgrade().into()),
            view.settings_modal().map(|view| view.downgrade().into()),
            view.passkey_dialog(cx).map(|view| view.downgrade().into()),
            view.new_chat_wizard().map(|view| view.downgrade().into()),
        ];
        views.into_iter().flatten().collect()
    })
}

/// Leaves the modal on top, and returns whether that asked about changes.
type Leave = fn(&mut VisualTestContext) -> bool;

/// Answers Discard if the unsaved-changes guard asks, and returns whether it did.
fn discard_changes(visual: &mut VisualTestContext) -> bool {
    let asked = guard_open(visual);
    if asked {
        click(visual, UNSAVED_DISCARD_SELECTOR);
    }
    asked
}

fn click_close(visual: &mut VisualTestContext) -> bool {
    let top = [
        LIBRARY_CLOSE_SELECTOR,
        SETTINGS_CLOSE_SELECTOR,
        WIZARD_CLOSE_SELECTOR,
    ]
    .into_iter()
    .find(|button| rendered(visual, button).is_some())
    .expect("a modal has a close button");
    click(visual, top);
    discard_changes(visual)
}

fn press_escape(visual: &mut VisualTestContext) -> bool {
    press(visual, "escape");
    discard_changes(visual)
}

/// Opens Settings in place of every modal from its toast, and closes it again.
fn open_settings_instead(visual: &mut VisualTestContext) -> bool {
    click(visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    let asked = discard_changes(visual);
    assert!(rendered(visual, SETTINGS_CLOSE_SELECTOR).is_some());
    assert_eq!(rendered(visual, LIBRARY_CLOSE_SELECTOR), None);
    assert_eq!(rendered(visual, WIZARD_CLOSE_SELECTOR), None);
    press(visual, "escape");
    asked
}

#[gpui::test]
async fn a_modal_leaves_nothing_behind_however_it_goes(cx: &mut TestAppContext) {
    let ways: [(&str, Leave); 3] = [
        ("its close button", click_close),
        ("Escape", press_escape),
        ("Settings in its place", open_settings_instead),
    ];
    for Opened {
        name,
        open,
        by_key,
        changed,
    } in OPENED
    {
        let _data_dir = isolated_data_dir();
        let (view, mut visual, _) = open_app_with_settings_toast(cx, store_group);
        // So tall that the toast is above every modal and covers none of their buttons.
        visual.simulate_resize(size(px(1200.), px(4000.)));
        activate_window(&mut visual);
        allow_library_reads(&visual);
        for (way, leave) in ways {
            press(&mut visual, PANE_FOCUS_KEYS[0]);
            press(&mut visual, "down");
            let row = visual.update(|window, cx| window.focused(cx));
            open(&view, &mut visual);
            let views = open_modals(&view, &visual);
            assert!(!views.is_empty(), "{name} opens");

            let corner = visual.update(|window, _| window.viewport_size().height - px(4.));
            visual.simulate_click(point(px(4.), corner), Modifiers::none());
            settle_stored_work(&mut visual);
            assert_eq!(open_modals(&view, &visual), views, "{name}: click outside");

            // One over another, and an editor or form in a modal, each go on their own.
            let mut asked = false;
            for _ in 0..4 {
                if dialog_open(&mut visual) {
                    asked |= leave(&mut visual);
                }
            }

            let left = format!("{name}, left by {way}");
            assert_eq!(asked, changed, "{left}");
            assert!(!dialog_open(&mut visual), "{left}");
            assert_eq!(open_modals(&view, &visual), [], "{left}");
            assert!(!views.iter().any(AnyWeakEntity::is_upgradable), "{left}");
            let running = view.read_with(&visual, |view, _| view.data_operations().running());
            assert_eq!(running, None, "{left}");
            if by_key {
                assert_eq!(
                    visual.update(|window, cx| window.focused(cx)),
                    row,
                    "{left}"
                );
            } else {
                assert!(composer_focused(&view, &mut visual), "{left}");
            }
        }
    }
}

/// The restore has covered the window and waits for a write before it takes the database.
#[gpui::test]
async fn no_modal_takes_the_place_of_the_cover_over_a_restore(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = startup_after(store_a_skipped_rule);
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);
    let held = hold_write_lock();
    ask_for_a_session(&view, &mut visual);
    click_unsettled(&mut visual, leak(restore_selector(&point)));
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |visual| input_blocked(&view, visual));

    click_unsettled(&mut visual, REGEX_RULES_SKIPPED_SELECTOR);

    assert_toast_mentions(&feedback, &["Wait for the work on screen to finish"]);
    assert_eq!(
        toast_count(&mut visual),
        2,
        "the skipped rules and the wait"
    );
    click_unsettled(&mut visual, REGEX_RULES_SKIPPED_SELECTOR);
    assert_eq!(
        toast_count(&mut visual),
        2,
        "asking again replaces the wait toast"
    );
    let covered = rendered(&mut visual, LOAN_PROGRESS_SELECTOR).is_some();
    let open = view.read_with(&visual, |view, _| {
        (view.library().is_some(), view.settings_modal().is_some())
    });
    store_what_waits(held, &mut visual);
    assert!(covered, "the cover is gone while the restore waits");
    assert_eq!(open, (false, true));
}

/// What happens to a modal, or to what asks for one, while a file that the app reads is held.
#[cfg(unix)]
mod while_held {
    use adamantine_config::config_path;
    use adamantine_gui::passkey_dialog::CHANGE_PASSKEY_SELECTOR;

    use super::*;
    use crate::background_work::ask_for_a_passkey_change;

    #[gpui::test]
    async fn no_modal_takes_the_place_of_a_passkey_change_that_waits(cx: &mut TestAppContext) {
        let feedback = capture_feedback(cx);
        let _data_dir = isolated_data_dir();
        let startup = encrypted_dir_startup();
        store_a_skipped_rule(&mut unlocked_database(derived_keys(PASSKEY).db_key()));
        std::fs::write(config_path(), "").expect("the config is written");
        let (view, mut visual) = open_visual_app_with(cx, startup);
        unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
        allow_library_reads(&visual);
        advance_feedback_clock(&visual, Duration::from_secs(1));
        ask_for_a_passkey_change(&mut visual);
        let settings = std::fs::read(config_path()).expect("the config reads");
        let mut held = HeldFile::new(config_path());
        click_unsettled(&mut visual, CHANGE_PASSKEY_SELECTOR);
        wait_until(&mut visual, |_| held.has_reader());

        click_unsettled(&mut visual, REGEX_RULES_SKIPPED_SELECTOR);

        assert_toast_mentions(&feedback, &["Wait for the work on screen to finish"]);
        let waits = view.read_with(&visual, |view, cx| {
            view.library().is_none() && view.passkey_dialog(cx).is_some()
        });
        // The held file can be read once, and the change goes on to read the config again.
        std::fs::remove_file(config_path()).expect("the file is taken away");
        std::fs::write(config_path(), settings).expect("the config is back");
        held.release();
        settle_stored_work(&mut visual);
        assert!(waits, "the change was dropped for the Library");
        wait_until(&mut visual, |visual| {
            view.read_with(visual, |view, cx| view.passkey_dialog(cx).is_none())
        });
        let changed = derived_keys(NEW_PASSKEY);
        unlocked_database(changed.db_key());
    }
}
