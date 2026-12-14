//! The settings the whole window shares: a change shows everywhere, `config.toml` is read and
//! written off the foreground, and only while the directory is open.

use std::cell::RefCell;
use std::rc::Rc;
#[cfg(unix)]
use std::time::{Duration, Instant};

use adamantine_app::sessions_store;
use adamantine_core::config::{AuthKind, Config, ThemeChoice};
use adamantine_core::preset::{
    DEFAULT_INSTRUCT_PRESET_ID, OFF_REASONING_PRESET_ID, PresetKind, builtin_instruct_presets,
};
use adamantine_core::session::{Message, Role, Session};
#[cfg(unix)]
use adamantine_gui::app_view::{AppView, Screen};
use adamantine_gui::app_view::{FeedbackText, ForgetThisDevice, OPEN_SETTINGS_KEYS};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
#[cfg(unix)]
use adamantine_gui::import_view::IMPORT_COMMIT_SELECTOR;
use adamantine_gui::keyboard::SAVE_DRAFT_KEYS;
#[cfg(unix)]
use adamantine_gui::launch::Startup;
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::editor::EDITOR_NAME_SELECTOR;
use adamantine_gui::library::{Kind, object_selector, rail_selector};
#[cfg(unix)]
use adamantine_gui::passkey_dialog::CHANGE_PASSKEY_SELECTOR;
use adamantine_gui::settings_modal::{
    AUTH_SELECTOR, Field, Row, SUMMARY_API_URL_SELECTOR, Section, THEME_SELECT_EDIT_SELECTOR,
    THEME_SELECTOR, auth_mode_selector, preset_option_selector, preset_select_selector,
    section_selector, theme_option_selector,
};
#[cfg(unix)]
use adamantine_gui::settings_modal::{OPEN_PASSKEY_DIALOG_SELECTOR, restore_selector};
use adamantine_gui::sidebar::{LIBRARY_BUTTON_SELECTOR, row_selector};
use adamantine_storage::db::Database;
#[cfg(unix)]
use gpui::{Entity, px, size};
use gpui::{TestAppContext, VisualTestContext};
use serde_json::json;
use uuid::Uuid;

use crate::support::*;

const REPLY_WITH_REASONING: &str = "<think>plan the answer</think>The answer.";

fn store_session(db: &mut Database, id: &str, name: &str) {
    let mut session = Session::default();
    let question = session
        .tree
        .push(None, Message::new(Role::User, "Why?".to_owned()));
    session.tree.push(
        Some(question),
        Message::new(Role::Assistant, REPLY_WITH_REASONING.to_owned()),
    );
    db.insert_session(id, &session, None)
        .expect("the session is stored");
    sessions_store::rename_session(db, id, name).expect("the session is renamed");
}

/// Chooses `preset` as the default of `kind` in Settings, then closes it, all while the choice
/// waits to be written.
fn choose_default_and_close(visual: &mut VisualTestContext, kind: PresetKind, preset: Uuid) {
    press_unsettled(visual, OPEN_SETTINGS_KEYS);
    click_unsettled(visual, section_selector(Section::Generation));
    click_unsettled(visual, preset_select_selector(kind));
    click_unsettled(visual, leak(preset_option_selector(preset)));
    press_unsettled(visual, "escape");
}

fn choose_theme_unsettled(visual: &mut VisualTestContext, choice: &ThemeChoice) {
    click_unsettled(visual, THEME_SELECTOR);
    click_unsettled(visual, leak(theme_option_selector(choice)));
}

#[gpui::test]
async fn a_session_opened_while_a_reasoning_default_is_being_saved_shows_with_the_new_one(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(|db| {
        store_session(db, "first", "First");
        store_session(db, "second", "Second");
    });
    adamantine_config::save(&reasoning_config()).expect("the config is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, reasoning_config(), startup);
    click_row(&mut visual, "first");
    let held = HeldConfigWrite::new();

    choose_default_and_close(&mut visual, PresetKind::Reasoning, OFF_REASONING_PRESET_ID);
    click_unsettled(&mut visual, leak(row_selector("second")));
    assert!(held.release());
    settle_stored_work(&mut visual);

    assert_eq!(open_id(&view, &visual).as_deref(), Some("second"));
    let reply = chat_value(&view, &visual, |chat, _| chat.messages()[1].clone());
    assert_eq!(reply.reasoning, None);
    assert_eq!(reply.text, REPLY_WITH_REASONING);
}

#[gpui::test]
async fn the_library_marks_the_default_chosen_just_before_it_opened(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = startup_after(|db| store_session(db, "first", "First"));
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    let chosen = builtin_instruct_presets()
        .into_iter()
        .find(|preset| preset.id != DEFAULT_INSTRUCT_PRESET_ID)
        .expect("there is another built-in")
        .id;
    let held = HeldConfigWrite::new();

    choose_default_and_close(&mut visual, PresetKind::Instruct, chosen);
    allow_library_reads(&visual);
    click_unsettled(&mut visual, LIBRARY_BUTTON_SELECTOR);
    assert!(held.release());
    settle_stored_work(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::InstructPreset)));
    click(
        &mut visual,
        leak(object_selector(Kind::InstructPreset, chosen)),
    );
    keys(&mut visual, "delete");

    let shown = shown.borrow();
    let Some(FeedbackText::Question { body, .. }) = shown.last() else {
        panic!("the delete is not asked about: {shown:?}");
    };
    assert!(body.contains("It is the default in Settings"), "{body}");
}

#[gpui::test]
async fn two_quick_choices_never_show_the_first_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Appearance);
    let held = HeldConfigWrite::new();
    choose_theme_unsettled(&mut visual, &ThemeChoice::Light);
    choose_theme_unsettled(&mut visual, &ThemeChoice::Dark);
    let settings = settings_modal(&view, &visual);
    let shown = Rc::new(RefCell::new(Vec::new()));
    let seen = shown.clone();
    let _watch = visual.update(|_, cx| {
        cx.observe(&settings, move |settings, cx| {
            seen.borrow_mut().push(settings.read(cx).chosen_theme(cx));
        })
    });

    assert!(held.release());
    settle_stored_work(&mut visual);

    let shown = shown.borrow();
    assert!(!shown.is_empty(), "the outcomes are taken up");
    assert!(
        shown.iter().all(|theme| theme == &Some(ThemeChoice::Dark)),
        "{shown:?}"
    );
    assert_eq!(saved_config().appearance.theme, ThemeChoice::Dark);
}

#[gpui::test]
async fn edit_opens_the_theme_just_chosen(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let paper = json!({ "name": "Paper", "mode": "light" });
    let (view, mut visual) = open_with_themes(cx, Config::default(), [paper]);
    allow_library_reads(&visual);
    open_settings_at(&mut visual, Section::Appearance);
    let held = HeldConfigWrite::new();

    choose_theme_unsettled(&mut visual, &custom("Paper"));
    click_unsettled(&mut visual, THEME_SELECT_EDIT_SELECTOR);
    assert!(held.release());
    settle_stored_work(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Paper")
    );
}

#[gpui::test]
async fn a_setting_put_back_before_its_change_is_written_is_saved_as_put_back(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let url = settings_modal(&view, &visual)
        .read_with(&visual, |settings, cx| settings.field(Field::ApiUrl, cx))
        .value;
    let held = HeldConfigWrite::new();

    for text in ["http://elsewhere.test/v1", &url] {
        click_unsettled(&mut visual, Field::ApiUrl.selector());
        press_unsettled(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, text);
        press_unsettled(&mut visual, "enter");
    }
    for mode in [AuthKind::Bearer, AuthKind::None] {
        click_unsettled(&mut visual, AUTH_SELECTOR);
        click_unsettled(&mut visual, auth_mode_selector(mode));
    }
    assert!(held.release());
    settle_stored_work(&mut visual);

    let saved = saved_config();
    assert_eq!(saved.api_url(), url);
    assert_eq!(saved.auth.kind(), AuthKind::None);
}

#[gpui::test]
async fn settings_stops_listing_a_preset_whose_delete_was_under_way_as_it_opened(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let deleted = builtin_instruct_presets()
        .into_iter()
        .find(|preset| preset.id != DEFAULT_INSTRUCT_PRESET_ID)
        .expect("there is another built-in");
    allow_library_reads(&visual);
    press_library_button(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::InstructPreset)));
    click(
        &mut visual,
        leak(object_selector(Kind::InstructPreset, deleted.id)),
    );
    keys(&mut visual, "delete");
    let (release, holder) = hold_write_lock();

    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    press_unsettled(&mut visual, "escape");
    press_unsettled(&mut visual, OPEN_SETTINGS_KEYS);
    let listed = |visual: &VisualTestContext| {
        settings_modal(&view, visual).read_with(visual, |settings, _| {
            settings
                .preset_names(PresetKind::Instruct)
                .iter()
                .any(|name| name == &deleted.preset.name)
        })
    };
    assert!(listed(&visual), "Settings opened before the delete is over");
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert!(!listed(&visual));
}

#[gpui::test]
async fn settings_goes_on_saying_that_the_presets_cannot_be_read(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    corrupt_the_default_instruct_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    open_settings_at(&mut visual, Section::Appearance);
    let opened = settings_error(&view, &visual);
    pick_theme(&mut visual, &ThemeChoice::Dark);
    let after_a_write = settings_error(&view, &visual);

    let error = opened.expect("Settings says why it lists no presets");
    assert!(error.contains("presets cannot be read"), "{error}");
    assert_eq!(after_a_write, Some(error));
}

#[gpui::test]
async fn a_refusal_stays_until_its_own_setting_is_written(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    find_setting(&mut visual, "summary api");
    type_into(&mut visual, SUMMARY_API_URL_SELECTOR, "not a url");
    let reason = refusal(&view, &visual, Row::SummaryApiUrl);
    assert!(reason.is_some());

    find_setting(&mut visual, "theme");
    pick_theme(&mut visual, &ThemeChoice::Dark);
    find_setting(&mut visual, "summary api");
    assert_eq!(refusal(&view, &visual, Row::SummaryApiUrl), reason);

    type_into(
        &mut visual,
        SUMMARY_API_URL_SELECTOR,
        "http://summaries.test/v1",
    );
    assert_eq!(refusal(&view, &visual, Row::SummaryApiUrl), None);
}

/// A change of `config.toml` from outside the Settings dialog.
#[derive(Clone, Copy, Debug)]
enum OutsideChange {
    DeleteChosenTheme,
    RenameChosenTheme,
    ForgetDevice,
}

impl OutsideChange {
    const ALL: [Self; 3] = [
        Self::DeleteChosenTheme,
        Self::RenameChosenTheme,
        Self::ForgetDevice,
    ];

    /// Goes to where the change is asked for, up to the last key.
    fn prepare(self, visual: &mut VisualTestContext) {
        if matches!(self, Self::ForgetDevice) {
            return;
        }
        allow_library_reads(visual);
        press_library_button(visual);
        click(visual, leak(rail_selector(Kind::Theme)));
        click(visual, "library-theme-row-Paper");
        match self {
            Self::DeleteChosenTheme => keys(visual, "delete"),
            Self::RenameChosenTheme => {
                click(visual, action(Kind::Theme, Act::Edit));
                click(visual, EDITOR_NAME_SELECTOR);
                keys(visual, "ctrl-a");
                type_text(visual, "Parchment");
            }
            Self::ForgetDevice => unreachable!("it has nowhere to go"),
        }
    }

    fn ask(self, visual: &mut VisualTestContext) {
        match self {
            Self::DeleteChosenTheme => click_unsettled(visual, CONFIRM_ACCEPT_SELECTOR),
            Self::RenameChosenTheme => press_unsettled(visual, SAVE_DRAFT_KEYS),
            Self::ForgetDevice => visual.dispatch_action(ForgetThisDevice),
        }
    }

    fn is_saved(self) -> bool {
        let saved = saved_config();
        match self {
            Self::DeleteChosenTheme => saved.appearance.theme == ThemeChoice::Default,
            Self::RenameChosenTheme => saved.appearance.theme == custom("Parchment"),
            Self::ForgetDevice => !saved.unlock.remember_device,
        }
    }
}

#[gpui::test]
async fn no_change_of_the_config_holds_up_the_window(cx: &mut TestAppContext) {
    let mut held_up = Vec::new();
    for change in OutsideChange::ALL {
        let _data_dir = isolated_data_dir();
        let mut config = remembering_config();
        config.appearance.theme = custom("Paper");
        let startup = plaintext_startup();
        adamantine_config::save(&config).expect("the config is saved");
        write_theme(json!({ "name": "Paper", "mode": "light" }));
        let (_view, mut visual) = open_visual_app_with_config(cx, config, startup);
        change.prepare(&mut visual);
        let held = HeldConfigWrite::new();

        change.ask(&mut visual);

        if !held.release() {
            held_up.push(format!("{change:?}"));
        }
        settle_stored_work(&mut visual);
        assert!(change.is_saved(), "{change:?}");
    }
    assert_eq!(held_up, [""; 0], "the window waited for these");
}

/// Work that takes a backup first, with the retention settings `config.toml` holds. A backup on
/// its own is left out: it reads them in GPUI's background executor, which in a test runs on the
/// thread that stands for the window.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
enum BackedUp {
    ReplaceDatabase,
    ChangePasskey,
    ImportOverStored,
}

#[cfg(unix)]
impl BackedUp {
    const ALL: [Self; 3] = [
        Self::ReplaceDatabase,
        Self::ChangePasskey,
        Self::ImportOverStored,
    ];

    fn startup(self) -> Startup {
        match self {
            Self::ChangePasskey => encrypted_dir_startup(),
            Self::ImportOverStored => library_startup().0,
            Self::ReplaceDatabase => plaintext_startup(),
        }
    }

    /// Goes to where the work is asked for, up to the last click. Returns what must be kept until
    /// the work is over.
    fn prepare(
        self,
        view: &Entity<AppView>,
        visual: &mut VisualTestContext,
    ) -> Option<tempfile::TempDir> {
        match self {
            Self::ReplaceDatabase => {
                let (folder, copy) = plaintext_copy_with_session("copied", "From the file");
                open_settings_at(visual, Section::DataSecurity);
                ask_to_replace_with(visual, &copy);
                Some(folder)
            }
            Self::ChangePasskey => {
                unlock_with_typed_passkey(view, visual, PASSKEY);
                open_settings_at(visual, Section::DataSecurity);
                click(visual, OPEN_PASSKEY_DIALOG_SELECTOR);
                for text in [PASSKEY, NEW_PASSKEY, NEW_PASSKEY] {
                    type_into_focus(visual, text);
                    keys(visual, "tab");
                }
                None
            }
            Self::ImportOverStored => {
                allow_library_reads(visual);
                let ada = r#"{"name": "Ada Lovelace", "description": "Counts."}"#;
                let (folder, paths) = files_to_import(&[("ada.json", ada)]);
                let position = somewhere_in_the_window(visual);
                drop_files(visual, position, &paths);
                import_rows(view, visual);
                choose_replace(visual, 0, 0);
                click(visual, CONFIRM_ACCEPT_SELECTOR);
                Some(folder)
            }
        }
    }

    fn ask(self, visual: &mut VisualTestContext) {
        click_unsettled(
            visual,
            match self {
                Self::ReplaceDatabase => CONFIRM_ACCEPT_SELECTOR,
                Self::ChangePasskey => CHANGE_PASSKEY_SELECTOR,
                Self::ImportOverStored => IMPORT_COMMIT_SELECTOR,
            },
        );
    }
}

#[cfg(unix)]
#[gpui::test]
async fn no_read_of_the_backup_settings_holds_up_the_window(cx: &mut TestAppContext) {
    for work in BackedUp::ALL {
        let _data_dir = isolated_data_dir();
        let startup = work.startup();
        adamantine_config::save(&Config::default()).expect("the config is saved");
        let (view, mut visual) = open_visual_app_with(cx, startup);
        let _files = work.prepare(&view, &mut visual);
        wait_until(&mut visual, |visual| {
            view.read_with(visual, |view, _| view.data_operations().running().is_none())
        });
        let mut held = HeldFile::with_limit(adamantine_config::config_path(), CONFIG_HOLD_LIMIT);

        let asked = Instant::now();

        work.ask(&mut visual);
        wait_until(&mut visual, |_| held.has_reader());
        assert!(asked.elapsed() < CONFIG_HOLD_LIMIT, "{work:?}");
        // A held file can be read once, and the work goes on to read the config again.
        std::fs::remove_file(adamantine_config::config_path()).expect("the file is taken away");
        adamantine_config::save(&Config::default()).expect("the config is saved");
        held.release();

        wait_until(&mut visual, |_| backup_index_path().exists());
        wait_for_restore(&view, &mut visual);
    }
}

#[cfg(unix)]
fn shows_the_error_screen(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| matches!(view.screen(), Screen::Error(_)))
}

#[cfg(unix)]
#[gpui::test]
async fn nothing_is_written_once_a_restore_has_lost_the_database(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(2);
    let diff = indexed_points_newest_first().remove(0);
    let mut held = HeldFile::new(point_file(1));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 2);
    click(&mut visual, leak(restore_selector(&diff)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |visual| {
        input_blocked(&view, visual) && held.has_reader()
    });
    // The restore cannot keep its safety copy, so it stops, and the database it leaves in
    // place no longer opens.
    let dir = adamantine_config::data_dir();
    std::fs::write(dir.join("pre_restore"), b"not a folder").expect("the folder is blocked");
    for sidecar in ["data.db-wal", "data.db-shm"] {
        std::fs::remove_file(dir.join(sidecar)).ok();
    }
    std::fs::write(dir.join("data.db"), b"not a database").expect("the database is damaged");
    held.release();
    wait_until(&mut visual, |visual| shows_the_error_screen(&view, visual));
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    assert!(!adamantine_config::config_path().exists());

    visual.simulate_resize(size(px(1000.), px(700.)));
    visual.executor().advance_clock(Duration::from_secs(1));
    settle_stored_work(&mut visual);

    assert!(!adamantine_config::config_path().exists());
}
