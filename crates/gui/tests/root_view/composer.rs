//! The composer card: Send, its hint and placeholder, the writing status line and layout.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adamantine_core::config::{Config, ThemeChoice};
use adamantine_core::group_chat::ChatMode;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    CHAT_ERROR_SELECTOR, COMPOSER_CARD_SELECTOR, COMPOSER_EDIT_CANCEL_SELECTOR,
    COMPOSER_EDIT_SELECTOR, COMPOSER_SELECTOR, CONTEXT_STRIP_SELECTOR, DOCK_SELECTOR,
    DRAFT_BODY_SELECTOR, MESSAGE_LIST_SELECTOR, NO_SESSION_SELECTOR, PLACEHOLDER_SELECTOR,
    RETRY_SELECTOR, SEND_HINT_SELECTOR, SEND_SELECTOR, STOP_SELECTOR, UNANSWERED_SELECTOR,
    WRITING_STATUS_SELECTOR, edit_selector, message_selector, previous_selector,
};
use adamantine_gui::composer_chips::{
    CHIP_MENU_SELECTOR, PROMPT_CHIP_SELECTOR, SAMPLING_CHIP_SELECTOR, SAMPLING_NEW_SELECTOR,
    WORLD_BOOK_NEW_SELECTOR, WORLD_BOOKS_CHIP_SELECTOR,
};
use adamantine_gui::panes::CHAT_SELECTOR;
use adamantine_gui::settings_modal::SEND_WITH_ENTER_SELECTOR;
use adamantine_gui::sidebar::row_selector;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{ClipboardItem, Entity, Modifiers, TestAppContext, VisualTestContext, point, px, size};
use gpui_component::{ActiveTheme as _, Theme};
use tokio::runtime::Runtime;

use crate::support::*;

fn composer_placeholder(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    chat_value(view, visual, |chat, _| chat.composer_placeholder())
}

fn writing_status(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, cx| chat.writing_status(cx))
}

fn drawn_writing_status(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| {
        chat.drawn_writing_status().map(str::to_owned)
    })
}

/// A disabled button is not a Tab stop, so whether Tab can reach Send is whether it is enabled.
#[gpui::test]
async fn send_is_disabled_while_the_draft_is_empty_or_only_whitespace(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);

    tab_past_the_chips(&view, &mut visual);
    assert!(!action_focused(&view, &mut visual), "an empty draft");

    paste_into_composer(&mut visual, " \n \t ");
    tab_past_the_chips(&view, &mut visual);
    assert!(!action_focused(&view, &mut visual), "a blank draft");
    click(&mut visual, SEND_SELECTOR);
    assert_eq!(stored_messages(&id), Vec::new());
    focus_composer(&mut visual);
    for key in ["enter", primary_enter()] {
        press(&mut visual, key);
        assert!(
            !chat_value(&view, &visual, |chat, _| chat.is_generating()),
            "{key} sends no blank draft"
        );
        // A request the app refused would have ended by now and said why.
        assert_eq!(
            chat_value(&view, &visual, |chat, _| chat.error().map(str::to_owned)),
            None,
            "{key}"
        );
        assert_eq!(composer_text(&view, &visual).trim(), "", "{key}");
    }
    assert_eq!(stored_messages(&id), Vec::new());

    focus_composer(&mut visual);
    keys(&mut visual, "ctrl-a backspace");
    type_text(&mut visual, "hi");
    tab_past_the_chips(&view, &mut visual);
    assert!(action_focused(&view, &mut visual), "Send follows the chips");
    activate_focused(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);
    assert_eq!(stored_messages(&id)[0], (Role::User, "hi".to_owned()));
    tab_past_the_chips(&view, &mut visual);
    assert!(
        !action_focused(&view, &mut visual),
        "sending empties the draft"
    );
}

const ENTER_SENDS_HINT: &str = "Enter to send, Shift+Enter for a new line";
const MODIFIER_ENTER_SENDS_HINT: &str = if cfg!(target_os = "macos") {
    "Cmd+Enter to send, Enter for a new line"
} else {
    "Ctrl+Enter to send, Enter for a new line"
};

#[gpui::test]
async fn the_send_hint_follows_the_send_with_enter_setting(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    assert_eq!(send_hint(&view, &visual), ENTER_SENDS_HINT);
    let hint = rendered(&mut visual, SEND_HINT_SELECTOR).expect("the hint renders");
    let card = rendered(&mut visual, COMPOSER_CARD_SELECTOR).expect("the card renders");
    assert!(hint.top() >= card.bottom(), "{hint:?} {card:?}");

    open_settings(&mut visual);
    click(&mut visual, SEND_WITH_ENTER_SELECTOR);
    keys(&mut visual, "escape");

    assert_eq!(send_hint(&view, &visual), MODIFIER_ENTER_SENDS_HINT);
}

#[gpui::test]
async fn the_send_hint_reads_the_saved_setting_at_launch(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, visual, _) = open_chat_sending_with_shift_enter(cx, &server);

    assert_eq!(send_hint(&view, &visual), MODIFIER_ENTER_SENDS_HINT);
}

#[gpui::test]
async fn the_composer_placeholder_names_the_sessions_character(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_chosen_roles(&[], Some("Ada Lovelace"), None);
    let (view, visual) = open_visual_app_with(cx, startup);

    assert_eq!(
        composer_placeholder(&view, &visual),
        "Message Ada Lovelace, or / for commands"
    );
}

#[gpui::test]
async fn the_composer_placeholder_names_no_one_in_a_chat_without_a_character(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, visual) = open_visual_app_with(cx, startup);

    assert_eq!(
        composer_placeholder(&view, &visual),
        "Message, or / for commands"
    );
}

#[gpui::test]
async fn the_composer_placeholder_names_no_one_in_a_group_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = store_cast_session(
        &["Ada Lovelace", "Bob Builder"],
        None,
        &[(Role::User, None), (Role::Assistant, None)],
    );
    let (view, visual) = open_visual_app_with(cx, startup);

    assert_eq!(
        composer_placeholder(&view, &visual),
        "Message, or @ to choose who replies"
    );
}

#[gpui::test]
async fn the_placeholder_ends_inside_the_field_and_its_hints_are_not_the_fields_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_chosen_roles(&[], Some("Ada Lovelace"), None);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    for width in [MIN_WINDOW_WIDTH, 1200.] {
        visual.simulate_resize(size(px(width), px(800.)));
        draw_again(&mut visual);

        let field = bounds_of(&mut visual, COMPOSER_SELECTOR);
        let line = bounds_of(&mut visual, PLACEHOLDER_SELECTOR);
        assert!(
            line.left() > field.left() && line.right() < field.right(),
            "{line:?} {field:?}"
        );
    }
    visual.simulate_accessibility_activation();
    draw_again(&mut visual);
    let spoken = visual
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("the accessibility tree is built");
    assert!(spoken.contains("\"Message Ada Lovelace\""), "{spoken}");

    focus_composer(&mut visual);
    visual.simulate_input("Hello");
    assert_eq!(rendered(&mut visual, PLACEHOLDER_SELECTOR), None);
}

#[gpui::test]
async fn with_no_session_open_there_are_no_chips_and_the_footer_keeps_its_size(
    cx: &mut TestAppContext,
) {
    for (width, height) in [(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT), (1200., 800.)] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
        visual.simulate_resize(size(px(width), px(height)));
        draw_again(&mut visual);
        let around = |visual: &mut VisualTestContext| {
            [SEND_SELECTOR, SEND_HINT_SELECTOR].map(|selector| bounds_of(visual, selector).size)
        };
        let empty = around(&mut visual);

        for selector in [
            WORLD_BOOKS_CHIP_SELECTOR,
            SAMPLING_CHIP_SELECTOR,
            PROMPT_CHIP_SELECTOR,
        ] {
            assert!(rendered(&mut visual, selector).is_none());
        }
        assert_eq!(context_strip(&view, &visual), None);
        assert!(rendered(&mut visual, NO_SESSION_SELECTOR).is_some());
        new_blank_chat(&view, &mut visual);

        assert!(context_strip(&view, &visual).is_some());
        assert_eq!(rendered(&mut visual, NO_SESSION_SELECTOR), None);
        assert_eq!(around(&mut visual), empty);
    }
}

/// Opens the chat of a session whose character is Ada, sends a message and leaves the reply
/// streaming.
fn start_a_reply_from_ada(
    cx: &mut TestAppContext,
    stream: &ScriptedStream,
) -> (Entity<AppView>, VisualTestContext) {
    let (startup, _) = startup_with_chosen_roles(&[], Some("Ada Lovelace"), None);
    adamantine_config::save(&Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    type_message(&mut visual, "Say hello");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    (view, visual)
}

#[gpui::test]
async fn the_status_line_counts_the_seconds_a_reply_has_been_writing_and_escape_stops_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = start_a_reply_from_ada(cx, &stream);

    assert_eq!(
        writing_status(&view, &visual).as_deref(),
        Some("Ada Lovelace is writing\u{2026} 0s")
    );
    let status = rendered(&mut visual, WRITING_STATUS_SELECTOR).expect("the status line renders");
    let card = rendered(&mut visual, COMPOSER_CARD_SELECTOR).expect("the card renders");
    assert!(status.bottom() <= card.top(), "{status:?} {card:?}");

    visual.executor().advance_clock(Duration::from_secs(12));
    visual.run_until_parked();
    assert_eq!(
        drawn_writing_status(&view, &visual).as_deref(),
        Some("Ada Lovelace is writing\u{2026} 12s")
    );
    // The reply is silent, so only the timer asks for the redraw each second.
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    let redraws = Rc::new(Cell::new(0));
    let counted = redraws.clone();
    let _redraws_counted =
        visual.update(|_, cx| cx.observe(&chat, move |_, _| counted.set(counted.get() + 1)));
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert_eq!(redraws.get(), 1);
    assert_eq!(
        drawn_writing_status(&view, &visual).as_deref(),
        Some("Ada Lovelace is writing\u{2026} 13s")
    );
    visual.executor().advance_clock(Duration::from_secs(112));
    visual.run_until_parked();
    assert_eq!(
        drawn_writing_status(&view, &visual).as_deref(),
        Some("Ada Lovelace is writing\u{2026} 2m 5s")
    );

    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(drawn_writing_status(&view, &visual), None);
    assert_eq!(rendered(&mut visual, WRITING_STATUS_SELECTOR), None);

    // Work the end of the reply started redraws a few more times. A timer that outlived the
    // reply would never leave three quiet seconds, and the wait would time out.
    wait_until(&mut visual, |visual| {
        redraws.set(0);
        for _ in 0..3 {
            visual.executor().advance_clock(Duration::from_secs(1));
            visual.run_until_parked();
        }
        redraws.get() == 0
    });
}

#[gpui::test]
async fn the_round_stop_button_stops_the_reply(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = start_a_reply_from_ada(cx, &stream);

    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    wait_until(&mut visual, |_| stream.client_left());
}

#[gpui::test]
async fn the_field_grows_with_its_text_to_eight_lines_and_then_scrolls(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    let mut height_with = |lines: usize| {
        paste_into_composer(&mut visual, &vec!["line"; lines].join("\n"));
        let height = rendered(&mut visual, COMPOSER_SELECTOR)
            .expect("the field renders")
            .size
            .height;
        visual.simulate_keystrokes("ctrl-a backspace");
        visual.run_until_parked();
        height
    };

    let (two, five, eight, twenty) = (
        height_with(2),
        height_with(5),
        height_with(8),
        height_with(20),
    );

    assert!(two < five && five < eight, "{two:?} {five:?} {eight:?}");
    assert_eq!(twenty, eight);
}

#[gpui::test]
async fn the_composer_is_one_card_holding_the_field_the_chips_and_send(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    let card = rendered(&mut visual, COMPOSER_CARD_SELECTOR).expect("the card renders");
    let field = rendered(&mut visual, COMPOSER_SELECTOR).expect("the field renders");
    let send = rendered(&mut visual, SEND_SELECTOR).expect("Send renders");
    for selector in [
        SAMPLING_CHIP_SELECTOR,
        WORLD_BOOKS_CHIP_SELECTOR,
        PROMPT_CHIP_SELECTOR,
        SEND_SELECTOR,
    ] {
        let control = rendered(&mut visual, selector).expect("the control renders");
        assert!(
            card.contains(&control.origin) && card.contains(&control.bottom_right()),
            "{selector} {control:?} {card:?}"
        );
        assert!(control.top() >= field.bottom(), "{selector} {control:?}");
        assert!(control.right() <= send.right(), "{selector} {control:?}");
    }
    let sampling = rendered(&mut visual, SAMPLING_CHIP_SELECTOR).expect("the chip renders");
    assert!(
        card.right() - send.right() < send.left() - card.left() && sampling.right() <= send.left(),
        "the chips sit on the right, before Send: {sampling:?} {send:?} {card:?}"
    );
}

/// The menus open upward from their chip with their right edges together. A window too narrow
/// for that shifts the menu to stay inside it, and a window too short makes the menu shorter
/// rather than let it cover its chip.
#[gpui::test]
async fn every_chip_menu_opens_inside_the_window_above_its_chip(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_deleted_character(&[], None);
    for number in 0..12 {
        store_preset(&stored_database(), &format!("Preset {number:02}"), 0.5);
    }
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    for window in [
        size(px(1200.), px(800.)),
        size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)),
    ] {
        visual.simulate_resize(window);
        visual.run_until_parked();
        for (chip, heading) in [
            (
                adamantine_gui::chat_view::CHOOSE_CHARACTER_SELECTOR,
                "Character",
            ),
            (SAMPLING_CHIP_SELECTOR, "Sampling preset"),
            (WORLD_BOOKS_CHIP_SELECTOR, "World books in this session"),
        ] {
            let trigger = rendered(&mut visual, chip).expect("the chip renders");
            click(&mut visual, chip);
            let heading_bounds = rendered(&mut visual, heading).expect("the menu opens");
            assert!(
                heading_bounds.left() >= px(0.)
                    && heading_bounds.right() <= window.width
                    && heading_bounds.top() >= px(0.)
                    && heading_bounds.bottom() <= window.height,
                "{chip} in {window:?}: {heading_bounds:?}"
            );
            let menu = rendered(&mut visual, CHIP_MENU_SELECTOR).expect("the menu renders");
            assert!(
                menu.top() >= px(0.) && menu.bottom() <= trigger.top(),
                "{chip} in {window:?} covers its chip: {menu:?} {trigger:?}"
            );
            // A shortened menu shortens its rows, not just its own box: what follows them,
            // the sampling menu's New preset row, stays inside it.
            let mut inside = vec![heading_bounds];
            if chip == SAMPLING_CHIP_SELECTOR {
                inside.push(bounds_of(&mut visual, SAMPLING_NEW_SELECTOR));
            }
            if chip == WORLD_BOOKS_CHIP_SELECTOR {
                inside.push(bounds_of(&mut visual, WORLD_BOOK_NEW_SELECTOR));
            }
            for part in inside {
                assert!(
                    part.top() >= menu.top() && part.bottom() <= menu.bottom(),
                    "{chip} in {window:?}: {part:?} leaves {menu:?}"
                );
            }
            if window.width == px(1200.) && heading != "Character" {
                // The heading ends one border and one padding inside the menu.
                // Layout snaps the popover to whole pixels and not the chip under it.
                let gap = trigger.right() - heading_bounds.right() - px(5.);
                assert!(gap.abs() < px(1.), "{chip}: {heading_bounds:?} {trigger:?}");
            }
            press(&mut visual, "escape");
        }
    }
}

/// The field is inset in the card's body, and the space around it is still part of the field to
/// whoever clicks it.
#[gpui::test]
async fn a_click_beside_the_field_inside_the_card_focuses_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    press(&mut visual, "escape");
    assert!(!composer_focused(&view, &mut visual));
    let body = rendered(&mut visual, COMPOSER_SELECTOR).expect("the body renders");

    visual.simulate_click(body.origin + point(px(3.), px(3.)), Modifiers::none());
    visual.run_until_parked();

    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn the_empty_composer_has_the_designs_measurements(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    // Wide enough for the 60% column to hold the chips on one line.
    let window = size(px(1700.), px(800.));
    visual.simulate_resize(window);
    visual.run_until_parked();
    let mut bounds =
        |selector: &'static str| rendered(&mut visual, selector).expect("the part renders");

    let chat = bounds(CHAT_SELECTOR);
    let column = bounds(DOCK_SELECTOR);
    let card = bounds(COMPOSER_CARD_SELECTOR);
    let strip = bounds(CONTEXT_STRIP_SELECTOR);
    assert_eq!(card.left() - column.left(), px(16.));
    assert_eq!(column.right() - card.right(), px(16.));
    assert_eq!(
        column.left() - chat.left(),
        chat.right() - column.right(),
        "the column is centered"
    );
    // A 39 px body over a 40 px footer, inside a 1 px border.
    assert_eq!(card.size.height, px(81.));
    assert_eq!(bounds(COMPOSER_SELECTOR).size.height, px(39.));
    assert_eq!(strip.top() - card.bottom(), px(6.));
    assert_eq!(window.height - strip.bottom(), px(12.));
    for chip in [SAMPLING_CHIP_SELECTOR, WORLD_BOOKS_CHIP_SELECTOR] {
        assert_eq!(bounds(chip).size.height, px(28.), "{chip}");
    }
    let send = bounds(SEND_SELECTOR);
    assert_eq!(send.size, size(px(32.), px(32.)));
    assert_eq!(card.right() - send.right(), px(9.));
    assert_eq!(card.bottom() - send.bottom(), px(9.));
}

#[gpui::test]
async fn a_reply_that_has_only_thought_is_thinking_over_the_line_its_text_will_take(
    cx: &mut TestAppContext,
) {
    a_reply_that_has_only_thought_is_thinking_over_the_line_its_text_will_take_at(cx, WIDE);
}

#[gpui::test]
async fn a_reply_that_has_only_thought_is_thinking_over_the_line_its_text_will_take_in_the_narrowest_window(
    cx: &mut TestAppContext,
) {
    a_reply_that_has_only_thought_is_thinking_over_the_line_its_text_will_take_at(cx, NARROWEST);
}

fn a_reply_that_has_only_thought_is_thinking_over_the_line_its_text_will_take_at(
    cx: &mut TestAppContext,
    window: (f32, f32),
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![
            phase(&[]),
            phase(&["plan"]),
            phase(&["\n</think>\n\n", "Done."]),
        ],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, _) = startup_with_chosen_roles(&[], Some("Ada Lovelace"), None);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    resize(&mut visual, window);
    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    let drawn = |view: &Entity<AppView>, visual: &VisualTestContext| {
        chat_value(view, visual, |chat, cx| chat.rendered_draft_text(cx)).unwrap_or_default()
    };
    wait_until(&mut visual, |visual| {
        drawn(&view, visual).trim_end() == "..."
    });
    let waiting = bounds_of(&mut visual, DRAFT_BODY_SELECTOR).size;

    stream.release();
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.reasoning().contains("plan"))
    });
    visual.executor().advance_clock(Duration::from_secs(9));
    visual.run_until_parked();

    assert_eq!(drawn(&view, &visual).trim_matches([' ', '\n']), "\u{a0}");
    assert_eq!(bounds_of(&mut visual, DRAFT_BODY_SELECTOR).size, waiting);
    assert_eq!(
        writing_status(&view, &visual).as_deref(),
        Some("Ada Lovelace is thinking\u{2026} 9s")
    );

    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.trim() == "Done.")
    });

    assert_eq!(
        writing_status(&view, &visual).as_deref(),
        Some("Ada Lovelace is writing\u{2026} 9s")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_message_left_without_a_reply_offers_retry_over_the_composer(cx: &mut TestAppContext) {
    a_message_left_without_a_reply_offers_retry_over_the_composer_at(cx, WIDE);
}

#[gpui::test]
async fn a_message_left_without_a_reply_offers_retry_over_the_composer_in_the_narrowest_window(
    cx: &mut TestAppContext,
) {
    a_message_left_without_a_reply_offers_retry_over_the_composer_at(cx, NARROWEST);
}

fn a_message_left_without_a_reply_offers_retry_over_the_composer_at(
    cx: &mut TestAppContext,
    window: (f32, f32),
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Answered."])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    // As a session opened after a restart is.
    let long = "Words that fill the list. ".repeat(60);
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &[(Role::User, &long)]);
    resize(&mut visual, window);
    draw_again(&mut visual);

    let line = bounds_of(&mut visual, UNANSWERED_SELECTOR);
    let text = body_text_bounds(&mut visual, 0);
    assert_eq!(line.size.height, px(36.));
    assert!(line.top() >= text.bottom(), "{line:?} covers {text:?}");
    assert_eq!(rendered(&mut visual, CHAT_ERROR_SELECTOR), None);

    click(&mut visual, RETRY_SELECTOR);
    wait_for_draft(&view, &mut visual, "Answered.");

    assert_eq!(rendered(&mut visual, UNANSWERED_SELECTOR), None);
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);
    assert_eq!(rendered(&mut visual, UNANSWERED_SELECTOR), None);
}

#[gpui::test]
async fn a_retry_that_is_refused_is_offered_again_beside_the_reason(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Answered."])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[(Role::User, "Hello")]);
    let path = adamantine_config::config_path();
    let config = std::fs::read_to_string(&path).expect("config.toml is readable");
    std::fs::write(&path, "tls_skip_verify = nope\n").expect("config.toml is writable");

    click(&mut visual, RETRY_SELECTOR);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    let reason = chat_error(&view, &visual).expect("the reason is shown");
    assert!(reason.contains("config.toml"), "{reason}");
    std::fs::write(&path, config).expect("config.toml is writable");
    click(&mut visual, RETRY_SELECTOR);
    wait_for_draft(&view, &mut visual, "Answered.");
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

/// The line that says there is no reply stands only where Retry is the thing left to do.
#[gpui::test]
async fn the_no_reply_line_gives_way_to_an_edit_the_speaker_question_and_a_branch_move(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let directed = GroupSetup {
        mode: ChatMode::Directed,
        ..GroupSetup::default()
    };
    let messages = [
        (Role::User, None, "Hi"),
        (Role::Assistant, Some(ADA), "Hello"),
        (Role::User, None, "Go"),
    ];
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &stream.api_url,
        directed,
        &messages,
        None,
    );
    let shown = |visual: &mut VisualTestContext| {
        draw_again(visual);
        rendered(visual, UNANSWERED_SELECTOR).is_some()
    };
    let asks_who = |view: &Entity<AppView>, visual: &VisualTestContext| {
        chat_value(view, visual, |chat, _| chat.who_speaks_next().is_some())
    };
    assert!(shown(&mut visual), "to begin with");

    hover(&mut visual, leak(message_selector(2)));
    click(&mut visual, leak(edit_selector(2)));
    assert!(!shown(&mut visual), "while the message is edited");
    click(&mut visual, COMPOSER_EDIT_CANCEL_SELECTOR);
    assert!(shown(&mut visual), "the edit cancelled");

    click(&mut visual, RETRY_SELECTOR);
    wait_until(&mut visual, |visual| asks_who(&view, visual));
    assert!(!shown(&mut visual), "while who speaks next is asked");
    // Typing a message puts the question away.
    type_message(&mut visual, "Never mind");
    assert!(!asks_who(&view, &visual));
    assert!(shown(&mut visual), "the question put away");

    // A second version of the last message, to move between.
    hover(&mut visual, leak(message_selector(2)));
    click(&mut visual, leak(edit_selector(2)));
    type_message(&mut visual, " again");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| asks_who(&view, visual));
    type_message(&mut visual, " again");
    assert!(shown(&mut visual), "on the second version");

    let held = hold_write_lock();
    hover(&mut visual, leak(message_selector(2)));
    click_unsettled(&mut visual, leak(previous_selector(2)));
    assert!(!shown(&mut visual), "while the branch moves");
    store_what_waits(held, &mut visual);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.messages()[2].text == "Go")
    });
    assert!(shown(&mut visual), "on the branch moved to");
}

#[gpui::test]
async fn the_no_reply_line_needs_a_connection(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Chat", 1)]);
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    click(&mut visual, leak(row_selector(&ids[0])));
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| !chat.messages().is_empty())
    });
    draw_again(&mut visual);

    assert!(send_unavailable(&view, &visual).is_some());
    assert_eq!(rendered(&mut visual, UNANSWERED_SELECTOR), None);
}

#[gpui::test]
async fn a_reply_stopped_before_it_said_anything_leaves_retry_behind(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&[])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(rendered(&mut visual, UNANSWERED_SELECTOR), None);

    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);
    draw_again(&mut visual);

    assert!(rendered(&mut visual, UNANSWERED_SELECTOR).is_some());
}

#[gpui::test]
async fn only_a_send_that_works_has_the_primary_fill(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    let fill = |visual: &mut VisualTestContext| {
        draw_again(visual);
        let bounds = bounds_of(visual, SEND_SELECTOR);
        fill_of(visual, bounds)
    };
    let (primary, quiet) = visual.update(|_, cx| (cx.theme().button_primary, cx.theme().secondary));

    assert_eq!(fill(&mut visual), Some(quiet.into()));

    type_message(&mut visual, "Hi");
    assert_eq!(fill(&mut visual), Some(primary.into()));
}

#[gpui::test]
async fn the_edit_line_floats_over_the_end_of_the_list_and_moves_no_message(
    cx: &mut TestAppContext,
) {
    let long = "Words that fill the list. ".repeat(60);
    for window in [NARROWEST, WIDE] {
        let _data_dir = isolated_data_dir();
        let messages = [
            (Role::User, "Hi"),
            (Role::Assistant, long.as_str()),
            (Role::User, "Go"),
        ];
        let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);
        resize(&mut visual, window);
        draw_again(&mut visual);
        let places = |visual: &mut VisualTestContext| {
            draw_again(visual);
            (
                bounds_of(visual, MESSAGE_LIST_SELECTOR),
                body_text_bounds(visual, 1),
                body_text_bounds(visual, 2),
            )
        };
        hover(&mut visual, leak(message_selector(2)));
        let before = places(&mut visual);

        click(&mut visual, leak(edit_selector(2)));

        assert_eq!(places(&mut visual), before, "{window:?}");
        let line = bounds_of(&mut visual, COMPOSER_EDIT_SELECTOR);
        let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
        let (list, ..) = before;
        assert!(line.bottom() <= card.top(), "{window:?} {line:?} {card:?}");
        assert!(line.top() >= list.bottom() - px(24.), "{window:?} {line:?}");

        click(&mut visual, COMPOSER_EDIT_CANCEL_SELECTOR);
        assert_eq!(places(&mut visual), before, "{window:?} cancelled");
    }
}

#[gpui::test]
async fn the_edit_line_stands_under_the_status_line_and_the_failure_line(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    for window in [NARROWEST, WIDE] {
        let stream = ScriptedStream::failing(&runtime, vec![phase(&["Once"])]);
        let _data_dir = isolated_data_dir();
        let messages = [(Role::User, "Hi"), (Role::Assistant, "Hello")];
        let (view, mut visual, _) = open_chat(cx, &stream.api_url, &messages);
        resize(&mut visual, window);
        type_message(&mut visual, "Go");
        press_enter(&mut visual);
        wait_for_draft(&view, &mut visual, "Once");
        focus_message(&mut visual, 0);
        click(&mut visual, leak(edit_selector(0)));

        let edit = bounds_of(&mut visual, COMPOSER_EDIT_SELECTOR);
        let status = bounds_of(&mut visual, WRITING_STATUS_SELECTOR);
        assert!(
            status.bottom() <= edit.top(),
            "{window:?} {status:?} {edit:?}"
        );

        stream.release();
        wait_for_idle_chat(&view, &mut visual);
        draw_again(&mut visual);
        let edit = bounds_of(&mut visual, COMPOSER_EDIT_SELECTOR);
        let failure = bounds_of(&mut visual, CHAT_ERROR_SELECTOR);
        assert!(
            failure.bottom() <= edit.top(),
            "{window:?} {failure:?} {edit:?}"
        );
    }
}

#[gpui::test]
async fn the_clock_starts_again_for_each_speaker_of_a_group(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["A1", "B1"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        GroupSetup::default(),
        &[],
        None,
    );
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "A1");
    visual.executor().advance_clock(Duration::from_secs(11));
    visual.run_until_parked();
    assert_eq!(
        writing_status(&view, &visual),
        Some(format!("{ADA} is writing\u{2026} 11s"))
    );

    let seen = Rc::new(RefCell::new(Vec::new()));
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    let _observing = visual.update(|_, cx| {
        let seen = seen.clone();
        cx.observe(&chat, move |chat, cx| {
            seen.borrow_mut().extend(chat.read(cx).writing_status(cx));
        })
    });
    replies.release();
    wait_for_draft(&view, &mut visual, "B1");

    assert_eq!(
        writing_status(&view, &visual),
        Some(format!("{BOB} is writing\u{2026} 0s"))
    );
    let choosing: Vec<String> = seen
        .take()
        .into_iter()
        .filter(|status| status.starts_with("Choosing"))
        .collect();
    assert!(!choosing.is_empty());
    assert!(
        choosing
            .iter()
            .all(|status| status == "Choosing who speaks\u{2026} 0s"),
        "{choosing:?}"
    );
    replies.release();
    wait_for_idle_chat(&view, &mut visual);
}

fn caret_drawn(visual: &mut VisualTestContext) -> bool {
    visual.update(|window, cx| {
        let caret = gpui::Background::from(Theme::global(cx).caret);
        let width = px(1.).scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .any(|quad| quad.background == caret && quad.bounds.size.width == width)
    })
}

/// How often the caret appears or disappears, each a redraw of the window, within `seconds`.
fn caret_blinks(visual: &mut VisualTestContext, seconds: usize) -> usize {
    const STEPS_PER_SECOND: usize = 10;
    const STEP: Duration = Duration::from_millis(100);
    let mut drawn = caret_drawn(visual);
    let mut blinks = 0;
    for _ in 0..seconds * STEPS_PER_SECOND {
        advance_feedback_clock(visual, STEP);
        let was_drawn = drawn;
        drawn = caret_drawn(visual);
        blinks += usize::from(drawn != was_drawn);
    }
    blinks
}

#[gpui::test]
async fn the_caret_stops_blinking_while_no_one_types_and_a_key_starts_it_again(
    cx: &mut TestAppContext,
) {
    const ACTIVE: usize = 5;
    const IDLE: usize = 20;
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    activate_window(&mut visual);
    focus_composer(&mut visual);

    assert!(caret_blinks(&mut visual, ACTIVE) > 0);
    caret_blinks(&mut visual, IDLE);
    assert_eq!(caret_blinks(&mut visual, IDLE), 0, "after resting");
    assert!(caret_drawn(&mut visual), "the resting caret is visible");

    set_theme(cx, &view, ThemeChoice::Dark);
    press(&mut visual, "a");
    assert!(caret_blinks(&mut visual, ACTIVE) > 0, "after a key");
    caret_blinks(&mut visual, IDLE);
    assert_eq!(caret_blinks(&mut visual, IDLE), 0, "after a theme change");
}

/// Off macOS the toolkit has these keys cut whatever is selected, nothing too.
#[gpui::test]
async fn shift_delete_cuts_a_selection_and_otherwise_deletes_one_character(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    focus_composer(&mut visual);
    type_text(&mut visual, "abc");
    press(&mut visual, "home");
    visual.write_to_clipboard(ClipboardItem::new_string("kept".to_owned()));

    press(&mut visual, "shift-delete");
    assert_eq!(composer_text(&view, &visual), "bc");
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some("kept"));

    press(&mut visual, SELECT_ALL_KEYS);
    press(&mut visual, "shift-delete");
    assert_eq!(composer_text(&view, &visual), "");
    let cut = if cfg!(target_os = "macos") {
        "kept"
    } else {
        "bc"
    };
    assert_eq!(clipboard_text(&mut visual).as_deref(), Some(cut));
}
