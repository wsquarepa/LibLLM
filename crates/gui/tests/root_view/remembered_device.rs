//! Remembering this device: unlocking with the credential store and forgetting it.

use std::sync::Arc;
use std::time::Duration;

use adamantine_app::remembered_device::{self, CredentialStore, InMemoryCredentialStore};
use adamantine_app::settings::{Environment, NumberSetting};
use adamantine_app::writer_lock::WriterLock;
use adamantine_core::config::Config;
use adamantine_core::session::Role;
use adamantine_gui::app_view::{
    FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_SELECTOR, ForgetThisDevice,
    REMEMBERED_DEVICE_SETTINGS_SELECTOR,
};
use adamantine_gui::launch::{self, Target};
use adamantine_gui::library::LIBRARY_SELECTOR;
use adamantine_gui::screens::{
    REMEMBER_NOTE, REMEMBER_NOTE_SELECTOR, REMEMBER_SELECTOR, UNLOCK_ERROR_SELECTOR,
    UNLOCK_SELECTOR,
};
use adamantine_gui::settings_modal::{
    FORGET_DEVICE_SELECTOR, SETTINGS_SELECTOR, Section, number_selector,
};
use gpui::{TestAppContext, VisualTestContext, px};
use gpui_component::Theme;
use tokio::runtime::Runtime;
use wiremock::ResponseTemplate;

use crate::support::*;

#[gpui::test]
async fn the_unlock_screen_offers_to_remember_the_device_and_says_what_that_stores(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert!(rendered(&mut visual, REMEMBER_SELECTOR).is_some());
    assert!(rendered(&mut visual, REMEMBER_NOTE_SELECTOR).is_some());
    assert!(!unlock_screen(&view, &visual).read_with(&visual, |screen, _| screen.remember()));
    if cfg!(target_os = "linux") {
        assert_eq!(
            REMEMBER_NOTE,
            "Any program you run can read the remembered keys from the system keyring."
        );
    }
}

#[gpui::test]
async fn a_screen_without_a_credential_store_does_not_offer_to_remember(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());

    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, REMEMBER_SELECTOR), None);
}

#[gpui::test]
async fn unlocking_without_the_checkbox_remembers_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert!(!remembered_entry_exists(&store));
}

#[gpui::test]
async fn remembering_on_unlock_lets_the_next_launch_open_straight_into_the_layout(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    assert!(remembered_entry_exists(&store));
    assert!(
        saved_config().unlock.remember_device,
        "the opt-in is recorded"
    );
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
    assert!(view.read_with(&visual, |view, _| view.database().is_some()));
    assert_eq!(rendered(&mut visual, UNLOCK_SELECTOR), None);
}

#[gpui::test]
async fn the_chat_connects_after_a_remembered_device_unlocks_like_after_a_typed_unlock(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(sse_body(&["Hello", " again"])),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    adamantine_config::save(&Config {
        api_url: Some(mock_backend_url(&server)),
        ..Config::default()
    })
    .expect("config is saved");
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    new_blank_chat(&view, &mut visual);
    type_message(&mut visual, "Are you there?");
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_messages(&view, &visual),
        [
            (Role::User, "Are you there?".to_owned()),
            (Role::Assistant, "Hello again".to_owned())
        ]
    );
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn remembering_on_first_run_lets_the_next_launch_open_straight_into_the_layout(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, first_run_startup(), &store, None);
    assert!(rendered(&mut visual, REMEMBER_NOTE_SELECTOR).is_some());
    let screen = first_run_screen(&view, &visual);
    click(&mut visual, REMEMBER_SELECTOR);
    assert!(screen.read_with(&visual, |screen, _| screen.remember()));
    let passkey_field = screen.read_with(&visual, |screen, cx| screen.passkey_focus(cx));
    visual.update(|window, cx| passkey_field.focus(window, cx));
    visual.simulate_input(PASSKEY);
    let confirmation = screen.read_with(&visual, |screen, cx| screen.confirmation_focus(cx));
    visual.update(|window, cx| confirmation.focus(window, cx));
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    wait_until_remembered(&mut visual);
    assert!(remembered_entry_exists(&store));
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert!(view.read_with(&visual, |view, _| view.keys().is_some()));
}

#[gpui::test]
async fn a_keyring_that_waits_for_the_user_holds_up_neither_the_chats_nor_the_close(
    cx: &mut TestAppContext,
) {
    for first_run in [true, false] {
        let data_dir = isolated_data_dir();
        let (store, unlock_keyring) = LockedStore::new();
        let startup = if first_run {
            first_run_startup()
        } else {
            encrypted_dir_startup()
        };
        let (window, view) = open_app_configured(
            cx,
            Config::default(),
            startup,
            dev_update_check(),
            None,
            Environment::default(),
            Some(store.clone()),
        );
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        click(&mut visual, REMEMBER_SELECTOR);
        if first_run {
            let screen = first_run_screen(&view, &visual);
            for field in [
                screen.read_with(&visual, |screen, cx| screen.passkey_focus(cx)),
                screen.read_with(&visual, |screen, cx| screen.confirmation_focus(cx)),
            ] {
                visual.update(|window, cx| field.focus(window, cx));
                visual.simulate_input(PASSKEY);
            }
        } else {
            visual.simulate_input(PASSKEY);
        }
        visual.simulate_keystrokes("enter");
        wait_until(&mut visual, |_| store.has_asked());

        wait_until(&mut visual, |visual| showing_layout(&view, visual));
        settle_stored_work(&mut visual);
        open_settings(&mut visual);
        assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
        drop(view);
        visual.simulate_close();
        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
        WriterLock::acquire(data_dir.path()).expect("the lock is free again");

        unlock_keyring.send(()).expect("the store is waiting");
        let alone = || Arc::strong_count(&store) == 1;
        wait_until(&mut visual, |_| alone());
        assert_eq!(
            store.get(&remembered_account()).expect("the store answers"),
            None,
            "no keys stay behind that nothing would use"
        );
        assert!(!saved_config().unlock.remember_device);
    }
}

#[gpui::test]
async fn a_stale_entry_shows_its_reason_on_the_unlock_screen_and_typing_still_works(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let startup = encrypted_dir_startup();
    store
        .set(&remembered_account(), &[3])
        .expect("the entry is written");
    let (_window, view, mut visual) =
        open_with_config(cx, remembering_config(), startup, &store, None);

    wait_until(&mut visual, |visual| is_idle(&view, visual));

    let note = unlock_error(&view, &visual).expect("the unlock screen names the reason");
    assert!(note.starts_with("Remembered device not used: "), "{note}");
    assert!(note.contains("unknown format version (3)"), "{note}");
    assert!(rendered(&mut visual, UNLOCK_ERROR_SELECTOR).is_some());
    assert!(!showing_layout(&view, &visual));
    assert!(
        remembered_entry_exists(&store),
        "the stale entry is left in place"
    );

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(60));
    assert_toast_mentions(
        &feedback,
        &["Remembered device not used: ", "unknown format version (3)"],
    );
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
}

#[gpui::test]
async fn an_unavailable_credential_store_is_reported_and_typing_still_works(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store: Arc<InMemoryCredentialStore> =
        Arc::new(InMemoryCredentialStore::unavailable("no Secret Service"));
    let (_window, view, mut visual) = open_with_config(
        cx,
        remembering_config(),
        encrypted_dir_startup(),
        &store,
        None,
    );

    wait_until(&mut visual, |visual| is_idle(&view, visual));

    let note = unlock_error(&view, &visual).expect("the unlock screen names the reason");
    assert!(note.contains("unavailable"), "{note}");
    assert!(note.contains("no Secret Service"), "{note}");
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    visual.dispatch_action(ForgetThisDevice);
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    let condition = rendered(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR).unwrap();
    let failure = rendered(&mut visual, FEEDBACK_DETAILS_SELECTOR).unwrap();
    let (window_width, toast_width) = visual.update(|window, cx| {
        (
            window.viewport_size().width,
            Theme::global(cx).notification.width,
        )
    });
    assert_eq!(toast_width, px(360.));
    assert!(condition.left() > window_width - toast_width);
    assert!(failure.left() > window_width - toast_width);
    assert!(condition.bottom() <= failure.top() || failure.bottom() <= condition.top());
    assert_eq!(toast_count(&mut visual), 2);
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not remove the stored key",
        &[
            "may remain in the system credential store",
            "no Secret Service",
        ],
    );
}

#[gpui::test]
async fn a_missing_remembered_entry_offers_settings_after_unlocking(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_, view, mut visual) = open_with_config(
        cx,
        remembering_config(),
        encrypted_dir_startup(),
        &store,
        None,
    );
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    let reason = unlock_error(&view, &visual).unwrap();
    assert!(reason.contains("no remembered entry found"), "{reason}");

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
}

#[gpui::test]
async fn an_app_without_a_configured_credential_store_offers_settings_after_unlocking(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_dir_startup());

    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
}

#[gpui::test]
async fn forgetting_this_device_deletes_the_entry_and_the_next_launch_asks_for_the_passkey(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    assert!(remembered_entry_exists(&store));

    visual.dispatch_action(ForgetThisDevice);
    wait_until(&mut visual, |visual| toast_count(visual) == 1);
    assert_toast_text(
        &feedback,
        "This device is forgotten. The passkey is needed to unlock next time.",
    );
    assert_eq!(rendered(&mut visual, FEEDBACK_DETAILS_SELECTOR), None);
    advance_feedback_clock(&visual, Duration::from_secs(10));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 0, "success times out");
    assert!(!remembered_entry_exists(&store));
    assert!(
        !saved_config().unlock.remember_device,
        "the opt-in is withdrawn"
    );
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert!(!showing_layout(&view, &visual));
    assert_eq!(unlock_error(&view, &visual), None);
}

#[gpui::test]
async fn a_remembered_device_that_cannot_be_saved_says_so_after_unlocking(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store: Arc<InMemoryCredentialStore> =
        Arc::new(InMemoryCredentialStore::unavailable("keychain locked"));
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    unlock_remembering(&view, &mut visual);

    visual.executor().advance_clock(Duration::from_secs(60));
    visual.run_until_parked();
    assert_toast_text(&feedback, "Could not remember this device");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not remember this device",
        &["keychain locked"],
    );

    assert_eq!(
        toast_count(&mut visual),
        1,
        "opening Details keeps the toast"
    );
    assert!(
        !saved_config().unlock.remember_device,
        "nothing was remembered"
    );
}

#[gpui::test]
async fn a_directory_that_never_opted_in_never_consults_the_credential_store(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store: Arc<InMemoryCredentialStore> =
        Arc::new(InMemoryCredentialStore::unavailable("no Secret Service"));
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);

    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert_eq!(unlock_error(&view, &visual), None);
    assert_eq!(toast_count(&mut visual), 0);
    assert!(!showing_layout(&view, &visual));
}

#[gpui::test]
async fn settings_offers_forget_this_device_only_when_one_is_remembered(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    open_settings_at(&mut visual, Section::DataSecurity);
    assert_eq!(rendered(&mut visual, FORGET_DEVICE_SELECTOR), None);
}

#[gpui::test]
async fn forgetting_this_device_in_settings_makes_the_next_launch_ask_for_the_passkey(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    open_settings_at(&mut visual, Section::DataSecurity);
    assert!(rendered(&mut visual, FORGET_DEVICE_SELECTOR).is_some());

    click(&mut visual, FORGET_DEVICE_SELECTOR);
    wait_until(&mut visual, |visual| toast_count(visual) == 1);

    assert!(!remembered_entry_exists(&store));
    assert_eq!(
        rendered(&mut visual, FORGET_DEVICE_SELECTOR),
        None,
        "there is nothing left to forget"
    );
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert!(!showing_layout(&view, &visual));
}

fn corrupt_config() {
    std::fs::write(adamantine_config::config_path(), "not = = toml")
        .expect("config is overwritten");
}

#[gpui::test]
async fn a_device_that_cannot_be_recorded_is_removed_from_the_store_again(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    corrupt_config();

    unlock_remembering(&view, &mut visual);

    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert!(
        !remembered_entry_exists(&store),
        "keys that will never be used must not stay in the credential store"
    );
    assert_toast_text(&feedback, "Could not remember this device");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not remember this device",
        &["keys were removed from the credential store", "config.toml"],
    );
}

fn unavailable_store() -> Arc<InMemoryCredentialStore> {
    Arc::new(InMemoryCredentialStore::unavailable("no Secret Service"))
}

#[gpui::test]
async fn forgetting_with_an_unavailable_store_turns_remembering_off_and_says_the_entry_may_remain(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = unavailable_store();
    let startup = encrypted_dir_startup();
    adamantine_config::save(&remembering_config()).expect("config is saved");
    let (window, view, mut visual) = open_with_config(cx, saved_config(), startup, &store, None);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    click(&mut visual, FORGET_DEVICE_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert!(!saved_config().unlock.remember_device);
    assert_eq!(rendered(&mut visual, FORGET_DEVICE_SELECTOR), None);
    assert_toast_text(&feedback, "Could not remove the stored key");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not remove the stored key",
        &[
            "no longer remembered",
            "may remain in the system credential store",
            "remove it there",
            remembered_device::SERVICE,
            "no Secret Service",
        ],
    );
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_with_store(cx, &store);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    assert_eq!(unlock_error(&view, &visual), None);
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(
        rendered(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR),
        None,
        "the notice does not come back"
    );
}

#[gpui::test]
async fn forgetting_with_an_unavailable_store_keeps_remembering_when_the_setting_cannot_be_written(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = unavailable_store();
    let (_window, view, mut visual) = open_with_config(
        cx,
        remembering_config(),
        encrypted_dir_startup(),
        &store,
        None,
    );
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    open_settings_at(&mut visual, Section::DataSecurity);
    corrupt_config();

    click(&mut visual, FORGET_DEVICE_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert!(
        rendered(&mut visual, FORGET_DEVICE_SELECTOR).is_some(),
        "the device is still remembered"
    );
    assert_toast_text(&feedback, "Could not forget this device");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &feedback,
        "Could not forget this device",
        &[
            "entry is still in the credential store",
            "no Secret Service",
            "setting was not updated",
            "config.toml",
        ],
    );
}

#[gpui::test]
async fn forgetting_when_the_setting_cannot_be_updated_says_the_entry_is_gone_but_the_setting_stayed(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    corrupt_config();

    visual.dispatch_action(ForgetThisDevice);
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_DETAILS_SELECTOR).is_some()
    });

    assert!(!remembered_entry_exists(&store));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_toast_text(&feedback, "Could not forget this device");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(
        &feedback,
        "Could not forget this device",
        &[
            "entry was removed from the credential store",
            "setting was not updated",
        ],
    );
}

#[gpui::test]
async fn a_remembered_device_toast_replaces_an_open_library_with_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    press_library_button(&mut visual);
    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    assert_eq!(rendered(&mut visual, LIBRARY_SELECTOR), None);
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    press_library_button(&mut visual);
    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());
}

#[gpui::test]
async fn forgetting_without_a_credential_store_says_there_is_nothing_to_forget(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (_, _, mut visual) = open_visual_app(cx, Config::default());

    visual.dispatch_action(ForgetThisDevice);
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert_toast_text(&feedback, "Nothing to forget");
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(&feedback, "Nothing to forget", &["credential store"]);
}

#[gpui::test]
async fn forgetting_without_a_credential_store_turns_remembering_off_for_good(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    adamantine_config::save(&remembering_config()).expect("config is saved");
    let (window, view) = open_app_with(cx, saved_config(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    click(&mut visual, FORGET_DEVICE_SELECTOR);

    assert!(!saved_config().unlock.remember_device);
    assert_eq!(rendered(&mut visual, FORGET_DEVICE_SELECTOR), None);
    assert_toast_text(
        &feedback,
        "This device is no longer remembered. This app has no credential store, so an entry \
         saved earlier could not be deleted.",
    );
    close_app(window, view, visual, cx);

    let startup = launch::acquire(&Target::explicit(adamantine_config::data_dir()));
    let (window, view) = open_app_with(cx, saved_config(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.simulate_input(PASSKEY);
    visual.simulate_keystrokes("enter");
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(
        rendered(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR),
        None
    );
}

#[gpui::test]
async fn forget_this_device_keeps_a_retention_number_still_being_typed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    open_settings_at(&mut visual, Section::DataSecurity);
    type_without_leaving(
        &mut visual,
        number_selector(NumberSetting::KeepAllDays),
        "3",
    );

    click_in_settings(&mut visual, FORGET_DEVICE_SELECTOR);
    wait_until(&mut visual, |visual| toast_count(visual) == 1);
    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert!(!remembered_entry_exists(&store));
    assert!(!saved_config().unlock.remember_device);
    assert_eq!(saved_config().backup.keep_all_days, 3);
}
