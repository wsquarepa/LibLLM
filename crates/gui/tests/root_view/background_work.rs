//! The one queue every write joins: closing, restoring, replacing the database and changing the
//! passkey wait for it.

use std::time::{Duration, Instant};

use adamantine_app::data_dir::set_up_passkey;
use adamantine_app::display::DisplaySettings;
use adamantine_app::regex_rules;
use adamantine_app::sessions_store;
use adamantine_core::character::CharacterId;
use adamantine_core::config::Config;
use adamantine_core::macros::Macro;
use adamantine_core::regex_rules::{RegexRule, Scope, Target as RuleTarget};
use adamantine_core::session::{Message, Session, generate_session_id};
use adamantine_gui::app_view::{
    AppView, LOAN_PROGRESS_SELECTOR, OPEN_SETTINGS_KEYS, REMEMBERED_DEVICE_SETTINGS_SELECTOR,
};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::keyboard::DUPLICATE_ITEM_KEYS;
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::{Kind, object_selector, rail_selector};
use adamantine_gui::passkey_dialog::CHANGE_PASSKEY_SELECTOR;
use adamantine_gui::settings_modal::{
    OPEN_PASSKEY_DIALOG_SELECTOR, REPLACE_DATABASE_SELECTOR, Section, TLS_SELECTOR,
    restore_selector, section_selector,
};
use adamantine_storage::db::Database;
use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::support::*;

/// Long enough for work that does not wait for the write lock to have shown that it did not.
const HELD_FOR: Duration = Duration::from_millis(1500);
/// Far longer than the writes queued take once nothing holds them.
const WRITTEN_WITHIN: Duration = Duration::from_secs(10);
const PROMPT_ID: Uuid = Uuid::from_u128(0x5a);

/// One kind of write, asked for in the window as the user does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Write {
    Fork,
    WizardChat,
    SystemPrompt,
    RegexRule,
    Preset,
}

impl Write {
    const ALL: [Self; 5] = [
        Self::Fork,
        Self::WizardChat,
        Self::SystemPrompt,
        Self::RegexRule,
        Self::Preset,
    ];

    /// Goes to where the write is asked for, up to the last key.
    fn prepare(self, view: &Entity<AppView>, visual: &mut VisualTestContext) {
        match self {
            Self::Fork => focus_message(visual, 1),
            Self::WizardChat => {
                open_wizard(view, visual);
                click(visual, leak(new_chat_card(BOB_NAME)));
                press(visual, primary_enter());
                press(visual, primary_enter());
            }
            Self::SystemPrompt => {
                show_library(visual, Kind::SystemPrompt);
                click(visual, leak(format!("library-system-prompt-{PROMPT_ID}")));
                keys(visual, "delete");
            }
            Self::RegexRule => {
                let rule = stored_database()
                    .list_regex_rules()
                    .expect("the rules are listed")[0]
                    .id;
                show_library(visual, Kind::RegexRule);
                click(visual, leak(object_selector(Kind::RegexRule, rule)));
            }
            Self::Preset => {
                show_library(visual, Kind::SamplingPreset);
                let creative = stored_database()
                    .list_sampling_presets()
                    .expect("the presets are listed")
                    .into_iter()
                    .find(|preset| preset.name == "Creative")
                    .expect("Creative is stored")
                    .id;
                click(visual, preset_row(creative));
            }
        }
    }

    /// Asks for the write and leaves it in flight.
    fn ask(self, visual: &mut VisualTestContext) {
        match self {
            Self::Fork => press_unsettled(visual, "f"),
            Self::WizardChat => press_unsettled(visual, primary_enter()),
            Self::SystemPrompt => click_unsettled(visual, CONFIRM_ACCEPT_SELECTOR),
            Self::RegexRule => press_unsettled(visual, "space"),
            Self::Preset => press_unsettled(visual, DUPLICATE_ITEM_KEYS),
        }
    }

    fn is_stored_in(self, db: &Database) -> bool {
        match self {
            Self::Fork | Self::WizardChat => {
                sessions_store::list_sessions(db, &DisplaySettings::new(&[], None))
                    .expect("the sessions are listed")
                    .len()
                    == 2
            }
            Self::SystemPrompt => db.load_system_prompt(PROMPT_ID).is_err(),
            Self::RegexRule => {
                !db.list_regex_rules().expect("the rules are listed")[0]
                    .rule
                    .enabled
            }
            Self::Preset => db
                .list_sampling_presets()
                .expect("the presets are listed")
                .iter()
                .any(|preset| preset.name == "Creative (copy)"),
        }
    }
}

fn show_library(visual: &mut VisualTestContext, kind: Kind) {
    allow_library_reads(visual);
    press_library_button(visual);
    click(visual, leak(rail_selector(kind)));
    keys(visual, filter_shortcut());
}

/// Opens Settings › Data & security over whatever is open, with writes left in flight.
pub(crate) fn show_data_security(visual: &mut VisualTestContext) {
    press_unsettled(visual, OPEN_SETTINGS_KEYS);
    click_unsettled(visual, section_selector(Section::DataSecurity));
}

/// What each [`Write`] needs: an open session of four messages, the character Bob, the preset
/// "Creative", a system prompt and a regex rule.
fn prepare_database(db: &mut Database) {
    let mut session = Session::default();
    let mut parent = None;
    for (role, text) in FOUR_MESSAGES {
        parent = Some(
            session
                .tree
                .push(parent, Message::new(role, text.to_owned())),
        );
    }
    db.insert_session(&generate_session_id(), &session, None)
        .expect("the session is stored");
    import_card(db, r#"{"name": "Bob Builder", "description": "Builds."}"#);
    store_preset(db, "Creative", 1.3);
    db.insert_system_prompt(PROMPT_ID, "Alpha", "Talk.")
        .expect("the system prompt is stored");
    let rule = RegexRule {
        name: "spelling".to_owned(),
        pattern: "colour".to_owned(),
        replacement: "color".to_owned(),
        scopes: [Scope::Display].into(),
        targets: [RuleTarget::Assistant].into(),
        enabled: true,
    };
    regex_rules::create(db, &rule).expect("the rule is stored");
}

fn encrypted_startup() -> Startup {
    let dir = adamantine_config::data_dir();
    let (mut opened, _) =
        set_up_passkey(&dir, passkey(PASSKEY)).expect("encrypted database is created");
    prepare_database(&mut opened.database);
    drop(opened);
    launch::acquire(&Target::explicit(&dir))
}

/// Lets the app run while the write lock is held, long enough for work that does not wait for
/// the write to have gone ahead.
pub(crate) fn run_while_held(visual: &mut VisualTestContext) {
    let started = Instant::now();
    while started.elapsed() < HELD_FOR {
        visual.run_until_parked();
        std::thread::sleep(WAIT_STEP);
    }
}

#[gpui::test]
async fn closing_waits_for_a_write_of_every_kind(cx: &mut TestAppContext) {
    let mut went_ahead = Vec::new();
    for write in Write::ALL {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_visual_app_with(cx, startup_after(prepare_database));
        write.prepare(&view, &mut visual);
        let (release, holder) = hold_write_lock();
        write.ask(&mut visual);

        assert!(!visual.simulate_close(), "{write:?}");
        run_while_held(&mut visual);
        let closed = cx.update(|cx| cx.windows().is_empty());
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");
        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

        if closed {
            went_ahead.push(write);
        } else {
            assert!(write.is_stored_in(&stored_database()), "{write:?}");
        }
    }
    assert_eq!(went_ahead, [], "the window closed over these writes");
}

#[gpui::test]
async fn a_restore_waits_for_a_write_so_the_safety_copy_holds_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(prepare_database);
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    Write::Fork.prepare(&view, &mut visual);
    let (release, holder) = hold_write_lock();
    Write::Fork.ask(&mut visual);

    show_data_security(&mut visual);
    show_listed_points(&view, &mut visual, 1);
    click_unsettled(&mut visual, leak(restore_selector(&point)));
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    run_while_held(&mut visual);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_for_restore(&view, &mut visual);

    assert!(Write::Fork.is_stored_in(&safety_copy()));
    assert!(!Write::Fork.is_stored_in(&stored_database()));
}

#[gpui::test]
async fn a_restore_waits_for_a_reader_to_close_its_connection(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let startup = startup_after(prepare_database);
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    store_macro("greet", "Hello {{1}}!");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    paste_into_composer(&mut visual, "/macro greet Ada");
    let reader = view.update(&mut visual, |view, _| view.hold_macro_lookups());
    press_enter(&mut visual);
    show_data_security(&mut visual);
    show_listed_points(&view, &mut visual, 1);
    click_unsettled(&mut visual, leak(restore_selector(&point)));
    let stored = || std::fs::read(data_dir.path().join("data.db")).expect("the database reads");
    let before = stored();

    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    run_while_held(&mut visual);
    let waited = rendered(&mut visual, LOAN_PROGRESS_SELECTOR).is_some();
    let unchanged = stored() == before;
    drop(reader);
    wait_for_restore(&view, &mut visual);

    assert!(waited, "the restore ended while the reader was open");
    assert!(unchanged, "the database was replaced under the reader");
    assert_eq!(rendered(&mut visual, LOAN_PROGRESS_SELECTOR), None);
    assert_eq!(
        stored_database()
            .list_macros()
            .expect("the macros are listed"),
        []
    );
}

#[cfg(unix)]
#[gpui::test]
async fn a_restore_waits_for_an_attached_file_being_read(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let startup = startup_after(prepare_database);
    adamantine_config::save(&Config::default()).expect("the config is saved");
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let notes = data_dir.path().join("notes.txt");
    std::fs::write(&notes, "Notes").expect("the file is written");
    let mut config = HeldFile::new(adamantine_config::config_path());
    attach(&mut visual, &[notes]);
    wait_until(&mut visual, |_| config.has_reader());
    // A held file can be read once, and what follows reads the config too.
    std::fs::remove_file(adamantine_config::config_path()).expect("the file is taken away");
    adamantine_config::save(&Config::default()).expect("the config is saved");
    show_data_security(&mut visual);
    show_listed_points(&view, &mut visual, 1);
    click_unsettled(&mut visual, leak(restore_selector(&point)));

    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    run_while_held(&mut visual);
    let waited = rendered(&mut visual, LOAN_PROGRESS_SELECTOR).is_some();
    config.release();
    wait_for_restore(&view, &mut visual);

    assert!(waited, "the restore ended while the settings were read");
}

#[gpui::test]
async fn a_close_that_waits_for_a_write_waits_for_a_restore_begun_meanwhile(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (logged, _guard) = capture_log_messages();
    let startup = startup_after(prepare_database);
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    turn_backups_off_in_the_config_file();
    Write::Fork.prepare(&view, &mut visual);
    assert!(!visual.simulate_close(), "the window waits for the backup");
    wait_for_the_closing_backup_to_begin(&view, &mut visual);
    let (release, holder) = hold_write_lock();
    Write::Fork.ask(&mut visual);
    wait_for_the_closing_backup_to_end(&view, &mut visual);

    show_data_security(&mut visual);
    show_listed_points(&view, &mut visual, 1);
    click_unsettled(&mut visual, leak(restore_selector(&point)));
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

    assert!(Write::Fork.is_stored_in(&safety_copy()), "the restore ran");
    assert!(!Write::Fork.is_stored_in(&stored_database()));
    assert!(
        !logged
            .lock()
            .expect("the log is not poisoned")
            .contains(&"app_view.close_writes".to_owned()),
        "the close the restore held is answered as a new request, not abandoned"
    );
}

/// The database a restore replaced, opened as the safety copy it left.
pub(crate) fn safety_copy() -> Database {
    let copies = adamantine_config::data_dir().join("pre_restore");
    let copy = std::fs::read_dir(copies)
        .expect("a safety copy was made")
        .map(|entry| entry.expect("the entry reads").path())
        .find(|path| path.extension().is_some_and(|extension| extension == "db"))
        .expect("the safety copy is a database");
    Database::open(&copy, None).expect("the safety copy opens")
}

#[gpui::test]
async fn a_restore_waits_for_a_session_write_asked_for_while_its_dialog_is_open(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(prepare_database);
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    show_data_security(&mut visual);
    show_listed_points(&view, &mut visual, 1);
    click_unsettled(&mut visual, leak(restore_selector(&point)));
    let (release, holder) = hold_write_lock();
    ask_for_a_session(&view, &mut visual);

    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    run_while_held(&mut visual);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_for_restore(&view, &mut visual);

    assert_eq!(session_count(&safety_copy()), 2);
    assert_eq!(session_count(&stored_database()), 1);
}

fn session_count(db: &Database) -> usize {
    sessions_store::list_sessions(db, &DisplaySettings::new(&[], None))
        .expect("the sessions are listed")
        .len()
}

#[gpui::test]
async fn replacing_the_database_waits_for_a_write_so_the_backup_holds_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, startup_after(prepare_database));
    let (_copy_dir, copy) = plaintext_copy_with_session("copied", "From the file");
    Write::Fork.prepare(&view, &mut visual);
    let (release, holder) = hold_write_lock();
    Write::Fork.ask(&mut visual);

    show_data_security(&mut visual);
    click_unsettled(&mut visual, REPLACE_DATABASE_SELECTOR);
    visual.simulate_path_prompt_response(move |_| Some(vec![copy]));
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    run_while_held(&mut visual);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_for_restore(&view, &mut visual);

    let points = indexed_points_newest_first();
    let dir = adamantine_config::data_dir();
    let point = adamantine_backup::restore::replay_point(&dir, &points[0], None, None)
        .expect("the point replays");
    let replayed = dir.join("replayed.db");
    point
        .open()
        .and_then(|backup| backup.execute("VACUUM INTO ?1", [replayed.to_str()]))
        .expect("the point is written to a file");
    let replayed = Database::open(&replayed, None).expect("the point opens");
    assert!(Write::Fork.is_stored_in(&replayed));
    assert!(!Write::Fork.is_stored_in(&stored_database()));
}

/// Fills in the passkey form of Settings, up to the button that changes the passkey.
pub(crate) fn ask_for_a_passkey_change(visual: &mut VisualTestContext) {
    show_data_security(visual);
    click_unsettled(visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    for text in [PASSKEY, NEW_PASSKEY, NEW_PASSKEY] {
        type_into_focus(visual, text);
        press_unsettled(visual, "tab");
    }
}

#[gpui::test]
async fn a_passkey_change_waits_for_a_write(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_visual_app_with_config(cx, Config::default(), encrypted_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    settle_stored_work(&mut visual);
    ask_for_a_passkey_change(&mut visual);
    let (release, holder) =
        hold_write_lock_of(Some(derived_keys(PASSKEY).db_key().clone()), String::new());
    ask_for_a_session(&view, &mut visual);

    click_unsettled(&mut visual, CHANGE_PASSKEY_SELECTOR);
    run_while_held(&mut visual);
    press_unsettled(&mut visual, "escape");
    let form = view.read_with(&visual, |view, cx| view.passkey_dialog(cx).cloned());
    assert!(
        form.is_some_and(|form| form.read_with(&visual, |form, _| form.is_busy())),
        "the form waits with the change it asked for"
    );
    let began = data_dir.path().join("backups").exists();
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| view.passkey_dialog(cx).is_none())
    });
    settle_stored_work(&mut visual);

    assert!(!began, "the change began before the write was stored");
    let db = Database::open(
        &data_dir.path().join("data.db"),
        Some(derived_keys(NEW_PASSKEY).db_key()),
    )
    .expect("the database opens under the new passkey");
    assert_eq!(session_count(&db), 2);
}

/// The write is asked for while the change still reads its backup settings.
#[cfg(unix)]
#[gpui::test]
async fn a_passkey_change_waits_for_a_write_asked_for_as_it_begins(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let startup = encrypted_startup();
    adamantine_config::save(&Config::default()).expect("the config is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, Config::default(), startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    settle_stored_work(&mut visual);
    ask_for_a_passkey_change(&mut visual);
    let mut config = HeldFile::new(adamantine_config::config_path());
    click_unsettled(&mut visual, CHANGE_PASSKEY_SELECTOR);
    wait_until(&mut visual, |_| config.has_reader());
    let (release, holder) =
        hold_write_lock_of(Some(derived_keys(PASSKEY).db_key().clone()), String::new());

    // A held file can be read once, and storing the session reads the config too.
    std::fs::remove_file(adamantine_config::config_path()).expect("the file is taken away");
    adamantine_config::save(&Config::default()).expect("the config is saved");
    ask_for_a_session(&view, &mut visual);
    config.release();
    run_while_held(&mut visual);
    let began = data_dir.path().join("backups").exists();
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| view.passkey_dialog(cx).is_none())
    });
    settle_stored_work(&mut visual);

    assert!(!began, "the change began before the write was stored");
}

/// A Macro looked up as the form opened sends its message under the form.
#[gpui::test]
async fn a_passkey_change_is_refused_while_a_reply_that_began_under_its_form_streams(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![vec!["Half a".to_owned()]]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let startup = encrypted_startup();
    Database::open(
        &adamantine_config::data_dir().join("data.db"),
        Some(derived_keys(PASSKEY).db_key()),
    )
    .expect("the database opens")
    .insert_macro(&Macro {
        name: "greet".to_owned(),
        template: "Hello {{1}}!".to_owned(),
    })
    .expect("the macro is stored");
    let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    paste_into_composer(&mut visual, "/macro greet Ada");
    let hold = view.update(&mut visual, |view, _| view.hold_macro_lookups());
    press_enter(&mut visual);
    ask_for_a_passkey_change(&mut visual);
    drop(hold);
    wait_until(&mut visual, |visual| is_generating(&view, visual));

    click_unsettled(&mut visual, CHANGE_PASSKEY_SELECTOR);
    run_while_held(&mut visual);

    let form = view
        .read_with(&visual, |view, cx| view.passkey_dialog(cx).cloned())
        .expect("the form is open");
    assert_eq!(
        form.read_with(&visual, |form, _| form.error().map(str::to_owned)),
        Some("Wait for the reply to finish before changing the passkey.".to_owned())
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_macro_looked_up_before_a_restore_is_not_run_in_the_restored_database(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(prepare_database);
    store_macro("greet", "Hello {{1}}!");
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let invocation = "/macro greet Ada";
    paste_into_composer(&mut visual, invocation);
    let hold = view.update(&mut visual, |view, _| view.hold_macro_lookups());
    press_enter(&mut visual);

    show_data_security(&mut visual);
    show_listed_points(&view, &mut visual, 1);
    click_unsettled(&mut visual, leak(restore_selector(&point)));
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert!(input_blocked(&view, &visual), "the restore is under way");
    drop(hold);
    wait_until(&mut visual, |visual| {
        !input_blocked(&view, visual) && restore_result(&view, visual).is_some()
    });
    settle_stored_work(&mut visual);

    assert_eq!(composer_text(&view, &visual), invocation);
}

#[gpui::test]
async fn a_read_under_way_when_a_restore_begins_shows_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(prepare_database);
    store_macro("greet", "Hello {{1}}!");
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    paste_into_composer(&mut visual, "/macro greet Ada");
    stored_database()
        .delete_macro("greet")
        .expect("the macro is deleted");
    let hold = view.update(&mut visual, |view, _| view.hold_macro_lookups());
    press_enter(&mut visual);
    show_data_security(&mut visual);
    show_listed_points(&view, &mut visual, 1);
    click_unsettled(&mut visual, leak(restore_selector(&point)));
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    drop(hold);
    wait_for_restore(&view, &mut visual);

    let note = chat_value(&view, &visual, |chat, _| chat.note().map(str::to_owned));
    assert_eq!(
        note, None,
        "the lookup found no macro, which is no longer so"
    );
}

#[gpui::test]
async fn the_drawer_lists_the_macros_of_the_restored_database(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(prepare_database);
    store_macro("greet", "Hello {{1}}!");
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    store_macro("grumble", "Ugh");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    paste_into_composer(&mut visual, "/macro gr");
    assert_eq!(drawer_macros(&view, &visual).len(), 2);

    show_data_security(&mut visual);
    show_listed_points(&view, &mut visual, 1);
    click_unsettled(&mut visual, leak(restore_selector(&point)));
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |visual| {
        !input_blocked(&view, visual) && restore_result(&view, visual).is_some()
    });
    settle_stored_work(&mut visual);

    assert_eq!(
        drawer_macros(&view, &visual),
        [("greet".to_owned(), "Hello {{1}}!".to_owned())]
    );
}

#[gpui::test]
async fn the_end_of_a_loan_closes_its_own_dialog_and_not_one_opened_over_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(prepare_database);
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    Write::RegexRule.prepare(&view, &mut visual);
    let (release, holder) = hold_write_lock();
    Write::RegexRule.ask(&mut visual);
    press_unsettled(&mut visual, "escape");
    show_data_security(&mut visual);
    show_listed_points(&view, &mut visual, 1);
    click_unsettled(&mut visual, leak(restore_selector(&point)));
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    open_dialog_on_top(&mut visual);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| !input_blocked(&view, visual));
    settle_stored_work(&mut visual);

    assert!(rendered(&mut visual, OPENED_SINCE_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, LOAN_PROGRESS_SELECTOR), None);
}

#[gpui::test]
async fn a_change_to_the_configuration_waits_for_the_database_write_before_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, startup_after(prepare_database));
    Write::Fork.prepare(&view, &mut visual);
    let (release, holder) = hold_write_lock();
    Write::Fork.ask(&mut visual);

    press_unsettled(&mut visual, OPEN_SETTINGS_KEYS);
    click_unsettled(&mut visual, section_selector(Section::Connection));
    click_unsettled(&mut visual, TLS_SELECTOR);
    run_while_held(&mut visual);
    let overtook = adamantine_config::load()
        .expect("the configuration loads")
        .tls_skip_verify;
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert!(!overtook, "the configuration was written first");
    assert!(saved_config().tls_skip_verify);
    assert!(Write::Fork.is_stored_in(&stored_database()));
}

/// Changes a setting while a held write of the database is under way. Returns what lets the writes
/// go on.
fn change_a_setting_behind_a_held_write(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
) -> impl FnOnce() + use<> {
    Write::Fork.prepare(view, visual);
    let (release, holder) = hold_write_lock();
    Write::Fork.ask(visual);
    press_unsettled(visual, OPEN_SETTINGS_KEYS);
    click_unsettled(visual, section_selector(Section::Connection));
    click_unsettled(visual, TLS_SELECTOR);
    move || {
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");
    }
}

#[gpui::test]
async fn a_setting_changed_right_before_the_window_closes_is_saved_by_then(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, startup_after(prepare_database));
    let release = change_a_setting_behind_a_held_write(&view, &mut visual);

    assert!(!visual.simulate_close());
    release();
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

    assert!(saved_config().tls_skip_verify);
}

#[gpui::test]
async fn a_setting_changed_right_before_the_platform_quits_is_saved_without_the_foreground(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, startup_after(prepare_database));
    let release = change_a_setting_behind_a_held_write(&view, &mut visual);

    cx.quit();
    release();

    let quit = Instant::now();
    while !saved_config().tls_skip_verify {
        assert!(quit.elapsed() < WRITTEN_WITHIN, "the change is lost");
        std::thread::sleep(WAIT_STEP);
    }
}

fn encrypted_database() -> Database {
    Database::open(
        &adamantine_config::data_dir().join("data.db"),
        Some(derived_keys(PASSKEY).db_key()),
    )
    .expect("the encrypted database opens")
}

/// Confirms deleting Bob in the Library while the write lock is held, then opens Settings in place
/// of every other dialog by the remembered-device toast, and runs `sql` just before the delete.
fn delete_bob_then_open_settings(
    cx: &mut TestAppContext,
    sql: impl FnOnce(&CharacterId) -> String,
) -> (Entity<AppView>, VisualTestContext) {
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    let (bob, _) = encrypted_database()
        .find_character(BOB_NAME)
        .expect("the characters are read")
        .expect("Bob is stored");
    show_library(&mut visual, Kind::Character);
    click(
        &mut visual,
        leak(object_selector(Kind::Character, bob.uuid())),
    );
    keys(&mut visual, "delete");
    let key = derived_keys(PASSKEY).db_key().clone();
    let (release, holder) = hold_write_lock_of(Some(key), sql(&bob));
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    click_unsettled(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    settings_modal(&view, &visual);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    (view, visual)
}

#[gpui::test]
async fn a_finished_delete_leaves_settings_opened_since_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    let (view, mut visual) = delete_bob_then_open_settings(cx, |_| String::new());

    let bob = encrypted_database().find_character(BOB_NAME);
    assert_eq!(bob.expect("the characters are read"), None);
    assert!(dialog_open(&mut visual));
    assert!(settings_has_focus(&view, &mut visual));
}

#[gpui::test]
async fn a_delete_that_fails_after_its_question_closed_says_so_in_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);

    delete_bob_then_open_settings(cx, |bob| {
        format!("UPDATE characters SET deleted_at = 'then' WHERE id = '{bob}'")
    });

    assert_toast_text(&shown, "Delete character");
}
