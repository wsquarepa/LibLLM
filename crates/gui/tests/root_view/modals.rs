//! What a modal leaves behind when it goes, whatever makes it go.

use std::time::Duration;

use adamantine_app::sessions_store;
use adamantine_core::config::Config;
use adamantine_core::crypto::DerivedKey;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::regex_rules::Target;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_gui::app_view::{
    AppView, LOAN_PROGRESS_SELECTOR, OPEN_SETTINGS_KEYS, REGEX_RULES_SKIPPED_SELECTOR,
    REMEMBERED_DEVICE_SETTINGS_SELECTOR,
};
use adamantine_gui::composer_chips::{
    ChipKind, PROMPT_CHIP_SELECTOR, PROMPT_EDIT_SELECTOR, WORLD_BOOK_NEW_SELECTOR,
    WORLD_BOOKS_CHIP_SELECTOR,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, UNSAVED_CANCEL_SELECTOR, UNSAVED_DISCARD_SELECTOR,
    UNSAVED_SAVE_SELECTOR,
};
use adamantine_gui::edit_group::EDIT_GROUP_CLOSE_SELECTOR;
use adamantine_gui::keyboard::{NEW_ITEM_KEYS, PANE_FOCUS_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::editing::EDITOR_BACK_SELECTOR;
use adamantine_gui::library::{CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR, Kind, rail_selector};
use adamantine_gui::new_chat::{
    WIZARD_CLOSE_SELECTOR, WIZARD_NEW_PRESET_SELECTOR, WIZARD_NEXT_SELECTOR, WIZARD_PRESET_SELECTOR,
};
use adamantine_gui::settings_modal::{
    CLOSE_SELECTOR as SETTINGS_CLOSE_SELECTOR, Field, OPEN_PASSKEY_DIALOG_SELECTOR, Section,
    restore_selector, section_selector,
};
use adamantine_storage::db::Database;
use gpui::{
    AnyWeakEntity, Entity, Hsla, Modifiers, TestAppContext, VisualTestContext, point, px, size,
};
use gpui_component::ActiveTheme as _;

use crate::background_work::ask_for_a_session;
use crate::composer_chips::{prompt_option, startup_with_prompts, write_note};
use crate::edit_group::open_edit_group_by_key;
use crate::late_answers::{
    change_the_group, choose_directed, open_app_with_settings_toast, store_group,
};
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

fn stored_mode(db: &Database) -> ChatMode {
    let sessions = db.list_sessions().expect("the sessions are listed");
    sessions_store::open_session(db, &sessions[0].id)
        .expect("the session opens")
        .chat_mode
}

#[gpui::test]
async fn edit_group_asks_about_its_changes_before_settings_takes_its_place(
    cx: &mut TestAppContext,
) {
    for (answer, settings_open, mode) in [
        (UNSAVED_CANCEL_SELECTOR, false, ChatMode::default()),
        (UNSAVED_DISCARD_SELECTOR, true, ChatMode::default()),
        (UNSAVED_SAVE_SELECTOR, true, ChatMode::Directed),
    ] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual, key) = open_app_with_settings_toast(cx, store_group);
        open_edit_group_by_key(&view, &mut visual);
        choose_directed(&mut visual);

        click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
        assert!(guard_open(&mut visual), "nothing asked before {answer}");
        click(&mut visual, answer);

        let open = view.read_with(&visual, |view, _| {
            (
                view.edit_group_dialog().is_some(),
                view.settings_modal().is_some(),
            )
        });
        assert_eq!(open, (!settings_open, settings_open), "{answer}");
        assert_eq!(stored_mode(&unlocked_database(&key)), mode, "{answer}");
        if settings_open {
            press(&mut visual, "escape");
            assert!(
                chip_focused(&view, &mut visual, ChipKind::Character),
                "{answer}: the focus is not back where Edit group was opened from"
            );
        }
    }
}

#[gpui::test]
async fn edit_group_asks_about_its_changes_before_the_window_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, startup_after(store_group));
    change_the_group(&view, &mut visual);

    visual.simulate_close();
    visual.run_until_parked();
    assert!(
        !visual.windows().is_empty(),
        "the window closed without asking"
    );
    click(&mut visual, UNSAVED_SAVE_SELECTOR);
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

    assert_eq!(stored_mode(&stored_database()), ChatMode::Directed);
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
/// A refused value is asked for once, and does not hold the window open.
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
async fn the_library_takes_the_place_of_settings_and_of_edit_group(cx: &mut TestAppContext) {
    let open = |view: &Entity<AppView>, visual: &VisualTestContext| {
        view.read_with(visual, |view, _| {
            (
                view.library().is_some(),
                view.settings_modal().is_some(),
                view.edit_group_dialog().is_some(),
            )
        })
    };
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_a_library_toast(cx);
    press(&mut visual, OPEN_SETTINGS_KEYS);
    click(&mut visual, REGEX_RULES_SKIPPED_SELECTOR);
    assert_eq!(open(&view, &visual), (true, false, false));
    press(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    drop((view, visual));

    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_a_library_toast(cx);
    change_the_group(&view, &mut visual);
    click(&mut visual, REGEX_RULES_SKIPPED_SELECTOR);
    assert!(guard_open(&mut visual));
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert_eq!(open(&view, &visual), (true, false, false));
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.kind()),
        Kind::RegexRule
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

const OPENED: [Opened; 5] = [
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
        open: |_, visual| press(visual, NEW_ITEM_KEYS),
        by_key: true,
        changed: false,
    },
    Opened {
        name: "the Library over the wizard",
        open: |_, visual| {
            press(visual, NEW_ITEM_KEYS);
            new_preset_from_the_wizard(visual);
        },
        by_key: true,
        changed: false,
    },
    Opened {
        name: "Edit group",
        open: change_the_group,
        by_key: false,
        changed: true,
    },
];

/// The views of the open modals.
fn open_modals(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<AnyWeakEntity> {
    view.read_with(visual, |view, cx| {
        let views: [Option<AnyWeakEntity>; 5] = [
            view.library().map(|view| view.downgrade().into()),
            view.settings_modal().map(|view| view.downgrade().into()),
            view.passkey_dialog(cx).map(|view| view.downgrade().into()),
            view.new_chat_wizard().map(|view| view.downgrade().into()),
            view.edit_group_dialog().map(|view| view.downgrade().into()),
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
        EDIT_GROUP_CLOSE_SELECTOR,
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
    assert_eq!(rendered(visual, EDIT_GROUP_CLOSE_SELECTOR), None);
    press(visual, "escape");
    asked
}

#[gpui::test]
async fn a_modal_leaves_nothing_behind_however_it_goes(cx: &mut TestAppContext) {
    // The headless toast takes a click only over the first modal, so Settings comes first.
    let ways: [(&str, Leave); 3] = [
        ("Settings in its place", open_settings_instead),
        ("its close button", click_close),
        ("Escape", press_escape),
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
    use adamantine_gui::composer_chips::{CAST_EDIT_GROUP_SELECTOR, CHARACTER_CHIP_SELECTOR};
    use adamantine_gui::passkey_dialog::CHANGE_PASSKEY_SELECTOR;
    use adamantine_gui::sidebar::SETTINGS_BUTTON_SELECTOR;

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

    /// Settings waits for a `config.toml` that could not be read as the app opened, and the group
    /// is changed meanwhile.
    #[gpui::test]
    async fn settings_that_read_first_ask_about_a_group_changed_meanwhile(cx: &mut TestAppContext) {
        let _data_dir = isolated_data_dir();
        let startup = startup_after(store_group);
        std::fs::write(config_path(), "api_url = nope").expect("the config is broken");
        let (view, mut visual) = open_visual_app_with(cx, startup);
        std::fs::write(config_path(), "").expect("the config is repaired");
        let mut held = HeldFile::new(config_path());
        click_unsettled(&mut visual, SETTINGS_BUTTON_SELECTOR);
        wait_until(&mut visual, |_| held.has_reader());
        allow_library_reads(&visual);
        click_unsettled(&mut visual, CHARACTER_CHIP_SELECTOR);
        click_unsettled(&mut visual, CAST_EDIT_GROUP_SELECTOR);
        wait_until(&mut visual, |visual| {
            view.read_with(visual, |view, _| view.edit_group_dialog().is_some())
        });
        choose_directed(&mut visual);

        held.release();

        settle_stored_work(&mut visual);
        assert!(guard_open(&mut visual), "the change was dropped unasked");
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert!(view.read_with(&visual, |view, _| view.settings_modal().is_some()));
    }
}
