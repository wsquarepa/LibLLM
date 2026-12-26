//! Sampling presets in the Library: the list, the editor, the unsaved draft guard and the
//! ways in from the sampling chip.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adamantine_app::data_operation::DataOperation;
use adamantine_app::preset_store;
use adamantine_app::sampling_parameters::Parameter;
use adamantine_app::sampling_presets;
use adamantine_core::preset::{
    ContextPreset, DEEPSEEK_REASONING_PRESET_ID, DEFAULT_CONTEXT_PRESET_ID,
    DEFAULT_INSTRUCT_PRESET_ID, InstructPreset, OFF_REASONING_PRESET_ID, RAW_INSTRUCT_PRESET_ID,
    ReasoningPreset, Severity, builtin_instruct_presets,
};
use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams};
use adamantine_gui::app_view::{
    AppView, FEEDBACK_REVEAL_SELECTOR, FeedbackText, OPEN_COMMAND_DRAWER_KEYS, OPEN_SETTINGS_KEYS,
    REMEMBERED_DEVICE_SETTINGS_SELECTOR,
};
use adamantine_gui::composer_chips::{
    ChipKind, SAMPLING_CHIP_SELECTOR, SAMPLING_NEW_SELECTOR, sampling_duplicate_selector,
    sampling_edit_selector, sampling_option_selector,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR, UNSAVED_CANCEL_SELECTOR,
    UNSAVED_DISCARD_SELECTOR, UNSAVED_SAVE_SELECTOR,
};
use adamantine_gui::keyboard::{
    DUPLICATE_ITEM_KEYS, EXPAND_FIELD_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS,
};
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::context_editor::{CONTEXT_EDITOR_STORY_SELECTOR, ContextEditor};
use adamantine_gui::library::editing::EDITOR_BACK_SELECTOR;
use adamantine_gui::library::editor::{
    EDITOR_CANCEL_SELECTOR, EDITOR_ERROR_SELECTOR, EDITOR_NAME_SELECTOR, EDITOR_SAVE_SELECTOR,
    editor_diagnostic_selector,
};
use adamantine_gui::library::instruct_editor::{
    INSTRUCT_STOP_ADD_SELECTOR, INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR, InstructEditor,
    InstructField, instruct_field_selector,
};
use adamantine_gui::library::reasoning_editor::{
    REASONING_EDITOR_SUFFIX_SELECTOR, ReasoningEditor,
};
use adamantine_gui::library::row_list::{
    GLOBAL_PRESET_RESTORE_DELETED_SELECTOR, LIST_NOTE_SELECTOR, RENAME_ERROR_SELECTOR,
};
use adamantine_gui::library::sampling_editor::{
    EDITOR_RESET_SELECTOR, SamplingEditor, parameter_selector, slider_selector,
};
use adamantine_gui::library::turn_prompt_preview::{
    PreviewSourceKind, TURN_PROMPT_PREVIEW_SELECTOR, TURN_PROMPT_PREVIEW_TEXT_SELECTOR,
    TurnPromptPreviewPane,
};
use adamantine_gui::library::{
    BACK_SELECTOR as LIBRARY_BACK_SELECTOR, CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR,
    DETAIL_SELECTOR as LIBRARY_DETAIL_SELECTOR, FILTER_SELECTOR as LIBRARY_FILTER_SELECTOR, Kind,
    NEW_SELECTOR as LIBRARY_NEW_SELECTOR, object_selector, rail_selector,
};
use adamantine_gui::row_menu::ROW_MENU_SELECTOR;
use adamantine_gui::settings_modal::{Section, section_selector};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{
    Background, Bounds, Entity, Keystroke, Pixels, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, px, size,
};
use gpui_component::Theme;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::support::*;

fn editor_value(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    parameter: Parameter,
) -> String {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library
            .editor::<SamplingEditor>()
            .expect("the editor is open");
        editor.read(cx).value(parameter, cx)
    })
}

/// The Library on its Sampling presets, with Default and "Creative" stored and one session.
fn open_preset_library(
    cx: &mut TestAppContext,
    width: f32,
) -> (Entity<AppView>, VisualTestContext, String, Uuid) {
    let (startup, id, creative) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, width);
    show_presets(&mut visual);
    (view, visual, id, creative)
}

#[gpui::test]
async fn the_preset_list_is_in_name_order_filtered_and_driven_by_the_keyboard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let beta = store_preset(&stored_database(), "beta", 0.5);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_presets(&mut visual);
    assert_eq!(row_labels(&view, &visual), ["beta", "Creative", "Default"]);

    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "EAT");
    assert_eq!(row_labels(&view, &visual), ["Creative"]);
    press(&mut visual, "ctrl-a backspace");

    click(&mut visual, preset_row(beta));
    assert_eq!(selected_row(&view, &visual), Some(beta));
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    press(&mut visual, "down");
    assert_eq!(selected_row(&view, &visual), Some(creative));
    press(&mut visual, "down down");
    assert_eq!(
        selected_row(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID)
    );
    press(&mut visual, "up");

    activate_focused(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Creative")
    );
    assert_eq!(editor_name(&view, &visual), "Creative");
    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "1.3");
    assert_eq!(rendered(&mut visual, EDITOR_BACK_SELECTOR), None);
    assert_eq!(
        rendered(&mut visual, leak(rail_selector(Kind::SamplingPreset))),
        None,
        "the editor takes the whole modal"
    );
}

#[gpui::test]
async fn leaving_an_unchanged_draft_asks_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);

    edit_from_list(&mut visual, creative);
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert!(!guard_open(&mut visual));
    edit_from_list(&mut visual, creative);
    set_parameter(&mut visual, Parameter::Temperature, "1.30");
    press(&mut visual, "escape");
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert!(!library_closed(&view, &visual));
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
}

#[gpui::test]
async fn an_edit_saved_in_the_library_is_used_by_the_next_request(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option_selector(creative),
    );
    press_library_button(&mut visual);
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));
    click(&mut visual, action(Kind::SamplingPreset, Act::Edit));

    set_parameter(&mut visual, Parameter::Temperature, "0.3");
    click(&mut visual, EDITOR_SAVE_SELECTOR);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(selected_row(&view, &visual), Some(creative));
    assert_eq!(stored_preset(creative).params.temperature, 0.3);
    press(&mut visual, "escape");
    send_message(&view, &mut visual, "hi");
    assert_eq!(completion_temperatures(&runtime, &server), [0.3]);
}

#[gpui::test]
async fn reset_to_defaults_restores_the_parameters_and_keeps_the_name(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);

    click(&mut visual, EDITOR_RESET_SELECTOR);

    assert_eq!(editor_name(&view, &visual), "Creative");
    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "0.8");
    assert_eq!(
        stored_preset(creative).params.temperature,
        1.3,
        "nothing is stored until the draft is saved"
    );
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(stored_preset(creative).params, SamplingParams::default());
}

#[gpui::test]
async fn a_slider_moves_its_number(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);

    click(&mut visual, leak(slider_selector(Parameter::Temperature)));

    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "1");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(stored_preset(creative).params.temperature, 1.0);
}

#[gpui::test]
async fn a_draft_that_cannot_be_saved_stays_open_and_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, LIBRARY_NEW_SELECTOR);

    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("a sampling preset needs a name")
    );

    type_into_focus(&mut visual, "Creative");
    assert_eq!(name_error(&view, &visual), None);
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("a sampling preset named \"Creative\" already exists")
    );

    set_parameter(&mut visual, Parameter::TopP, "lots");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Top P: \"lots\" is not a number")
    );
    set_parameter(&mut visual, Parameter::TopP, "4");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("Top P: 4 is outside 0 to 1")
    );
    assert_eq!(editor_value(&view, &visual, Parameter::TopP), "4");
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);
    assert_eq!(stored_preset(creative).params.temperature, 1.3);
}

#[gpui::test]
async fn renaming_a_preset_to_a_taken_name_is_refused_in_its_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, creative) = open_preset_library(cx, WIDE_WINDOW);
    stored_database()
        .set_session_sampling_preset(&id, creative)
        .expect("the session is linked");
    click(&mut visual, preset_row(creative));

    press(&mut visual, "f2");
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Default");
    let before = bounds_of(&mut visual, preset_row(creative));
    activate_focused(&mut visual);

    assert_eq!(bounds_of(&mut visual, preset_row(creative)), before);

    assert!(rendered(&mut visual, RENAME_ERROR_SELECTOR).is_some());
    let refusal = rename_error(&view, &visual);
    assert_eq!(
        refusal.as_deref(),
        Some("a sampling preset named \"Default\" already exists")
    );
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(stored_preset(creative).name, "Creative");

    press(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, RENAME_ERROR_SELECTOR), None);
    assert!(!library_closed(&view, &visual));

    press(&mut visual, "f2");
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Warm");
    activate_focused(&mut visual);

    assert_eq!(stored_preset(creative).name, "Warm");
    assert_eq!(row_labels(&view, &visual), ["Default", "Warm"]);
    assert_eq!(selected_row(&view, &visual), Some(creative));
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Warm");
    press(&mut visual, "up");
    assert_eq!(
        selected_row(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID),
        "the list has the keyboard again"
    );
}

#[gpui::test]
async fn every_way_out_of_a_changed_draft_asks_first(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);

    for route in [Route::Cancel, Route::Escape, Route::CloseButton] {
        edit_from_list(&mut visual, creative);
        set_parameter(&mut visual, Parameter::Temperature, "0.1");

        take_route(&mut visual, route, EDITOR_CANCEL_SELECTOR);
        assert!(guard_open(&mut visual), "{route:?}");

        activate_focused(&mut visual);
        assert!(!guard_open(&mut visual), "Cancel has the focus: {route:?}");
        assert_eq!(
            editor_value(&view, &visual, Parameter::Temperature),
            "0.1",
            "{route:?}"
        );

        take_route(&mut visual, route, EDITOR_CANCEL_SELECTOR);
        press(&mut visual, "escape");
        assert!(!guard_open(&mut visual), "{route:?}");
        assert_eq!(
            editor_value(&view, &visual, Parameter::Temperature),
            "0.1",
            "{route:?}"
        );

        take_route(&mut visual, route, EDITOR_CANCEL_SELECTOR);
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert_eq!(stored_preset(creative).params.temperature, 1.3);
        if matches!(route, Route::CloseButton) {
            assert!(library_closed(&view, &visual));
            assert!(!dialog_open(&mut visual));
        } else {
            assert_eq!(editor_breadcrumb(&view, &visual), None, "{route:?}");
        }
    }
}

#[gpui::test]
async fn app_shortcuts_do_not_lead_out_of_a_changed_draft(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);
    set_parameter(&mut visual, Parameter::Temperature, "0.1");

    for keys in [OPEN_SETTINGS_KEYS, OPEN_COMMAND_DRAWER_KEYS] {
        press(&mut visual, keys);

        assert!(!guard_open(&mut visual), "{keys}");
        assert!(
            view.read_with(&visual, |view, _| view.settings_modal().is_none()),
            "{keys}"
        );
        assert!(!drawer_open(&view, &visual), "{keys}");
        assert_eq!(
            editor_value(&view, &visual, Parameter::Temperature),
            "0.1",
            "{keys}"
        );
    }
}

/// Takes a changed preset draft by the remembered-device toast, which is drawn over the Library
/// and opens Settings in place of every other dialog: cancels the guard once, then gives it
/// `answer`, and returns the names of the presets stored afterwards. The toast goes only once it
/// has opened Settings.
fn leave_a_draft_by_the_toast(cx: &mut TestAppContext, answer: &'static str) -> Vec<String> {
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    press_library_button(&mut visual);
    show_presets(&mut visual);
    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Terse");

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    assert!(guard_open(&mut visual));
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    click(&mut visual, UNSAVED_CANCEL_SELECTOR);
    assert_eq!(editor_name(&view, &visual), "Terse");
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 1);

    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    click(&mut visual, answer);

    assert!(library_closed(&view, &visual));
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 0);
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    press_library_button(&mut visual);
    show_presets(&mut visual);
    row_labels(&view, &visual)
}

#[gpui::test]
async fn a_toast_way_to_settings_asks_about_a_changed_draft_and_can_discard_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();

    let stored = leave_a_draft_by_the_toast(cx, UNSAVED_DISCARD_SELECTOR);

    assert_eq!(stored, ["Default"]);
}

#[gpui::test]
async fn a_toast_way_to_settings_asks_about_a_changed_draft_and_can_save_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();

    let stored = leave_a_draft_by_the_toast(cx, UNSAVED_SAVE_SELECTOR);

    assert_eq!(stored, ["Default", "Terse"]);
}

#[gpui::test]
async fn a_toast_whose_way_to_settings_was_cancelled_stays_until_its_section_is_shown(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    press_library_button(&mut visual);
    show_presets(&mut visual);
    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Terse");
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    click(&mut visual, UNSAVED_CANCEL_SELECTOR);
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));

    press(&mut visual, OPEN_SETTINGS_KEYS);

    assert_eq!(breadcrumb(&view, &visual), "Settings / General");
    assert_toast_stays(&mut visual);
    click(&mut visual, section_selector(Section::DataSecurity));
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 0);
}

#[gpui::test]
async fn saving_from_the_guard_stores_the_draft_and_goes_on(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);
    set_parameter(&mut visual, Parameter::Temperature, "0.1");

    click(&mut visual, LIBRARY_CLOSE_SELECTOR);
    click(&mut visual, UNSAVED_SAVE_SELECTOR);

    assert_eq!(stored_preset(creative).params.temperature, 0.1);
    assert!(library_closed(&view, &visual));
    assert!(!dialog_open(&mut visual));
}

#[gpui::test]
async fn a_save_from_the_guard_that_is_refused_keeps_the_editor(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, LIBRARY_NEW_SELECTOR);
    type_into_focus(&mut visual, "Default");

    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    click(&mut visual, UNSAVED_SAVE_SELECTOR);

    assert!(!guard_open(&mut visual));
    assert!(name_error(&view, &visual).is_some_and(|error| error.contains("already exists")));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
}

#[gpui::test]
async fn closing_the_window_over_a_changed_draft_asks_before_it_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);
    set_parameter(&mut visual, Parameter::Temperature, "0.1");

    assert!(!visual.simulate_close());
    visual.run_until_parked();
    assert!(guard_open(&mut visual));
    assert!(
        !visual.simulate_close(),
        "a second request asks nothing new"
    );
    visual.run_until_parked();
    click(&mut visual, UNSAVED_CANCEL_SELECTOR);
    assert!(!guard_open(&mut visual));
    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "0.1");

    assert!(!visual.simulate_close());
    visual.run_until_parked();
    let backups = adamantine_config::data_dir()
        .join("backups")
        .join("index.json");
    assert!(!backups.exists(), "nothing has closed yet");
    click(&mut visual, UNSAVED_SAVE_SELECTOR);

    assert_eq!(stored_preset(creative).params.temperature, 0.1);
    wait_until(&mut visual, |_| backups.exists());
}

#[gpui::test]
async fn a_close_waiting_for_its_backup_asks_about_a_draft_changed_meanwhile(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    let rebuilding = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::RebuildIndex)
        })
        .expect("nothing else runs");
    assert!(!visual.simulate_close(), "the close waits for the backup");
    visual.run_until_parked();
    edit_from_list(&mut visual, creative);
    set_parameter(&mut visual, Parameter::Temperature, "0.1");

    let backups = adamantine_config::data_dir()
        .join("backups")
        .join("index.json");
    drop(rebuilding);
    wait_until(&mut visual, |_| backups.exists());
    visual.run_until_parked();

    assert!(guard_open(&mut visual), "the draft is asked about");
    assert!(!cx.update(|cx| cx.windows().is_empty()), "the window waits");
    click(&mut visual, UNSAVED_SAVE_SELECTOR);
    assert_eq!(stored_preset(creative).params.temperature, 0.1);
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
async fn a_draft_kept_on_closing_takes_back_the_discard_of_a_message(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    type_message(&mut visual, "Not sent");
    press_library_button(&mut visual);
    show_presets(&mut visual);
    edit_from_list(&mut visual, creative);
    let rebuilding = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::RebuildIndex)
        })
        .expect("nothing else runs");
    assert!(!visual.simulate_close());
    visual.run_until_parked();
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    set_parameter(&mut visual, Parameter::Temperature, "0.1");
    drop(rebuilding);
    wait_until(&mut visual, guard_open);
    click(&mut visual, UNSAVED_CANCEL_SELECTOR);
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    feedback.borrow_mut().clear();

    visual.simulate_close();
    wait_for_the_closing_backup_to_end(&view, &mut visual);

    assert!(last_question(&feedback).starts_with("The message in"));
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
}

#[gpui::test]
async fn a_message_is_asked_about_by_a_second_close_while_a_draft_is_saved(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for discards in [false, true] {
        let _data_dir = isolated_data_dir();
        let (startup, _, creative) = startup_with_preset();
        let (view, mut visual) = open_visual_app_with(cx, startup);
        type_message(&mut visual, "Not sent");
        press_library_button(&mut visual);
        show_presets(&mut visual);
        edit_from_list(&mut visual, creative);
        set_parameter(&mut visual, Parameter::Temperature, "0.1");
        assert!(!visual.simulate_close());
        visual.run_until_parked();
        let held = hold_write_lock();
        click_unsettled(&mut visual, UNSAVED_SAVE_SELECTOR);
        feedback.borrow_mut().clear();

        assert!(!visual.simulate_close(), "the window would lose a message");
        visual.run_until_parked();
        assert!(last_question(&feedback).starts_with("The message"));
        if discards {
            click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
            assert!(cx.update(|cx| cx.windows().is_empty()));
        } else {
            click_unsettled(&mut visual, CONFIRM_CANCEL_SELECTOR);
        }
        feedback.borrow_mut().clear();
        store_what_waits(held, &mut visual);

        wait_until(&mut visual, |_| {
            stored_preset(creative).params.temperature == 0.1
        });
        if !discards {
            wait_for_the_closing_backup_to_end(&view, &mut visual);
            visual.run_until_parked();
            assert_eq!(cx.update(|cx| cx.windows().len()), 1);
            assert_eq!(last_question(&feedback), "");
            visual.update(|window, _| window.remove_window());
        }
    }
}

#[gpui::test]
async fn what_is_typed_while_a_closing_save_runs_is_asked_about_by_the_next_close(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    for (answer, stored) in [
        (UNSAVED_SAVE_SELECTOR, 0.7),
        (UNSAVED_DISCARD_SELECTOR, 0.1),
        (UNSAVED_CANCEL_SELECTOR, 0.1),
    ] {
        for ends_first in [false, true] {
            let case = format!("{answer}, the save ends first: {ends_first}");
            let _data_dir = isolated_data_dir();
            let (startup, _, creative) = startup_with_preset();
            let (view, mut visual) = open_visual_app_with(cx, startup);
            press_library_button(&mut visual);
            show_presets(&mut visual);
            edit_from_list(&mut visual, creative);
            set_parameter(&mut visual, Parameter::Temperature, "0.1");
            assert!(!visual.simulate_close());
            visual.run_until_parked();
            let mut held = Some(hold_write_lock());
            click_unsettled(&mut visual, UNSAVED_SAVE_SELECTOR);
            click_unsettled(&mut visual, parameter_selector(Parameter::Temperature));
            press_unsettled(&mut visual, SELECT_ALL_KEYS);
            type_into_focus(&mut visual, "0.7");

            assert!(!visual.simulate_close(), "{case}: 0.7 would be lost");
            visual.run_until_parked();
            if ends_first && let Some(held) = held.take() {
                store_what_waits(held, &mut visual);
            }
            assert!(guard_open(&mut visual), "{case}");
            click_unsettled(&mut visual, answer);
            if let Some(held) = held {
                store_what_waits(held, &mut visual);
            }

            if answer == UNSAVED_CANCEL_SELECTOR {
                settle_stored_work(&mut visual);
                assert_eq!(
                    editor_value(&view, &visual, Parameter::Temperature),
                    "0.7",
                    "{case}"
                );
                assert!(!visual.simulate_close(), "{case}: 0.7 is not stored");
                visual.run_until_parked();
                assert!(guard_open(&mut visual), "{case}");
                visual.update(|window, _| window.remove_window());
            } else {
                wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
            }
            assert_eq!(stored_preset(creative).params.temperature, stored, "{case}");
        }
    }
}

#[gpui::test]
async fn what_is_typed_after_the_guards_save_is_asked_about_by_escape(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    press_library_button(&mut visual);
    show_presets(&mut visual);
    edit_from_list(&mut visual, creative);
    let type_temperature = |visual: &mut VisualTestContext, value: &str| {
        click_unsettled(visual, parameter_selector(Parameter::Temperature));
        press_unsettled(visual, SELECT_ALL_KEYS);
        type_into_focus(visual, value);
    };
    set_parameter(&mut visual, Parameter::Temperature, "0.1");
    assert!(!visual.simulate_close());
    visual.run_until_parked();
    let held = hold_write_lock();
    click_unsettled(&mut visual, UNSAVED_SAVE_SELECTOR);
    type_temperature(&mut visual, "0.7");
    assert!(!visual.simulate_close());
    visual.run_until_parked();
    click_unsettled(&mut visual, UNSAVED_SAVE_SELECTOR);
    type_temperature(&mut visual, "0.3");

    press_unsettled(&mut visual, "escape");
    store_what_waits(held, &mut visual);

    wait_until(&mut visual, guard_open);
    assert_eq!(stored_preset(creative).params.temperature, 0.1);
}

#[gpui::test]
async fn deleting_a_preset_in_use_names_the_sessions_that_move_to_default(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, first, creative) = startup_with_preset();
    let (_window, view, mut visual) = {
        let mut db = stored_database();
        let second = adamantine_core::session::generate_session_id();
        db.insert_session(&second, &adamantine_core::session::Session::default(), None)
            .expect("session is stored");
        for session in [&first, &second] {
            db.set_session_sampling_preset(session, creative)
                .expect("the session is linked");
        }
        drop(db);
        open_library(cx, startup, WIDE_WINDOW)
    };
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));

    press(&mut visual, "delete");

    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Delete preset",
            body: "Delete the sampling preset \"Creative\"? Used by 2 sessions; they move to \
                   Default. This cannot be undone."
                .into(),
        })
    );
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        stored_preset(creative).name,
        "Creative",
        "Cancel has the focus"
    );

    click(&mut visual, action(Kind::SamplingPreset, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(stored_preset_names(), ["Default"]);
    assert_eq!(linked_preset(&first), DEFAULT_SAMPLING_PRESET_ID);
    assert_eq!(row_labels(&view, &visual), ["Default"]);
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Default");
    assert!(!library_closed(&view, &visual));
}

#[gpui::test]
async fn the_preset_details_icon_buttons_have_tooltips(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);

    for (preset, button, tooltip) in [
        (
            creative,
            action(Kind::SamplingPreset, Act::Duplicate),
            "Duplicate",
        ),
        (
            creative,
            action(Kind::SamplingPreset, Act::Delete),
            "Delete",
        ),
    ] {
        click(&mut visual, preset_row(preset));
        assert_eq!(rendered(&mut visual, tooltip), None, "{tooltip}");

        hover(&mut visual, button);
        visual.executor().advance_clock(Duration::from_secs(1));
        visual.run_until_parked();

        assert!(rendered(&mut visual, tooltip).is_some(), "{tooltip}");
    }
}

#[gpui::test]
async fn the_default_preset_cannot_be_deleted(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(DEFAULT_SAMPLING_PRESET_ID));

    press(&mut visual, "delete");

    let note = list_note(&view, &visual);
    assert_eq!(
        note.as_deref(),
        Some("The Default preset cannot be deleted")
    );
    assert_eq!(rendered(&mut visual, CONFIRM_CANCEL_SELECTOR), None);
    assert_eq!(
        rendered(&mut visual, action(Kind::SamplingPreset, Act::Delete)),
        None,
        "a refused Delete is left out"
    );
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);
}

#[gpui::test]
async fn each_preset_row_has_a_context_menu_by_pointer_and_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);

    right_click(&mut visual, preset_row(creative));
    assert_eq!(menu_row(&view, &visual), Some(creative));
    assert_eq!(selected_row(&view, &visual), Some(creative));
    press(&mut visual, "escape");
    assert_eq!(menu_row(&view, &visual), None);
    assert!(!library_closed(&view, &visual));

    press(&mut visual, "shift-f10");
    assert_eq!(menu_row(&view, &visual), Some(creative));
    press(&mut visual, "down down down");
    activate_focused(&mut visual);
    assert_eq!(menu_row(&view, &visual), None);
    assert_eq!(
        stored_preset_names(),
        ["Creative", "Creative (copy)", "Default"]
    );

    right_click(&mut visual, preset_row(creative));
    press(&mut visual, "down down");
    activate_focused(&mut visual);
    press(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Renamed");
    activate_focused(&mut visual);
    assert_eq!(stored_preset(creative).name, "Renamed");

    right_click(&mut visual, preset_row(creative));
    press(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Renamed")
    );
    press(&mut visual, "escape");

    right_click(&mut visual, preset_row(creative));
    press(&mut visual, "up");
    activate_focused(&mut visual);
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
}

#[gpui::test]
async fn a_preset_menu_opened_by_key_sits_at_its_row_and_closes_when_the_focus_leaves(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    activate_window(&mut visual);
    click(&mut visual, preset_row(creative));

    press(&mut visual, "shift-f10");

    let row = rendered(&mut visual, preset_row(creative)).expect("the row is drawn");
    let menu = rendered(&mut visual, ROW_MENU_SELECTOR).expect("the shared row menu is open");
    assert!(
        (menu.top() - row.top()).abs() < px(2.) && (menu.left() - row.left()).abs() < px(2.),
        "menu {menu:?}, row {row:?}"
    );

    press(&mut visual, filter_shortcut());

    assert_eq!(menu_row(&view, &visual), None);
    assert!(!menu_is_open(&mut visual));
}

#[gpui::test]
async fn the_new_and_duplicate_keys_work_from_the_filter(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(creative));
    press(&mut visual, filter_shortcut());

    press(&mut visual, DUPLICATE_ITEM_KEYS);

    assert_eq!(
        row_labels(&view, &visual),
        ["Creative", "Creative (copy)", "Default"]
    );
    let copy = selected_row(&view, &visual).expect("the copy is selected");
    assert_eq!(stored_preset(copy).params.temperature, 1.3);

    press(&mut visual, NEW_ITEM_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
}

#[gpui::test]
async fn a_duplicate_asked_for_again_before_it_is_stored_makes_one_copy(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(creative));

    press(
        &mut visual,
        &format!("{DUPLICATE_ITEM_KEYS} {DUPLICATE_ITEM_KEYS}"),
    );

    assert_eq!(
        row_labels(&view, &visual),
        ["Creative", "Creative (copy)", "Default"]
    );
}

#[gpui::test]
async fn an_editor_opened_before_a_rename_is_stored_starts_from_the_new_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(creative));
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, "f2");
    press_unsettled(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Wild");
    press_unsettled(&mut visual, "enter");

    click_unsettled(&mut visual, action(Kind::SamplingPreset, Act::Edit));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert_eq!(editor_name(&view, &visual), "Wild");
}

#[gpui::test]
async fn the_sampling_menus_editor_waits_for_every_change_still_being_stored(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(creative));
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);
    press_unsettled(&mut visual, "f2");
    press_unsettled(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Wild");
    press_unsettled(&mut visual, "enter");
    click_unsettled(&mut visual, LIBRARY_CLOSE_SELECTOR);

    click_unsettled(&mut visual, SAMPLING_CHIP_SELECTOR);
    click_unsettled(&mut visual, leak(sampling_edit_selector(creative)));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert_eq!(editor_name(&view, &visual), "Wild");
}

#[gpui::test]
async fn a_rename_that_fails_after_another_began_says_so_in_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, _, creative) = startup_with_preset();
    let beta = store_preset(&stored_database(), "beta", 0.5);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, "f2");
    press_unsettled(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "beta");
    press_unsettled(&mut visual, "enter");

    click_unsettled(&mut visual, preset_row(beta));
    press_unsettled(&mut visual, "f2");
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    let rename_error = rename_error(&view, &visual);
    assert_eq!(rename_error, None, "beta's own rename is still being typed");
    assert_toast_text(&shown, "Could not rename the preset");
}

#[gpui::test]
async fn a_rename_that_fails_after_the_library_closed_says_so_in_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (_, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(creative));
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, "f2");
    press_unsettled(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "default");
    press_unsettled(&mut visual, "enter");

    click_unsettled(&mut visual, LIBRARY_CLOSE_SELECTOR);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert_toast_text(&shown, "Could not rename the preset");
}

#[gpui::test]
async fn a_rename_asked_for_while_a_duplicate_is_stored_is_stored_after_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    click(&mut visual, preset_row(creative));
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);

    press_unsettled(&mut visual, "f2 ctrl-a");
    type_into_focus(&mut visual, "Warm");
    press_unsettled(&mut visual, "enter");
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    let names = ["Creative (copy)", "Default", "Warm"];
    assert_eq!(stored_preset_names(), names, "the copy was made first");
    assert_eq!(row_labels(&view, &visual), names);
    let refusal = rename_error(&view, &visual);
    assert_eq!(refusal, None);
}

#[gpui::test]
async fn a_narrow_library_shows_a_presets_details_before_its_editor(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, NARROW_WINDOW);
    assert_eq!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR), None);

    click(&mut visual, preset_row(creative));
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    click(&mut visual, action(Kind::SamplingPreset, Act::Edit));

    assert_eq!(editor_name(&view, &visual), "Creative");
}

#[gpui::test]
async fn going_back_from_a_presets_details_returns_the_focus_to_the_preset_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, NARROW_WINDOW);

    for way in ["enter", "click", "escape"] {
        click(&mut visual, preset_row(creative));
        assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
        match way {
            "enter" => activate_focused(&mut visual),
            "click" => click(&mut visual, LIBRARY_BACK_SELECTOR),
            _ => press(&mut visual, "escape"),
        }
        assert_eq!(
            rendered(&mut visual, LIBRARY_DETAIL_SELECTOR),
            None,
            "{way}"
        );

        press(&mut visual, "down");

        assert_eq!(
            selected_row(&view, &visual),
            Some(DEFAULT_SAMPLING_PRESET_ID),
            "after {way} the arrows move through the presets"
        );
    }
}

#[gpui::test]
async fn widening_a_presets_details_with_back_focused_returns_the_focus_to_the_preset_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (window, view, mut visual) = open_library(cx, startup, NARROW_WINDOW);
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));

    visual.simulate_window_resize(window.into(), size(px(WIDE_WINDOW), px(720.)));
    visual.run_until_parked();
    press(&mut visual, "down");

    assert_eq!(
        selected_row(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID)
    );
}

/// Opens the Sampling preset chip's menu and clicks `selector` in it.
fn from_sampling_menu(visual: &mut VisualTestContext, selector: String) {
    allow_library_reads(visual);
    click(visual, SAMPLING_CHIP_SELECTOR);
    click(visual, leak(selector));
}

#[gpui::test]
async fn editing_from_the_chip_opens_the_editor_and_save_or_cancel_returns_to_the_chat(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    from_sampling_menu(&mut visual, format!("sampling-edit-{creative}"));

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Creative")
    );
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(
        linked_preset(&id),
        DEFAULT_SAMPLING_PRESET_ID,
        "editing a preset does not choose it"
    );
    set_parameter(&mut visual, Parameter::Temperature, "0.4");
    click(&mut visual, EDITOR_SAVE_SELECTOR);
    assert!(back_in_the_composer(&view, &mut visual));
    assert_eq!(stored_preset(creative).params.temperature, 0.4);

    from_sampling_menu(&mut visual, format!("sampling-edit-{creative}"));
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_composer(&view, &mut visual));
}

#[gpui::test]
async fn a_changed_draft_opened_from_the_chip_is_guarded_on_the_way_back(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    for answer in [UNSAVED_DISCARD_SELECTOR, UNSAVED_SAVE_SELECTOR] {
        from_sampling_menu(&mut visual, format!("sampling-edit-{creative}"));
        set_parameter(&mut visual, Parameter::Temperature, "0.2");
        press(&mut visual, "escape");
        assert!(guard_open(&mut visual));

        click(&mut visual, answer);

        assert!(library_closed(&view, &visual), "{answer}");
        assert!(!dialog_open(&mut visual), "{answer}");
    }
    assert_eq!(stored_preset(creative).params.temperature, 0.2);
}

#[gpui::test]
async fn back_from_an_editor_opened_from_the_chip_shows_the_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    from_sampling_menu(&mut visual, format!("sampling-edit-{creative}"));

    click(&mut visual, EDITOR_BACK_SELECTOR);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(row_labels(&view, &visual), ["Creative", "Default"]);
    assert_eq!(selected_row(&view, &visual), Some(creative));
}

#[gpui::test]
async fn duplicating_from_the_chip_stores_nothing_until_the_copy_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    from_sampling_menu(&mut visual, format!("sampling-duplicate-{creative}"));

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Creative (copy)")
    );
    assert_eq!(editor_name(&view, &visual), "Creative (copy)");
    assert_eq!(editor_value(&view, &visual, Parameter::Temperature), "1.3");
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_composer(&view, &mut visual));
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);

    from_sampling_menu(&mut visual, format!("sampling-duplicate-{creative}"));
    click(&mut visual, EDITOR_SAVE_SELECTOR);

    assert!(back_in_the_composer(&view, &mut visual));
    let stored = stored_database()
        .list_sampling_presets()
        .expect("presets are listed");
    let copy = stored
        .iter()
        .find(|preset| preset.name == "Creative (copy)")
        .expect("the copy is stored");
    assert_eq!(copy.params, stored_preset(creative).params);
    assert_eq!(stored.len(), 3);
    assert_eq!(linked_preset(&id), DEFAULT_SAMPLING_PRESET_ID);
}

#[gpui::test]
async fn a_new_preset_from_the_chip_returns_to_the_chat_when_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    from_sampling_menu(&mut visual, "sampling-new".to_owned());

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
    type_into_focus(&mut visual, "Terse");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert!(back_in_the_composer(&view, &mut visual));
    assert_eq!(stored_preset_names(), ["Creative", "Default", "Terse"]);
    assert_eq!(linked_preset(&id), DEFAULT_SAMPLING_PRESET_ID);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    let offered = chips_value(&view, &visual, |chips| {
        chips.sampling().expect("presets are listed").presets.len()
    });
    assert_eq!(offered, 3);
}

#[gpui::test]
async fn the_sampling_menu_edits_duplicates_and_creates_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    for (keystrokes, title) in [
        ("f2", "Creative"),
        (DUPLICATE_ITEM_KEYS, "Creative (copy)"),
        (NEW_ITEM_KEYS, "New preset"),
    ] {
        click(&mut visual, SAMPLING_CHIP_SELECTOR);
        press(&mut visual, "down");

        press(&mut visual, keystrokes);

        assert_eq!(
            editor_breadcrumb(&view, &visual),
            Some(format!("Library / Sampling presets / {title}")),
            "{keystrokes}"
        );
        press(&mut visual, "escape");
        assert!(
            back_on_the_chip(&view, &mut visual, ChipKind::Sampling),
            "{keystrokes}"
        );
    }
    assert_eq!(stored_preset_names(), ["Creative", "Default"]);
    assert_eq!(linked_preset(&id), DEFAULT_SAMPLING_PRESET_ID);
}

#[gpui::test]
async fn edit_in_the_sampling_menu_opens_the_library_at_the_stored_editor_without_showing_another_section(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);

    let states = watch_library(&view, &mut visual, |library| {
        library.editor::<SamplingEditor>().is_some()
    });
    click(&mut visual, leak(sampling_edit_selector(creative)));
    wait_until(&mut visual, |visual| {
        !view.read_with(visual, |view, _| view.work_busy())
    });
    let frames = states.seen();

    assert!(view.read_with(&visual, |view, _| view.library().is_some()));
    assert!(
        frames
            .iter()
            .all(|frame| *frame == (Kind::SamplingPreset, true)),
        "{frames:?}"
    );
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / Creative")
    );
}

#[gpui::test]
async fn the_row_actions_of_the_sampling_menu_have_tooltips(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);

    for (action, tooltip) in [
        (sampling_edit_selector(creative), "Edit"),
        (sampling_duplicate_selector(creative), "Duplicate"),
    ] {
        let action = leak(action);
        let button = rendered(&mut visual, action).expect("the action renders");
        assert_eq!(button.size, size(px(26.), px(26.)), "{action}");

        hover(&mut visual, action);
        visual.executor().advance_clock(Duration::from_secs(1));
        visual.run_until_parked();

        assert!(rendered(&mut visual, tooltip).is_some(), "{tooltip}");
    }
}

#[gpui::test]
async fn a_long_sampling_menu_scrolls_inside_and_keeps_new_preset_in_the_smallest_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_preset();
    let stored: Vec<Uuid> = (0..12)
        .map(|number| store_preset(&stored_database(), &format!("Preset {number:02}"), 0.5))
        .collect();
    let last = *stored.last().expect("presets are stored");
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    click(&mut visual, SAMPLING_CHIP_SELECTOR);

    let heading = rendered(&mut visual, "Sampling preset").expect("the heading renders");
    let footer = rendered(&mut visual, SAMPLING_NEW_SELECTOR).expect("the footer renders");
    assert!(heading.top() >= px(0.), "{heading:?}");
    assert!(footer.bottom() <= px(MIN_WINDOW_HEIGHT), "{footer:?}");
    assert_eq!(footer.size.height, px(35.));
    let hidden = rendered(&mut visual, sampling_option(last)).expect("the row is laid out");
    assert!(hidden.top() >= footer.top(), "{hidden:?} {footer:?}");

    press(&mut visual, "up");

    let shown = rendered(&mut visual, sampling_option(last)).expect("the row is laid out");
    assert!(
        shown.top() >= heading.bottom() && shown.bottom() <= footer.top(),
        "the highlighted row scrolls into view: {shown:?}"
    );
    assert_eq!(
        rendered(&mut visual, SAMPLING_NEW_SELECTOR),
        Some(footer),
        "only the rows scroll"
    );
}

#[gpui::test]
async fn the_filter_shortcut_leaves_an_open_editor_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, creative) = open_preset_library(cx, WIDE_WINDOW);
    edit_from_list(&mut visual, creative);

    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "!");
    assert_eq!(editor_name(&view, &visual), "Creative!");
    press(&mut visual, "escape");

    assert!(guard_open(&mut visual));
}

#[gpui::test]
async fn the_library_keeps_the_keyboard_after_the_detail_panel_deletes_a_preset(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let db = stored_database();
    let basic = sampling_presets::create(&db, "Basic", &SamplingParams::default())
        .expect("the first preset is stored");
    drop(db);
    let (_, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));
    click(&mut visual, action(Kind::SamplingPreset, Act::Delete));

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(row_labels(&view, &visual), ["Basic", "Default"]);
    assert_eq!(
        selected_row(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID)
    );
    press(&mut visual, "up");
    assert_eq!(selected_row(&view, &visual), Some(basic));
    press(&mut visual, "down");
    click(&mut visual, action(Kind::SamplingPreset, Act::Edit));
    assert_eq!(editor_name(&view, &visual), "Default");
    press(&mut visual, "escape");
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
}

fn instruct_row(id: Uuid) -> &'static str {
    leak(object_selector(Kind::InstructPreset, id))
}

fn instruct_editor_stops(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library
            .editor::<InstructEditor>()
            .expect("the instruct editor is open");
        editor.read(cx).stop_rows(cx)
    })
}

fn stored_instruct(id: Uuid) -> InstructPreset {
    stored_database()
        .get_preset::<InstructPreset>(id)
        .expect("the preset is stored")
        .preset
}

fn chatml_id() -> Uuid {
    builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "ChatML")
        .expect("ChatML is built in")
        .id
}

/// Scrolls the instruct editor's fields until `selector` is above its footer, then clicks it.
fn click_in_instruct_editor(visual: &mut VisualTestContext, selector: &'static str) {
    for _ in 0..20 {
        let footer = rendered(visual, EDITOR_CANCEL_SELECTOR).expect("the editor is open");
        let control = rendered(visual, selector).unwrap_or_else(|| panic!("{selector} is drawn"));
        let overflow = control.bottom() - (footer.top() - px(16.));
        if overflow <= px(0.) {
            return click(visual, selector);
        }
        let over = rendered(visual, EDITOR_NAME_SELECTOR)
            .expect("the name field is drawn")
            .center();
        visual.simulate_event(ScrollEvent {
            position: point(over.x, footer.top() - px(40.)),
            delta: ScrollDelta::Pixels(point(px(0.), -overflow)),
            ..ScrollEvent::default()
        });
        visual.run_until_parked();
    }
    panic!("the instruct editor never scrolled {selector} into view");
}

#[gpui::test]
async fn the_first_and_last_overrides_sit_in_the_sequence_and_suffix_columns(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_instruct_library(cx);
    click(&mut visual, LIBRARY_NEW_SELECTOR);
    let place =
        |visual: &mut VisualTestContext, field| bounds_of(visual, instruct_field_selector(field));

    let sequence = place(&mut visual, InstructField::SystemSequence);
    let suffix = place(&mut visual, InstructField::SystemSuffix);
    let first_input = place(&mut visual, InstructField::FirstInputSequence);
    let last_input = place(&mut visual, InstructField::LastInputSequence);
    let first_output = place(&mut visual, InstructField::FirstOutputSequence);
    let last_output = place(&mut visual, InstructField::LastOutputSequence);

    for (above, below) in [(sequence, first_input), (suffix, last_input)] {
        assert_eq!(
            (above.left(), above.size.width),
            (below.left(), below.size.width)
        );
    }
    assert_eq!(first_input.top(), last_input.top());
    assert_eq!(first_output.top(), last_output.top());
    assert!(first_output.top() > first_input.bottom());
}

/// The Library on its Instruct presets, over the built-ins alone.
fn open_instruct_library(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let (_window, view, mut visual) = open_library(cx, plaintext_startup(), WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::InstructPreset)));
    (view, visual)
}

#[gpui::test]
async fn the_instruct_presets_list_badges_the_default_the_built_ins_and_the_locked_raw(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, visual) = open_instruct_library(cx);

    let rows = row_labels(&view, &visual);
    let mut names: Vec<&str> = rows
        .iter()
        .map(|row| row.split(", ").next().expect("a row has a name"))
        .collect();
    let in_order = names.clone();
    names.sort_by_key(|name| name.to_lowercase());
    assert_eq!(in_order, names);
    assert!(
        rows.contains(&"Mistral V3-Tekken, Default, Built-in".to_owned()),
        "{rows:?}"
    );
    assert!(
        rows.contains(&"Raw, Built-in, Locked".to_owned()),
        "{rows:?}"
    );
    assert!(rows.contains(&"ChatML, Built-in".to_owned()), "{rows:?}");
}

#[gpui::test]
async fn raw_has_no_edit_or_delete_and_the_default_has_no_delete(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library(cx);

    click(&mut visual, instruct_row(RAW_INSTRUCT_PRESET_ID));
    assert_eq!(selected_row(&view, &visual), Some(RAW_INSTRUCT_PRESET_ID));
    assert_eq!(
        rendered(&mut visual, action(Kind::InstructPreset, Act::Edit)),
        None
    );
    assert_eq!(
        rendered(&mut visual, action(Kind::InstructPreset, Act::Delete)),
        None
    );
    assert!(rendered(&mut visual, action(Kind::InstructPreset, Act::Duplicate)).is_some());
    press(&mut visual, "enter");
    assert_eq!(editor_breadcrumb(&view, &visual), None);

    click(&mut visual, instruct_row(DEFAULT_INSTRUCT_PRESET_ID));
    assert!(rendered(&mut visual, action(Kind::InstructPreset, Act::Edit)).is_some());
    assert_eq!(
        rendered(&mut visual, action(Kind::InstructPreset, Act::Delete)),
        None
    );
    press(&mut visual, "delete");
    assert_eq!(
        list_note(&view, &visual).as_deref(),
        Some("The built-in instruct default cannot be deleted")
    );
    assert_eq!(rendered(&mut visual, CONFIRM_CANCEL_SELECTOR), None);
}

#[gpui::test]
async fn an_instruct_preset_saved_from_its_editor_is_stored_without_blank_stop_rows(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library(cx);
    let chatml = chatml_id();
    let before = stored_instruct(chatml);
    click(&mut visual, instruct_row(chatml));
    click(&mut visual, action(Kind::InstructPreset, Act::Edit));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Instruct presets / ChatML")
    );
    assert_eq!(
        instruct_editor_stops(&view, &visual),
        before.stop_sequence.as_vec()
    );

    click_in_instruct_editor(
        &mut visual,
        instruct_field_selector(InstructField::SeparatorSequence),
    );
    keys(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "<sep>");
    click_in_instruct_editor(&mut visual, INSTRUCT_STOP_ADD_SELECTOR);
    type_into_focus(&mut visual, "</done>");
    click_in_instruct_editor(&mut visual, INSTRUCT_STOP_ADD_SELECTOR);
    assert_eq!(
        instruct_editor_stops(&view, &visual).len(),
        before.stop_sequence.as_vec().len() + 2
    );
    click_in_instruct_editor(&mut visual, INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR);
    click(&mut visual, EDITOR_SAVE_SELECTOR);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| !view.work_busy())
    });

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    let after = stored_instruct(chatml);
    let mut stops = before.stop_sequence.as_vec();
    stops.push("</done>".to_owned());
    assert_eq!(after.stop_sequence.as_vec(), stops);
    assert_eq!(after.separator_sequence, "<sep>");
    assert_eq!(after.system_same_as_user, !before.system_same_as_user);
    assert_eq!(after.input_sequence, before.input_sequence);
    assert!(
        row_labels(&view, &visual).contains(&"ChatML, Edited built-in".to_owned()),
        "{:?}",
        row_labels(&view, &visual)
    );
}

#[gpui::test]
async fn system_same_as_user_disables_both_system_fields_in_place(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library(cx);
    click(&mut visual, instruct_row(chatml_id()));
    click(&mut visual, action(Kind::InstructPreset, Act::Edit));
    let editor = library(&view, &visual).read_with(&visual, |library, _| {
        library
            .editor::<InstructEditor>()
            .expect("the editor is open")
    });
    let fields = [InstructField::SystemSequence, InstructField::SystemSuffix];
    let selectors = fields.map(instruct_field_selector);

    for selector in selectors {
        click_in_instruct_editor(&mut visual, selector);
        keys(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, selector);
    }
    let show_system = |visual: &mut VisualTestContext| {
        let footer = bounds_of(visual, EDITOR_CANCEL_SELECTOR);
        let form_x = bounds_of(visual, EDITOR_NAME_SELECTOR).center().x;
        visual.simulate_event(ScrollEvent {
            position: point(form_x, footer.top() - px(40.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(2000.))),
            ..ScrollEvent::default()
        });
        visual.run_until_parked();
    };
    show_system(&mut visual);
    let before = selectors.map(|selector| bounds_of(&mut visual, selector));
    click_in_instruct_editor(&mut visual, INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR);
    show_system(&mut visual);
    assert_eq!(
        selectors.map(|selector| bounds_of(&mut visual, selector)),
        before
    );

    for (field, selector) in fields.into_iter().zip(selectors) {
        click(&mut visual, selector);
        type_into_focus(&mut visual, "ignored");
        assert_eq!(
            editor.read_with(&visual, |editor, cx| editor.value(field, cx)),
            selector
        );
    }

    click_in_instruct_editor(&mut visual, INSTRUCT_SYSTEM_SAME_AS_USER_SELECTOR);
    show_system(&mut visual);
    for (field, selector) in fields.into_iter().zip(selectors) {
        click(&mut visual, selector);
        keys(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, "editable again");
        assert_eq!(
            editor.read_with(&visual, |editor, cx| editor.value(field, cx)),
            "editable again"
        );
    }
}

fn instruct_preview(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Entity<TurnPromptPreviewPane> {
    library(view, visual).read_with(visual, |library, cx| {
        library
            .editor::<InstructEditor>()
            .expect("the instruct editor is open")
            .read(cx)
            .form()
            .preview()
            .clone()
    })
}

#[gpui::test]
async fn the_presets_own_text_is_marked_in_the_preview_with_the_secondary_fill(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library(cx);
    click(&mut visual, instruct_row(chatml_id()));
    click(&mut visual, action(Kind::InstructPreset, Act::Edit));
    let preview = instruct_preview(&view, &visual);
    wait_for_turn_prompt_preview(&mut visual, &preview, |_, text| {
        text.contains("<|im_start|>user")
    });

    draw_again(&mut visual);
    let pane = bounds_of(&mut visual, TURN_PROMPT_PREVIEW_SELECTOR);
    let marked = visual.update(|window, cx| {
        let theme = Theme::global(cx);
        assert_ne!(
            theme.secondary, theme.accent,
            "the two fills can be told apart"
        );
        let fill = Background::from(theme.secondary);
        let pane = pane.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .any(|quad| quad.background == fill && pane.union(&quad.bounds) == pane)
    });

    assert!(marked);
}

#[gpui::test]
async fn an_instruct_editors_preview_follows_its_draft(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library(cx);
    click(&mut visual, instruct_row(chatml_id()));
    click(&mut visual, action(Kind::InstructPreset, Act::Edit));
    let preview = instruct_preview(&view, &visual);

    wait_for_turn_prompt_preview(&mut visual, &preview, |source, text| {
        source == Some(PreviewSourceKind::Sample)
            && text.contains("<|im_start|>user\nShow me the strangest one.")
    });
    click(
        &mut visual,
        instruct_field_selector(InstructField::InputSequence),
    );
    keys(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "[me]");

    wait_for_turn_prompt_preview(&mut visual, &preview, |_, text| {
        text.contains("[me]Show me the strangest one.")
            && !text.contains("<|im_start|>user\nShow me")
    });
    assert!(
        preview
            .read_with(&visual, |preview, _| preview.token_count())
            .is_some_and(|count| count > 0)
    );
}

#[gpui::test]
async fn a_reasoning_presets_details_preview_the_sample_conversation(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_library_on(cx, Kind::ReasoningPreset);
    click(
        &mut visual,
        leak(object_selector(
            Kind::ReasoningPreset,
            DEEPSEEK_REASONING_PRESET_ID,
        )),
    );
    let preview =
        library(&view, &visual).read_with(&visual, |library, _| library.detail_preview().clone());

    wait_for_turn_prompt_preview(&mut visual, &preview, |source, text| {
        source == Some(PreviewSourceKind::Sample) && text.ends_with("<think>\n")
    });
}

#[gpui::test]
async fn moving_the_cursor_to_another_preset_renders_it_at_once_and_hides_the_last_one(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_library_on(cx, Kind::ReasoningPreset);
    let deepseek = leak(object_selector(
        Kind::ReasoningPreset,
        DEEPSEEK_REASONING_PRESET_ID,
    ));
    let off = leak(object_selector(
        Kind::ReasoningPreset,
        OFF_REASONING_PRESET_ID,
    ));
    click(&mut visual, deepseek);
    let preview =
        library(&view, &visual).read_with(&visual, |library, _| library.detail_preview().clone());
    wait_for_turn_prompt_preview(&mut visual, &preview, |_, text| text.ends_with("<think>\n"));

    click(&mut visual, off);

    let shown = preview.read_with(&visual, |preview, _| preview.text());
    assert!(
        shown
            .as_ref()
            .is_none_or(|text| !text.ends_with("<think>\n")),
        "the pane still shows the previous preset's prompt: {shown:?}"
    );
    // The clock is never advanced, so a render that waits for the debounce would not finish.
    wait_until(&mut visual, |visual| {
        preview.read_with(visual, |preview, _| {
            preview
                .text()
                .is_some_and(|text| !text.ends_with("<think>\n"))
        })
    });
}

/// The Library on `kind`, over the built-ins alone.
fn open_library_on(cx: &mut TestAppContext, kind: Kind) -> (Entity<AppView>, VisualTestContext) {
    let (_window, view, mut visual) = open_library(cx, plaintext_startup(), WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(kind)));
    (view, visual)
}

fn wait_for_global_presets(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| {
        view.read_with(visual, |view, _| !view.work_busy())
    });
}

fn context_diagnostics(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<(Severity, String)> {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library
            .editor::<ContextEditor>()
            .expect("the context editor is open");
        editor
            .read(cx)
            .diagnostics(cx)
            .into_iter()
            .map(|diagnostic| (diagnostic.severity, diagnostic.message))
            .collect()
    })
}

fn reasoning_diagnostics(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Vec<(Severity, String)> {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library
            .editor::<ReasoningEditor>()
            .expect("the reasoning editor is open");
        editor
            .read(cx)
            .diagnostics(cx)
            .into_iter()
            .map(|diagnostic| (diagnostic.severity, diagnostic.message))
            .collect()
    })
}

fn stored_context(id: Uuid) -> ContextPreset {
    stored_database()
        .get_preset::<ContextPreset>(id)
        .expect("the preset is stored")
        .preset
}

fn stored_reasoning(id: Uuid) -> ReasoningPreset {
    stored_database()
        .get_preset::<ReasoningPreset>(id)
        .expect("the preset is stored")
        .preset
}

#[gpui::test]
async fn the_context_and_reasoning_lists_badge_the_default_the_built_ins_and_the_locked_off(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_library_on(cx, Kind::ContextPreset);

    assert_eq!(row_labels(&view, &visual), ["Default, Default, Built-in"]);
    click(&mut visual, leak(rail_selector(Kind::ReasoningPreset)));
    assert_eq!(
        row_labels(&view, &visual),
        ["DeepSeek, Built-in", "Off, Default, Built-in, Locked"]
    );
}

#[gpui::test]
async fn off_has_no_edit_or_delete_and_the_context_default_has_no_delete(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_library_on(cx, Kind::ReasoningPreset);

    click(
        &mut visual,
        leak(object_selector(
            Kind::ReasoningPreset,
            OFF_REASONING_PRESET_ID,
        )),
    );
    assert_eq!(
        rendered(&mut visual, action(Kind::ReasoningPreset, Act::Edit)),
        None
    );
    assert_eq!(
        rendered(&mut visual, action(Kind::ReasoningPreset, Act::Delete)),
        None
    );
    assert!(rendered(&mut visual, action(Kind::ReasoningPreset, Act::Duplicate)).is_some());
    press(&mut visual, "enter");
    assert_eq!(editor_breadcrumb(&view, &visual), None);

    click(&mut visual, leak(rail_selector(Kind::ContextPreset)));
    click(
        &mut visual,
        leak(object_selector(
            Kind::ContextPreset,
            DEFAULT_CONTEXT_PRESET_ID,
        )),
    );
    assert!(rendered(&mut visual, action(Kind::ContextPreset, Act::Edit)).is_some());
    assert_eq!(
        rendered(&mut visual, action(Kind::ContextPreset, Act::Delete)),
        None
    );
}

const BLOCKED_STORY_STRING: &str = "Fix the errors to save.";

#[gpui::test]
async fn a_broken_story_string_shows_its_error_and_is_not_saved_while_an_unknown_variable_only_warns(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_library_on(cx, Kind::ContextPreset);
    let before = stored_context(DEFAULT_CONTEXT_PRESET_ID);
    click(
        &mut visual,
        leak(object_selector(
            Kind::ContextPreset,
            DEFAULT_CONTEXT_PRESET_ID,
        )),
    );
    click(&mut visual, action(Kind::ContextPreset, Act::Edit));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Context presets / Default")
    );
    assert_eq!(context_diagnostics(&view, &visual), []);

    click(&mut visual, CONTEXT_EDITOR_STORY_SELECTOR);
    keys(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "{{#if persona}}{{persona}}");
    let diagnostics = context_diagnostics(&view, &visual);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].0, Severity::Error);
    assert!(rendered(&mut visual, leak(editor_diagnostic_selector(0))).is_some());
    click(&mut visual, EDITOR_SAVE_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    assert!(
        editor_breadcrumb(&view, &visual).is_some(),
        "Save is blocked"
    );
    assert_eq!(stored_context(DEFAULT_CONTEXT_PRESET_ID), before);
    let refusal = editor_error(&view, &visual);
    assert_eq!(refusal.as_deref(), Some(BLOCKED_STORY_STRING));
    assert!(rendered(&mut visual, EDITOR_ERROR_SELECTOR).is_some());

    keys(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "{{persona}}{{mood}}");
    assert_eq!(
        context_diagnostics(&view, &visual),
        [(
            Severity::Warning,
            "Unknown variable {{mood}} renders as nothing.".to_owned()
        )]
    );
    click(&mut visual, EDITOR_SAVE_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_context(DEFAULT_CONTEXT_PRESET_ID).story_string,
        "{{persona}}{{mood}}"
    );
    assert_eq!(
        row_labels(&view, &visual),
        ["Default, Default, Edited built-in"]
    );
}

#[gpui::test]
async fn a_refused_save_shows_the_errors_in_a_wide_window_too_low_for_them(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = edit_default_context(cx);
    visual.simulate_resize(size(px(WIDE_WINDOW), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();
    click(&mut visual, CONTEXT_EDITOR_STORY_SELECTOR);
    keys(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "{{#if persona}}\n\n\n\n\n\n\n{{persona}}");
    let error = leak(editor_diagnostic_selector(0));
    let footer = bounds_of(&mut visual, EDITOR_SAVE_SELECTOR);
    let hidden = |error: Bounds<Pixels>| error.bottom() > footer.top();
    assert!(hidden(bounds_of(&mut visual, error)), "else nothing to do");

    click(&mut visual, EDITOR_SAVE_SELECTOR);
    visual.run_until_parked();

    assert!(!hidden(bounds_of(&mut visual, error)));
}

fn edit_default_context(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let (view, mut visual) = open_library_on(cx, Kind::ContextPreset);
    let default = object_selector(Kind::ContextPreset, DEFAULT_CONTEXT_PRESET_ID);
    click(&mut visual, leak(default));
    click(&mut visual, action(Kind::ContextPreset, Act::Edit));
    (view, visual)
}

#[gpui::test]
async fn a_wide_window_lists_the_diagnostics_under_the_fields_and_the_preview_keeps_its_height(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = edit_default_context(cx);
    let [first, last] = [0, 12].map(|position| leak(editor_diagnostic_selector(position)));
    let broken = "{{#if ocean}}{{/if}}".repeat(13);

    for expanded in [false, true] {
        click(&mut visual, CONTEXT_EDITOR_STORY_SELECTOR);
        keys(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, "{{persona}}");
        if expanded {
            keys(&mut visual, EXPAND_FIELD_KEYS);
        }
        let preview = bounds_of(&mut visual, TURN_PROMPT_PREVIEW_SELECTOR);
        let save = bounds_of(&mut visual, EDITOR_SAVE_SELECTOR);
        keys(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, &broken);

        assert_eq!(context_diagnostics(&view, &visual).len(), 13);
        assert_eq!(
            bounds_of(&mut visual, TURN_PROMPT_PREVIEW_SELECTOR),
            preview
        );
        assert_eq!(bounds_of(&mut visual, EDITOR_SAVE_SELECTOR), save);
        let line = bounds_of(&mut visual, first);
        assert!(
            line.right() <= preview.left(),
            "{line:?} beside {preview:?}"
        );
        assert!(rendered(&mut visual, last).is_some(), "the whole list");
    }
}

#[gpui::test]
async fn a_narrow_window_sums_the_diagnostics_up_in_a_line_kept_for_them(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = edit_default_context(cx);
    let broken = format!("{{{{mood}}}}{}", "{{/if}}".repeat(13));

    for window in [(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT), (480., 360.)] {
        for expanded in [false, true] {
            visual.simulate_resize(size(px(window.0), px(window.1)));
            draw_again(&mut visual);
            click(&mut visual, CONTEXT_EDITOR_STORY_SELECTOR);
            keys(&mut visual, SELECT_ALL_KEYS);
            type_into_focus(&mut visual, "{{persona}}");
            if expanded {
                keys(&mut visual, EXPAND_FIELD_KEYS);
            }
            // The field grows with its text unless it fills the form, so there only its place is
            // the notice's to move.
            let places = |visual: &mut VisualTestContext| {
                let story = bounds_of(visual, CONTEXT_EDITOR_STORY_SELECTOR);
                let save = bounds_of(visual, EDITOR_SAVE_SELECTOR);
                (story.origin, expanded.then_some(story.size), save)
            };
            let before = places(&mut visual);
            keys(&mut visual, SELECT_ALL_KEYS);
            type_into_focus(&mut visual, &broken);

            assert_eq!(context_diagnostics(&view, &visual).len(), 14);
            assert_eq!(
                places(&mut visual),
                before,
                "{window:?}, expanded {expanded}: nothing moves"
            );
            let line = bounds_of(&mut visual, "library-editor-notice");
            assert!(line.size.height <= px(24.), "{line:?}");
            assert!(line.bottom() < before.2.top(), "{line:?}");
            click(&mut visual, "library-editor-notice-details");
            assert_report_text(
                &shown,
                "Errors",
                &[
                    "Error: {{/if}}",
                    "Warning: Unknown variable {{mood}} renders as nothing.",
                ],
            );
            keys(&mut visual, "escape");
            if expanded {
                keys(&mut visual, "escape");
            }
        }
    }
}

#[gpui::test]
async fn a_reasoning_preset_with_only_a_prefix_warns_that_no_thinking_block_is_recognised(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_library_on(cx, Kind::ReasoningPreset);
    click(
        &mut visual,
        leak(object_selector(
            Kind::ReasoningPreset,
            DEEPSEEK_REASONING_PRESET_ID,
        )),
    );
    click(&mut visual, action(Kind::ReasoningPreset, Act::Edit));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Reasoning presets / DeepSeek")
    );
    assert_eq!(reasoning_diagnostics(&view, &visual), []);

    click(&mut visual, REASONING_EDITOR_SUFFIX_SELECTOR);
    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, "backspace");

    assert_eq!(
        reasoning_diagnostics(&view, &visual),
        [(
            Severity::Warning,
            "Thinking is recognised only with both Prefix and Suffix.".to_owned()
        )]
    );
    assert!(rendered(&mut visual, leak(editor_diagnostic_selector(0))).is_some());
    click(&mut visual, EDITOR_SAVE_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    let stored = stored_reasoning(DEEPSEEK_REASONING_PRESET_ID);
    assert_eq!(stored.suffix, "");
    assert!(!stored.prefix.is_empty());
}

const CHATML_TAKEN: &str = "A preset named ChatML already exists; rename it first.";

fn bundled_chatml() -> InstructPreset {
    builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.id == chatml_id())
        .expect("ChatML is built in")
        .preset
}

/// ChatML with another separator, so that it differs from the bundled copy in content alone.
fn edited_chatml() -> InstructPreset {
    InstructPreset {
        separator_sequence: "<sep>".to_owned(),
        ..bundled_chatml()
    }
}

fn squatter() -> InstructPreset {
    InstructPreset {
        name: "chatml".to_owned(),
        ..InstructPreset::default()
    }
}

/// The Library on its Instruct presets, over a database that `prepare` changed first.
fn open_instruct_library_after(
    cx: &mut TestAppContext,
    prepare: impl FnOnce(&mut adamantine_storage::db::Database),
) -> (Entity<AppView>, VisualTestContext) {
    let (_window, view, mut visual) = open_library(cx, startup_after(prepare), WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::InstructPreset)));
    (view, visual)
}

#[gpui::test]
async fn restore_built_in_shows_only_on_an_edited_built_in_and_clears_its_badge_after_a_typed_confirmation(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library_after(cx, |db| {
        preset_store::save(db, chatml_id(), &edited_chatml()).unwrap();
    });
    assert!(
        row_labels(&view, &visual).contains(&"ChatML, Edited built-in".to_owned()),
        "{:?}",
        row_labels(&view, &visual)
    );
    click(&mut visual, instruct_row(RAW_INSTRUCT_PRESET_ID));
    assert_eq!(
        rendered(&mut visual, action(Kind::InstructPreset, Act::Restore)),
        None
    );
    click(&mut visual, instruct_row(DEFAULT_INSTRUCT_PRESET_ID));
    assert_eq!(
        rendered(&mut visual, action(Kind::InstructPreset, Act::Restore)),
        None
    );
    click(&mut visual, instruct_row(chatml_id()));

    click(&mut visual, action(Kind::InstructPreset, Act::Restore));
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(stored_instruct(chatml_id()).separator_sequence, "<sep>");

    click(&mut visual, action(Kind::InstructPreset, Act::Restore));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    assert_eq!(stored_instruct(chatml_id()), bundled_chatml());
    assert!(
        row_labels(&view, &visual).contains(&"ChatML, Built-in".to_owned()),
        "{:?}",
        row_labels(&view, &visual)
    );
    assert_eq!(
        rendered(&mut visual, action(Kind::InstructPreset, Act::Restore)),
        None
    );
}

/// The title of the confirmation the menu entry `downs` presses of the down key reach on the
/// row of instruct preset `id` asks for, which the confirmation's Cancel then closes.
fn confirmation_from_the_row_menu(
    visual: &mut VisualTestContext,
    shown: &Rc<RefCell<Vec<FeedbackText>>>,
    id: Uuid,
    downs: usize,
) -> &'static str {
    right_click(visual, instruct_row(id));
    press(visual, &vec!["down"; downs].join(" "));
    activate_focused(visual);
    assert!(rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    let title = match shown.borrow().last() {
        Some(FeedbackText::Question { title, .. }) => *title,
        other => panic!("no confirmation: {other:?}"),
    };
    click(visual, CONFIRM_CANCEL_SELECTOR);
    title
}

#[gpui::test]
async fn a_preset_rows_menu_holds_export_and_restore_built_in_on_an_edited_built_in(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_instruct_library_after(cx, |db| {
        preset_store::save(db, chatml_id(), &edited_chatml()).unwrap();
    });
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = exported_path(&out, "chatml.json");

    right_click(&mut visual, instruct_row(chatml_id()));
    press(&mut visual, "down down down down");
    activate_focused(&mut visual);
    answer_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |_| file.exists());

    assert_eq!(
        confirmation_from_the_row_menu(&mut visual, &shown, chatml_id(), 5),
        "Restore built-in preset"
    );
    let alpaca = builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "Alpaca")
        .expect("Alpaca is built in")
        .id;
    assert_eq!(
        confirmation_from_the_row_menu(&mut visual, &shown, alpaca, 5),
        "Delete preset",
        "an unedited built-in has no Restore built-in"
    );
}

#[gpui::test]
async fn restore_built_in_is_refused_in_the_list_while_another_preset_holds_the_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let renamed = InstructPreset {
        name: "ChatML (mine)".to_owned(),
        ..edited_chatml()
    };
    let (view, mut visual) = open_instruct_library_after(cx, |db| {
        preset_store::save(db, chatml_id(), &renamed).unwrap();
        preset_store::create(db, &squatter()).unwrap();
    });
    click(&mut visual, instruct_row(chatml_id()));

    click(&mut visual, action(Kind::InstructPreset, Act::Restore));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    assert_eq!(list_note(&view, &visual).as_deref(), Some(CHATML_TAKEN));
    assert_eq!(stored_instruct(chatml_id()), renamed);
}

#[gpui::test]
async fn a_restore_refused_after_the_library_closed_says_so_in_a_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_instruct_library_after(cx, |db| {
        let renamed = InstructPreset {
            name: "ChatML (mine)".to_owned(),
            ..edited_chatml()
        };
        preset_store::save(db, chatml_id(), &renamed).unwrap();
        db.delete_preset::<InstructPreset, adamantine_storage::DbError>(alpaca_id(), || Ok(()))
            .unwrap();
        for name in ["chatml", "alpaca"] {
            let taken = InstructPreset {
                name: name.to_owned(),
                ..InstructPreset::default()
            };
            preset_store::create(db, &taken).unwrap();
        }
    });
    click(&mut visual, instruct_row(chatml_id()));

    for (restore, asks_first, says) in [
        (
            action(Kind::InstructPreset, Act::Restore),
            true,
            "Could not restore the preset",
        ),
        (
            GLOBAL_PRESET_RESTORE_DELETED_SELECTOR,
            false,
            "Could not restore the built-in presets",
        ),
    ] {
        let held = hold_write_lock();
        click_unsettled(&mut visual, restore);
        if asks_first {
            wait_until(&mut visual, |visual| {
                rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
            });
            click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
        }
        click_unsettled(&mut visual, LIBRARY_CLOSE_SELECTOR);
        store_what_waits(held, &mut visual);

        assert!(library_closed(&view, &visual));
        assert_toast_text(&shown, says);
        press_library_button(&mut visual);
        settle_stored_work(&mut visual);
        click(&mut visual, leak(rail_selector(Kind::InstructPreset)));
    }
}

#[gpui::test]
async fn restore_deleted_built_ins_shows_only_while_one_is_missing_and_brings_it_back(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library(cx);
    assert_eq!(
        rendered(&mut visual, GLOBAL_PRESET_RESTORE_DELETED_SELECTOR),
        None
    );
    let filter = bounds_of(&mut visual, LIBRARY_FILTER_SELECTOR);
    click(&mut visual, instruct_row(chatml_id()));
    click(&mut visual, action(Kind::InstructPreset, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_global_presets(&view, &mut visual);
    assert!(!row_labels(&view, &visual).contains(&"ChatML, Built-in".to_owned()));
    assert_eq!(
        bounds_of(&mut visual, LIBRARY_FILTER_SELECTOR),
        filter,
        "the toolbar stays as it was"
    );
    let last_row = builtin_instruct_presets()
        .iter()
        .filter(|preset| preset.id != chatml_id())
        .map(|preset| bounds_of(&mut visual, instruct_row(preset.id)).bottom())
        .fold(px(0.), Pixels::max);
    let restore = bounds_of(&mut visual, GLOBAL_PRESET_RESTORE_DELETED_SELECTOR);
    assert!(
        restore.top() >= last_row && restore.top() - last_row < px(16.),
        "the button follows the last row: {restore:?} after {last_row:?}"
    );

    click(&mut visual, GLOBAL_PRESET_RESTORE_DELETED_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    assert_eq!(stored_instruct(chatml_id()), bundled_chatml());
    assert!(row_labels(&view, &visual).contains(&"ChatML, Built-in".to_owned()));
    assert_eq!(
        rendered(&mut visual, GLOBAL_PRESET_RESTORE_DELETED_SELECTOR),
        None
    );
    assert_eq!(list_note(&view, &visual), None);
}

#[gpui::test]
async fn restore_deleted_built_ins_reports_each_refusal_and_stays_while_one_is_missing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library_after(cx, |db| {
        db.delete_preset::<InstructPreset, adamantine_storage::DbError>(chatml_id(), || Ok(()))
            .unwrap();
        preset_store::create(db, &squatter()).unwrap();
    });
    let button = bounds_of(&mut visual, GLOBAL_PRESET_RESTORE_DELETED_SELECTOR);

    click(&mut visual, GLOBAL_PRESET_RESTORE_DELETED_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    assert_eq!(list_note(&view, &visual).as_deref(), Some(CHATML_TAKEN));
    assert_eq!(
        bounds_of(&mut visual, GLOBAL_PRESET_RESTORE_DELETED_SELECTOR),
        button
    );
    assert!(bounds_of(&mut visual, LIST_NOTE_SELECTOR).top() >= button.bottom());
    assert!(
        stored_database()
            .get_preset::<InstructPreset>(chatml_id())
            .is_err()
    );
}

/// Exports the preset `id` of `kind` from its details and returns what the file holds. The toast
/// names the file and its action reveals it.
fn export_from_the_details(
    cx: &mut TestAppContext,
    kind: Kind,
    id: Uuid,
    file_name: &str,
) -> serde_json::Value {
    let shown = capture_feedback(cx);
    let revealed = reveals(cx);
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_library(cx, plaintext_startup(), WIDE_WINDOW);
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = exported_path(&out, file_name);
    click(&mut visual, leak(rail_selector(kind)));
    click(&mut visual, leak(object_selector(kind, id)));

    click(&mut visual, action(kind, Act::Export));
    answer_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |_| {
        matches!(shown.borrow().last(), Some(FeedbackText::Toast(_)))
    });

    assert_toast_mentions(&shown, &[&file.display().to_string()]);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_REVEAL_SELECTOR);
    assert_eq!(*revealed.borrow(), std::slice::from_ref(&file));
    serde_json::from_str(&std::fs::read_to_string(&file).expect("the file is written"))
        .expect("the file is JSON")
}

#[gpui::test]
async fn exporting_an_instruct_preset_writes_its_json(cx: &mut TestAppContext) {
    let written = export_from_the_details(cx, Kind::InstructPreset, chatml_id(), "chatml.json");

    assert_eq!(written["name"], "ChatML");
    assert!(
        written["input_sequence"]
            .as_str()
            .is_some_and(|sequence| sequence.contains("im_start")),
        "{written}"
    );
    assert_eq!(
        written,
        serde_json::to_value(bundled_chatml()).unwrap(),
        "the 3.x shape of the row"
    );
}

#[gpui::test]
async fn exporting_a_context_preset_writes_its_json(cx: &mut TestAppContext) {
    let written = export_from_the_details(
        cx,
        Kind::ContextPreset,
        DEFAULT_CONTEXT_PRESET_ID,
        "default.json",
    );

    assert_eq!(written["name"], "Default");
    assert!(
        written["story_string"]
            .as_str()
            .is_some_and(|story| !story.is_empty())
    );
}

#[gpui::test]
async fn exporting_a_reasoning_preset_writes_its_json(cx: &mut TestAppContext) {
    let written = export_from_the_details(
        cx,
        Kind::ReasoningPreset,
        DEEPSEEK_REASONING_PRESET_ID,
        "deepseek.json",
    );

    assert_eq!(written["name"], "DeepSeek");
    assert_eq!(written["prefix"], "<think>\n");
    assert_eq!(written["suffix"], "\n</think>");
}

#[gpui::test]
async fn a_locked_preset_can_be_exported_and_a_cancelled_dialog_writes_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_instruct_library(cx);
    click(&mut visual, instruct_row(RAW_INSTRUCT_PRESET_ID));
    assert_eq!(
        rendered(&mut visual, action(Kind::InstructPreset, Act::Edit)),
        None
    );
    assert_eq!(rendered(&mut visual, "Export\u{2026}"), None);
    hover(&mut visual, action(Kind::InstructPreset, Act::Export));
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(rendered(&mut visual, "Export\u{2026}").is_some());

    click(&mut visual, action(Kind::InstructPreset, Act::Export));
    answer_save_dialog(&mut visual, None);

    assert_eq!(toast_count(&mut visual), 0);
}

#[gpui::test]
async fn an_export_failure_is_reported_and_the_preset_list_stays_usable(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library(cx);
    click(&mut visual, instruct_row(chatml_id()));
    let out = tempfile::tempdir().expect("a directory to save in");
    let unwritable = out.path().join("missing").join("chatml.json");

    click(&mut visual, action(Kind::InstructPreset, Act::Export));
    answer_save_dialog(&mut visual, Some(unwritable.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert!(!unwritable.exists());
    assert_eq!(
        shown.borrow().first(),
        Some(&FeedbackText::Toast("Could not export the preset".into()))
    );
    assert!(!view.read_with(&visual, |view, _| view.work_busy()));
}

#[gpui::test]
async fn the_prompt_of_an_editors_preview_stays_in_place_when_the_first_render_arrives(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(adamantine_core::session::Role::User, "Hello")],
    );
    allow_library_reads(&visual);
    press_library_button(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::InstructPreset)));
    for window in [(1200., 800.), NARROWEST] {
        resize(&mut visual, window);
        click(&mut visual, instruct_row(chatml_id()));
        click_without_running_tasks(&mut visual, action(Kind::InstructPreset, Act::Edit));
        draw_again(&mut visual);
        let preview = instruct_preview(&view, &visual);
        assert_eq!(
            preview.read_with(&visual, |preview, _| preview.source()),
            None,
            "nothing is rendered yet"
        );
        let waiting = bounds_of(&mut visual, TURN_PROMPT_PREVIEW_TEXT_SELECTOR);

        wait_for_turn_prompt_preview(&mut visual, &preview, |source, text| {
            source == Some(PreviewSourceKind::CurrentChat) && text.contains("user\nHello")
        });

        let shown = bounds_of(&mut visual, TURN_PROMPT_PREVIEW_TEXT_SELECTOR);
        assert_eq!(shown.origin, waiting.origin, "{window:?}");
        keys(&mut visual, "escape");
    }
}

#[gpui::test]
async fn an_editors_current_chat_preview_follows_the_composer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(adamantine_core::session::Role::User, "Hello")],
    );
    allow_library_reads(&visual);
    press_library_button(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::InstructPreset)));
    click(&mut visual, instruct_row(chatml_id()));
    click(&mut visual, action(Kind::InstructPreset, Act::Edit));
    let preview = instruct_preview(&view, &visual);
    wait_for_turn_prompt_preview(&mut visual, &preview, |source, text| {
        source == Some(PreviewSourceKind::CurrentChat) && text.contains("user\nHello")
    });

    visual.update(|window, cx| {
        let composer = view.read(cx).chat().read(cx).composer_focus(cx);
        window.focus(&composer, cx);
        window.draw(cx).clear(cx);
        // In one update, since the Library takes the focus back after it.
        for key in ["z", "e", "b", "r", "a"] {
            window.dispatch_keystroke(Keystroke::parse(key).expect("the key parses"), cx);
        }
    });

    wait_for_turn_prompt_preview(&mut visual, &preview, |source, text| {
        source == Some(PreviewSourceKind::CurrentChat) && text.contains("user\nzebra")
    });
}

#[gpui::test]
async fn the_first_unlock_after_the_config_names_a_preset_resolves_it_without_a_warning(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    std::fs::write(
        adamantine_config::config_path(),
        "instruct_preset = \"ChatML\"\n",
    )
    .expect("the config is written");
    let (logged, _guard) = capture_log_messages();
    let (view, mut visual) = open_visual_app_with_config(
        cx,
        adamantine_config::load().expect("the config loads"),
        startup,
    );

    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);

    assert_eq!(
        saved_config().instruct_preset,
        Some(chatml_id().to_string())
    );
    let logged = logged.lock().expect("the log is not poisoned");
    assert!(
        !logged
            .iter()
            .any(|message| message == "app_view.preset_choice_unresolved"),
        "{logged:?}"
    );
}

#[gpui::test]
async fn restoring_a_built_in_restored_elsewhere_meanwhile_says_there_is_nothing_to_restore(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library_after(cx, |db| {
        preset_store::save(db, chatml_id(), &edited_chatml()).unwrap();
    });
    click(&mut visual, instruct_row(chatml_id()));
    preset_store::restore::<InstructPreset>(&stored_database(), chatml_id())
        .expect("restored outside the window");

    click(&mut visual, action(Kind::InstructPreset, Act::Restore));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    assert_eq!(
        list_note(&view, &visual).as_deref(),
        Some(
            "the instruct preset ChatML is not an edited built-in, so there is nothing to restore"
        )
    );
    assert_eq!(stored_instruct(chatml_id()), bundled_chatml());
}

#[gpui::test]
async fn a_restore_refused_once_the_list_is_off_the_screen_says_so_in_a_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (_view, mut visual) = open_instruct_library_after(cx, |db| {
        let renamed = InstructPreset {
            name: "Mine".to_owned(),
            ..bundled_chatml()
        };
        preset_store::save(db, chatml_id(), &renamed).unwrap();
        preset_store::create(db, &squatter()).unwrap();
    });
    type Leave = fn(&mut VisualTestContext);
    let leaves: [(&str, Leave); 4] = [
        ("another section", |visual| {
            click_unsettled(visual, leak(rail_selector(Kind::SamplingPreset)));
        }),
        ("the details of a narrow window", |visual| {
            visual.simulate_resize(size(px(NARROW_WINDOW), px(720.)));
            click_unsettled(visual, instruct_row(chatml_id()));
        }),
        ("a filter that nothing matches", |visual| {
            press_unsettled(visual, filter_shortcut());
            visual.simulate_input("zz");
        }),
        ("an editor", |visual| press_unsettled(visual, NEW_ITEM_KEYS)),
    ];
    for (shown, leave) in leaves {
        feedback.borrow_mut().clear();
        visual.simulate_resize(size(px(WIDE_WINDOW), px(720.)));
        // The way through another section empties the filter.
        for kind in [Kind::SamplingPreset, Kind::InstructPreset] {
            click(&mut visual, leak(rail_selector(kind)));
        }
        click(&mut visual, instruct_row(chatml_id()));
        click(&mut visual, action(Kind::InstructPreset, Act::Restore));
        let held = hold_write_lock();
        click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);

        leave(&mut visual);
        visual.run_until_parked();
        store_what_waits(held, &mut visual);

        let toast = FeedbackText::Toast("Could not restore the preset".into());
        assert_eq!(feedback.borrow().last(), Some(&toast), "behind {shown}");
    }
}

fn alpaca_id() -> Uuid {
    builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "Alpaca")
        .expect("Alpaca is built in")
        .id
}

#[gpui::test]
async fn deleting_an_instruct_preset_asks_first_and_then_removes_its_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_instruct_library(cx);
    click(&mut visual, instruct_row(alpaca_id()));

    click(&mut visual, action(Kind::InstructPreset, Act::Delete));

    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Delete preset",
            body: "Delete the instruct preset \"Alpaca\"? You can restore it later.".into(),
        })
    );
    assert!(
        stored_database()
            .get_preset::<InstructPreset>(alpaca_id())
            .is_ok()
    );
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    assert!(
        stored_database()
            .get_preset::<InstructPreset>(alpaca_id())
            .is_err()
    );
    assert!(
        !row_labels(&view, &visual)
            .iter()
            .any(|row| row.starts_with("Alpaca")),
        "{:?}",
        row_labels(&view, &visual)
    );
}

#[gpui::test]
async fn an_instruct_preset_renamed_to_a_name_in_use_is_refused_in_its_editor(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_instruct_library(cx);
    click(&mut visual, instruct_row(chatml_id()));
    click(&mut visual, action(Kind::InstructPreset, Act::Edit));
    click(&mut visual, EDITOR_NAME_SELECTOR);
    keys(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "alpaca");

    click(&mut visual, EDITOR_SAVE_SELECTOR);
    wait_for_global_presets(&view, &mut visual);

    let refusal = name_error(&view, &visual);
    assert_eq!(
        refusal.as_deref(),
        Some("another instruct preset is named \"alpaca\"")
    );
    assert_eq!(stored_instruct(chatml_id()), bundled_chatml());
}

#[gpui::test]
async fn a_value_of_line_breaks_or_spaces_says_so_beside_its_label_and_moves_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_instruct_library(cx);
    click(&mut visual, instruct_row(alpaca_id()));
    click(&mut visual, action(Kind::InstructPreset, Act::Edit));
    let field = instruct_field_selector(InstructField::FirstInputSequence);
    let note = "instruct-editor-first-input-sequence-blank";

    assert!(rendered(&mut visual, "instruct-editor-input-suffix-blank").is_some());
    assert!(rendered(&mut visual, "instruct-editor-input-sequence-blank").is_none());

    for window in [(1200., 720.), (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)] {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        draw_again(&mut visual);
        click_in_instruct_editor(&mut visual, field);
        keys(&mut visual, SELECT_ALL_KEYS);
        keys(&mut visual, "backspace");
        assert!(rendered(&mut visual, note).is_none(), "an empty value");
        let empty = bounds_of(&mut visual, field);

        type_into_focus(&mut visual, " ");

        let said = bounds_of(&mut visual, note);
        assert!(said.bottom() <= empty.top(), "{said:?} above {empty:?}");
        assert_eq!(bounds_of(&mut visual, field), empty, "{window:?}");
    }
}
