//! The command drawer and the banner docked on the composer card.

use std::time::Duration;

use adamantine_app::data_dir::set_up_passkey;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::session::Role;
use adamantine_gui::app_view::{AppView, OPEN_COMMAND_DRAWER_KEYS, Screen};
use adamantine_gui::chat_view::{
    BANNER_DISMISS_SELECTOR, CHAT_ERROR_SELECTOR, COMPOSER_CARD_SELECTOR, COMPOSER_SELECTOR,
    DOCKED_BANNER_SELECTOR, DRAWER_FAILURE_SELECTOR, DRAWER_HEADING_SELECTOR, DRAWER_SELECTOR,
    MESSAGE_LIST_SELECTOR, NEW_MACRO_LABEL, REVIEW_SESSION_ROLES_SELECTOR, SEND_SELECTOR,
    WRITING_STATUS_SELECTOR, drawer_category_selector, drawer_row_selector,
};
use adamantine_gui::composer_chips::SAMPLING_CHIP_SELECTOR;
use adamantine_gui::keyboard::{PANE_FOCUS_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::launch::{self, Target};
use adamantine_gui::panes::CHAT_SELECTOR;
use adamantine_gui::settings_modal::{OPEN_PASSKEY_DIALOG_SELECTOR, Section};
use adamantine_gui::sidebar::LIBRARY_BUTTON_SELECTOR;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{
    Background, Bounds, ClipboardItem, Entity, Hsla, Keystroke, Pixels, TestAppContext,
    VisualTestContext, px, size,
};
use gpui_component::Theme;
use tokio::runtime::Runtime;

use crate::support::*;
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::library::{
    EDITOR_NAME_SELECTOR, Kind, NEW_SELECTOR as LIBRARY_NEW_SELECTOR, rail_selector,
};

/// Replaces the whole of the focused composer's text with `text`, as selecting it and typing does.
fn replace_composer_text(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_keystrokes("ctrl-a backspace");
    type_into_focus(visual, text);
}

/// Opens the drawer on the empty composer, types `query` after its slash, and runs the highlighted
/// command with one Enter.
fn run_from_drawer(view: &Entity<AppView>, visual: &mut VisualTestContext, query: &str) {
    open_drawer_with_keys(view, visual);
    type_into_focus(visual, query);
    press_enter(visual);
    visual.run_until_parked();
    assert!(!drawer_open(view, visual), "running closes the drawer");
    assert_eq!(rendered(visual, DRAWER_SELECTOR), None);
}

const DRAFT: &str = "a half-written reply";

#[gpui::test]
async fn the_drawer_opens_on_top_of_the_composer_and_lists_every_command(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    assert!(!drawer_open(&view, &visual));
    assert_eq!(rendered(&mut visual, DRAWER_SELECTOR), None);

    open_drawer_with_keys(&view, &mut visual);

    assert!(!dialog_open(&mut visual), "the drawer is not a dialog");
    let drawer = rendered(&mut visual, DRAWER_SELECTOR).expect("the drawer renders");
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).expect("the composer renders");
    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    assert!(drawer.bottom() <= composer.top(), "{drawer:?} {composer:?}");
    assert!(drawer.left() >= chat.left() && drawer.right() <= chat.right());
    assert_eq!(drawer_commands(&view, &visual).len(), solo_commands().len());
    assert_eq!(
        composer_text(&view, &visual),
        "/",
        "the shortcut types the slash"
    );
    assert!(composer_focused(&view, &mut visual));
    let first = drawer_commands(&view, &visual)[0];
    assert!(rendered(&mut visual, leak(drawer_row_selector(first))).is_some());
}

#[gpui::test]
async fn the_drawer_opens_from_every_pane_and_again_on_the_command_being_typed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[(Role::User, "Hi")]);

    for pane in PANE_FOCUS_KEYS {
        visual.simulate_keystrokes(pane);
        visual.run_until_parked();
        open_drawer_with_keys(&view, &mut visual);
        type_into_focus(&mut visual, "ret");
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(!drawer_open(&view, &visual), "{pane}");
        open_drawer_with_keys(&view, &mut visual);
        assert_eq!(composer_text(&view, &visual), "/ret", "{pane}");
        assert_eq!(drawer_commands(&view, &visual).first(), Some(&"/retry"));
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(!drawer_open(&view, &visual), "{pane}");
        assert!(composer_focused(&view, &mut visual), "{pane}");
        replace_composer_text(&mut visual, "");
    }
}

#[gpui::test]
async fn the_drawer_shortcut_does_nothing_while_settings_or_the_library_is_open(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);

    for (name, open) in [
        (
            "the Library",
            press_library_button as fn(&mut VisualTestContext),
        ),
        ("Settings", open_settings),
    ] {
        open(&mut visual);
        assert!(dialog_open(&mut visual), "{name} is a modal");

        assert_drawer_stays_closed(&view, &mut visual);

        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(!dialog_open(&mut visual), "{name} is closed again");
    }
}

#[gpui::test]
async fn the_drawer_shortcut_does_nothing_when_the_focus_has_left_an_open_dialog(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_settings(&mut visual);
    let composer = chat_value(&view, &visual, |chat, cx| chat.composer_focus(cx));
    visual.update(|window, cx| window.focus(&composer, cx));
    visual.run_until_parked();
    assert!(dialog_open(&mut visual));
    assert!(
        composer_focused(&view, &mut visual),
        "the focus is outside the dialog"
    );

    assert_drawer_stays_closed(&view, &mut visual);
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn the_drawer_shortcut_does_nothing_while_a_confirmation_is_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    ask_to_delete(&view, &mut visual, &id);
    assert!(dialog_open(&mut visual));

    assert_drawer_stays_closed(&view, &mut visual);
}

#[gpui::test]
async fn the_drawer_shortcut_does_nothing_while_the_passkey_dialog_is_open(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_settings_at(&mut visual, Section::DataSecurity);
    click(&mut visual, OPEN_PASSKEY_DIALOG_SELECTOR);
    assert!(view.read_with(&visual, |view, cx| view.passkey_dialog(cx).is_some()));

    assert_drawer_stays_closed(&view, &mut visual);
}

#[gpui::test]
async fn the_drawer_filters_by_name_alias_and_description(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);

    for (text, expected, matched_through) in [
        ("/ret", "/retry", "a name"),
        ("/cont", "/continue", "an alias"),
        ("/EMPTY", "/clear", "a description, in any case"),
    ] {
        replace_composer_text(&mut visual, text);
        assert_eq!(
            drawer_commands(&view, &visual),
            [expected],
            "{matched_through}"
        );
        assert!(rendered(&mut visual, leak(drawer_row_selector(expected))).is_some());
    }

    replace_composer_text(&mut visual, "/zzz");
    assert!(!drawer_open(&view, &visual), "nothing matches");
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Unknown command /zzz")
    );
}

#[gpui::test]
async fn the_shortcut_never_edits_a_message_being_written(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    type_message(&mut visual, DRAFT);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.run_until_parked();

    visual.simulate_keystrokes(OPEN_COMMAND_DRAWER_KEYS);
    visual.run_until_parked();

    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), DRAFT);
    assert!(!drawer_open(&view, &visual));
}

#[gpui::test]
async fn the_drawer_runs_a_command_with_an_empty_draft(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    run_from_drawer(&view, &mut visual, "retry");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("There is no reply to retry.")
    );
    assert_eq!(composer_text(&view, &visual), "");
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn arrow_keys_move_the_highlight_and_one_enter_runs_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");
    assert_eq!(
        drawer_commands(&view, &visual)[..2],
        ["/retry", "/continue"]
    );

    visual.simulate_keystrokes("down");
    visual.run_until_parked();
    press_enter(&mut visual);
    settle_stored_work(&mut visual);

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("There is no assistant reply to continue.")
    );
    assert!(!drawer_open(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn clicking_a_drawer_row_runs_its_command(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");

    click(&mut visual, leak(drawer_row_selector("/continue")));

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("There is no assistant reply to continue.")
    );
    assert!(!drawer_open(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn one_escape_closes_the_drawer_and_returns_to_the_composer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "cle");

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert!(!drawer_open(&view, &visual));
    assert_eq!(rendered(&mut visual, DRAWER_SELECTOR), None);
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(
        composer_text(&view, &visual),
        "/cle",
        "Escape keeps the text"
    );
    assert_eq!(open_id(&view, &visual), Some(id));
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(chat_note(&view, &visual), None);
}

#[gpui::test]
async fn escape_in_the_drawer_leaves_the_reply_streaming(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["A partial reply"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Tell a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "A partial reply");
    open_drawer_with_keys(&view, &mut visual);

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert!(!drawer_open(&view, &visual));
    assert!(is_generating(&view, &visual), "Esc closes one layer");
    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);
}

/// How far in from each side of the composer card the frames draw what is docked on it, which
/// keeps its square bottom corners on the straight part of the card's rounded top edge.
const DOCK_INSET: Pixels = px(22.);

/// Asserts that what is rendered under `selector` rests on the composer card's top edge, the
/// design's inset in from each of the card's sides.
fn assert_docked_on_the_card(visual: &mut VisualTestContext, selector: &'static str) {
    let docked = bounds_of(visual, selector);
    let card = bounds_of(visual, COMPOSER_CARD_SELECTOR);
    assert_eq!(
        docked.bottom(),
        card.top(),
        "{selector} {docked:?} {card:?}"
    );
    assert_eq!(docked.left() - card.left(), DOCK_INSET, "{selector}");
    assert_eq!(card.right() - docked.right(), DOCK_INSET, "{selector}");
}

/// Whether the last frame painted a single quad of `fill` over the whole of `area`.
fn painted_over(visual: &mut VisualTestContext, area: Bounds<Pixels>, fill: Hsla) -> bool {
    visual.update(|window, _| {
        let area = area.scale(window.scale_factor());
        window.painted_quads().iter().any(|quad| {
            // The union, because `Bounds::contains` leaves out the far edges.
            quad.background == Background::from(fill) && quad.bounds.union(&area) == quad.bounds
        })
    })
}

#[gpui::test]
async fn the_drawer_floats_over_the_status_line_without_moving_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["A partial reply"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &stream.api_url, &[]);

    open_drawer_with_keys(&view, &mut visual);
    assert_docked_on_the_card(&mut visual, DRAWER_SELECTOR);
    replace_composer_text(&mut visual, "Tell a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "A partial reply");
    let status_before = bounds_of(&mut visual, WRITING_STATUS_SELECTOR);
    let card_before = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    open_drawer_with_keys(&view, &mut visual);

    assert_docked_on_the_card(&mut visual, DRAWER_SELECTOR);
    let drawer = bounds_of(&mut visual, DRAWER_SELECTOR);
    assert!(
        drawer.top() <= status_before.top(),
        "the drawer covers the status line: {drawer:?} {status_before:?}"
    );
    assert_eq!(
        bounds_of(&mut visual, WRITING_STATUS_SELECTOR),
        status_before
    );
    assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), card_before);
    visual.simulate_keystrokes("escape");
    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn opening_the_drawer_leaves_the_message_list_where_it_was(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);

    open_drawer_with_keys(&view, &mut visual);
    assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
    assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), card);

    replace_composer_text(&mut visual, "/n");
    assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
}

/// The height of a category's badge: the 11 px text's line and 1 px of padding over and under it.
const CATEGORY_BADGE_HEIGHT: Pixels = px(17.);

#[gpui::test]
async fn every_drawer_row_ends_in_its_category(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);

    let heading = bounds_of(&mut visual, DRAWER_HEADING_SELECTOR);
    let first = leak(drawer_row_selector(drawer_commands(&view, &visual)[0]));
    assert!(heading.bottom() <= bounds_of(&mut visual, first).top());

    for command in solo_commands() {
        replace_composer_text(&mut visual, command.name);

        let row = bounds_of(&mut visual, leak(drawer_row_selector(command.name)));
        let category = bounds_of(&mut visual, leak(drawer_category_selector(command.name)));
        assert_eq!(category.right(), row.right(), "{}", command.name);
        assert_eq!(
            category.size.height, CATEGORY_BADGE_HEIGHT,
            "{}",
            command.name
        );
        assert!(
            category.left() > row.center().x,
            "{}: {category:?} {row:?}",
            command.name
        );
        assert!(
            category.top() >= row.top() && category.bottom() <= row.bottom(),
            "{}: {category:?} {row:?}",
            command.name
        );
    }
}

#[gpui::test]
async fn the_drawer_scrolls_to_keep_the_highlighted_row_in_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let names: Vec<String> = (0..40).map(|number| format!("macro{number:02}")).collect();
    let macros: Vec<_> = names.iter().map(|name| (&**name, "Hello")).collect();
    let (view, mut visual, _id) = open_chat_with_macros(cx, "http://127.0.0.1:9/v1", &macros);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "macro ");
    settle_stored_work(&mut visual);
    let last = names.last().expect("macros are stored");
    let drawer = bounds_of(&mut visual, DRAWER_SELECTOR);
    assert!(
        rendered(&mut visual, leak(drawer_row_selector(last)))
            .is_none_or(|row| row.bottom() > drawer.bottom()),
        "the last row starts out of view"
    );

    visual.simulate_keystrokes("up");
    visual.run_until_parked();

    let row = bounds_of(&mut visual, leak(drawer_row_selector(last)));
    assert!(
        row.top() >= drawer.top() && row.bottom() <= drawer.bottom(),
        "{row:?} {drawer:?}"
    );
}

#[gpui::test]
async fn the_drawer_highlights_the_current_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");
    let accent = visual.update(|_, cx| Theme::global(cx).accent);

    for (keys, current) in [
        (None, "/retry"),
        (Some("down"), "/continue"),
        (Some("up"), "/retry"),
    ] {
        if let Some(keys) = keys {
            visual.simulate_keystrokes(keys);
            visual.run_until_parked();
        }
        for name in ["/retry", "/continue"] {
            let row = bounds_of(&mut visual, leak(drawer_row_selector(name)));
            assert_eq!(
                painted_over(&mut visual, row, accent),
                name == current,
                "{name} while {current} is current"
            );
        }
    }
}

#[gpui::test]
async fn the_drawer_stays_inside_the_chat_in_the_smallest_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    open_drawer_with_keys(&view, &mut visual);
    visual.run_until_parked();

    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let drawer = bounds_of(&mut visual, DRAWER_SELECTOR);
    assert!(drawer.top() >= chat.top(), "{drawer:?} {chat:?}");
    assert_docked_on_the_card(&mut visual, DRAWER_SELECTOR);

    for command in solo_commands() {
        replace_composer_text(&mut visual, command.name);

        let row = bounds_of(&mut visual, leak(drawer_row_selector(command.name)));
        let category = bounds_of(&mut visual, leak(drawer_category_selector(command.name)));
        assert!(
            category.right() <= row.right(),
            "{}: {category:?} {row:?}",
            command.name
        );
    }
}

/// The sampling preset the chat with the unreadable persona can be switched to.
const PRECISE_PRESET: &str = "Precise";

/// Opens a chat whose persona can no longer be read, which docks the banner about its roles, with
/// the preset [`PRECISE_PRESET`] stored. Returns the ids of that chat and of one without the
/// problem.
fn open_chat_with_unreadable_persona(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext, String, String) {
    let (startup, first) = startup_with_chosen_roles(&[], Some(ADA_NAME), Some(CHARLES_NAME));
    store_preset(&stored_database(), PRECISE_PRESET, 0.3);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    new_blank_chat(&mut visual);
    let second = open_id(&view, &visual).expect("the new chat is open");
    corrupt_stored_persona(CHARLES_NAME);
    click_row(&mut visual, &first);
    (view, visual, first, second)
}

#[gpui::test]
async fn the_banner_is_a_neutral_card_resting_on_the_composer_card(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _first, _second) = open_chat_with_unreadable_persona(cx);

    assert_docked_on_the_card(&mut visual, DOCKED_BANNER_SELECTOR);
    let banner = bounds_of(&mut visual, DOCKED_BANNER_SELECTOR);
    let fill = visual.update(|_, cx| Theme::global(cx).foreground.alpha(0.08));
    assert!(painted_over(&mut visual, banner, fill), "{banner:?}");
    let dismiss = bounds_of(&mut visual, BANNER_DISMISS_SELECTOR);
    let review = bounds_of(&mut visual, REVIEW_SESSION_ROLES_SELECTOR);
    assert!(dismiss.bottom() <= review.top(), "{dismiss:?} {review:?}");
    assert!(dismiss.left() > review.right(), "{dismiss:?} {review:?}");
}

#[gpui::test]
async fn a_banner_leaves_send_in_the_smallest_window_and_an_error_stays_in_the_chat(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _first, _second) = open_chat_with_unreadable_persona(cx);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    draw_again(&mut visual);
    let banner = bounds_of(&mut visual, DOCKED_BANNER_SELECTOR);
    let send = bounds_of(&mut visual, SEND_SELECTOR);
    assert!(send.bottom() <= px(MIN_WINDOW_HEIGHT), "{send:?}");

    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    chat.update(&mut visual, |chat, cx| {
        chat.show_error("The fork could not be stored.".to_owned(), cx);
    });
    draw_again(&mut visual);

    let error = bounds_of(&mut visual, CHAT_ERROR_SELECTOR);
    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    assert!(error.top() >= chat.top(), "{error:?} {chat:?}");
    assert_eq!(bounds_of(&mut visual, DOCKED_BANNER_SELECTOR), banner);
    assert_eq!(bounds_of(&mut visual, SEND_SELECTOR), send);
}

#[gpui::test]
async fn review_roles_opens_the_library_because_a_chat_keeps_its_roles(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _first, _second) = open_chat_with_unreadable_persona(cx);
    allow_library_reads(&visual);

    click(&mut visual, REVIEW_SESSION_ROLES_SELECTOR);

    assert!(!library_closed(&view, &visual));
    assert_eq!(open_menu(&view, &visual), None);
}

#[gpui::test]
async fn a_closed_banner_stays_closed_until_the_chat_is_opened_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, second) = open_chat_with_unreadable_persona(cx);

    click(&mut visual, BANNER_DISMISS_SELECTOR);

    assert_eq!(rendered(&mut visual, DOCKED_BANNER_SELECTOR), None);
    assert!(composer_focused(&view, &mut visual));
    click_row(&mut visual, &first);
    assert_eq!(
        rendered(&mut visual, DOCKED_BANNER_SELECTOR),
        None,
        "the chat is already open"
    );

    click_row(&mut visual, &second);
    click_row(&mut visual, &first);

    assert!(rendered(&mut visual, DOCKED_BANNER_SELECTOR).is_some());
}

#[gpui::test]
async fn a_closed_banner_returns_when_the_problem_changes_inside_the_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _second) = open_chat_with_unreadable_persona(cx);
    click(&mut visual, BANNER_DISMISS_SELECTOR);

    let precise = stored_database()
        .list_sampling_presets()
        .expect("presets are listed")
        .into_iter()
        .find(|preset| preset.name == PRECISE_PRESET)
        .expect("the preset is stored")
        .id;

    // Choosing a sampling preset reads the session again.
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option(precise).to_owned(),
    );
    assert_eq!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(linked_preset(&first), precise);
    assert_eq!(
        rendered(&mut visual, DOCKED_BANNER_SELECTOR),
        None,
        "the problem is the one that was closed"
    );

    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute(
            "UPDATE personas SET persona = CAST(x'41ff' AS TEXT) WHERE id = ?1",
            [persona_id(CHARLES_NAME).to_string()],
        )
        .expect("the persona is corrupted differently");
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option(DEFAULT_SAMPLING_PRESET_ID).to_owned(),
    );

    assert_eq!(open_id(&view, &visual), Some(first));
    assert!(rendered(&mut visual, DOCKED_BANNER_SELECTOR).is_some());
}

#[gpui::test]
async fn the_open_drawer_covers_the_banner_that_stays_in_the_flow(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _first, _second) = open_chat_with_unreadable_persona(cx);
    let banner = bounds_of(&mut visual, DOCKED_BANNER_SELECTOR);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);

    open_drawer_with_keys(&view, &mut visual);

    assert_eq!(bounds_of(&mut visual, DOCKED_BANNER_SELECTOR), banner);
    assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
    assert_docked_on_the_card(&mut visual, DRAWER_SELECTOR);
    let drawer = bounds_of(&mut visual, DRAWER_SELECTOR);
    assert!(drawer.top() <= banner.top(), "{drawer:?} {banner:?}");

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert_eq!(bounds_of(&mut visual, DOCKED_BANNER_SELECTOR), banner);
    assert_docked_on_the_card(&mut visual, DOCKED_BANNER_SELECTOR);
}

#[gpui::test]
async fn moving_the_focus_elsewhere_closes_the_drawer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    // GPUI reports focus changes only for the active window.
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();
    open_drawer_with_keys(&view, &mut visual);

    visual.deactivate_window();
    visual.run_until_parked();
    assert!(drawer_open(&view, &visual), "switching windows keeps it");
    visual.update(|window, _| window.activate_window());
    visual.run_until_parked();

    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.run_until_parked();

    assert!(!drawer_open(&view, &visual));
    assert!(
        !composer_focused(&view, &mut visual),
        "the focus stays where it went"
    );
}

#[gpui::test]
async fn switching_windows_leaves_the_highlight(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    activate_window(&mut visual);
    paste_into_composer(&mut visual, "/c");
    press(&mut visual, "down");
    assert_eq!(highlighted_command(&view, &visual), Some("/clear"));

    visual.deactivate_window();
    visual.run_until_parked();
    activate_window(&mut visual);

    assert_eq!(highlighted_command(&view, &visual), Some("/clear"));
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(stored_sessions().len(), 2);
}

#[gpui::test]
async fn a_slash_in_an_empty_composer_opens_the_drawer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    type_message(&mut visual, "/");

    assert!(drawer_open(&view, &visual));
    assert!(rendered(&mut visual, DRAWER_SELECTOR).is_some());
    assert_eq!(
        composer_text(&view, &visual),
        "/",
        "the slash stays in the composer"
    );
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(drawer_commands(&view, &visual).len(), solo_commands().len());

    type_into_focus(&mut visual, "ret");
    assert_eq!(drawer_commands(&view, &visual).first(), Some(&"/retry"));
    assert_eq!(composer_text(&view, &visual), "/ret");

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(!drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), "/ret");

    visual.simulate_keystrokes("backspace");
    visual.run_until_parked();
    assert!(drawer_open(&view, &visual), "the next edit opens it again");
}

#[gpui::test]
async fn a_slash_typed_into_a_draft_does_not_open_the_drawer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    type_message(&mut visual, "and/or /");

    assert!(!drawer_open(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "and/or /");
}

#[gpui::test]
async fn typing_two_slashes_sends_a_message_that_starts_with_one(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    type_message(&mut visual, "//");
    assert!(!drawer_open(&view, &visual));
    assert_eq!(rendered(&mut visual, DRAWER_SELECTOR), None);
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), "//");

    type_into_focus(&mut visual, "hello");
    assert_eq!(
        composer_text(&view, &visual),
        "//hello",
        "the caret is after the slashes"
    );
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(stored_messages(&id)[0], (Role::User, "/hello".to_owned()));
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("/hello"), "{prompts:?}");
    assert!(!prompts[0].contains("//hello"), "{prompts:?}");
}

#[gpui::test]
async fn a_slash_after_the_shortcut_starts_a_message_that_begins_with_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);

    type_into_focus(&mut visual, "/");

    assert!(!drawer_open(&view, &visual));
    assert_eq!(composer_text(&view, &visual), "//");
}

fn macro_list(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    drawer_macros(view, visual)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

#[gpui::test]
async fn after_macro_the_drawer_lists_the_macros_by_name_with_their_first_lines(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat_with_macros(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            ("summary", "Sum {{}}"),
            ("Greet", "Hello {{1}}\nsecond line"),
            ("grumble", "Ugh"),
        ],
    );
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/macro");
    assert!(
        drawer_macros(&view, &visual).is_empty(),
        "the command list is shown until the space"
    );
    type_into_focus(&mut visual, " ");

    assert!(drawer_open(&view, &visual));
    assert!(drawer_commands(&view, &visual).is_empty());
    assert_eq!(
        drawer_macros(&view, &visual),
        [
            ("Greet".to_owned(), "Hello {{1}}".to_owned()),
            ("grumble".to_owned(), "Ugh".to_owned()),
            ("summary".to_owned(), "Sum {{}}".to_owned()),
        ]
    );
    assert!(rendered(&mut visual, DRAWER_SELECTOR).is_some());
    for name in ["Greet", "grumble", "summary"] {
        assert!(
            rendered(&mut visual, leak(drawer_row_selector(name))).is_some(),
            "{name}"
        );
    }
    assert_eq!(
        rendered(&mut visual, leak(drawer_row_selector(NEW_MACRO_LABEL))),
        None
    );

    type_into_focus(&mut visual, "GR");
    assert_eq!(macro_list(&view, &visual), ["Greet", "grumble"]);
    type_into_focus(&mut visual, "u");
    assert_eq!(macro_list(&view, &visual), ["grumble"]);
    type_into_focus(&mut visual, "x");
    assert!(!drawer_open(&view, &visual), "nothing matches");
    visual.simulate_keystrokes("backspace");
    assert_eq!(macro_list(&view, &visual), ["grumble"]);

    type_into_focus(&mut visual, "mble ");
    assert!(!drawer_open(&view, &visual), "whitespace ends the name");
}

#[gpui::test]
async fn the_short_command_name_lists_the_macros_too(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat_with_macros(
        cx,
        "http://127.0.0.1:9/v1",
        &[("greet", "Hello"), ("other", "Other")],
    );
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/m g");

    assert_eq!(macro_list(&view, &visual), ["greet"]);
}

/// Why the drawer says the Macros could not be listed, while it does.
fn drawer_macro_failure(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| {
        let listed = chat.drawer()?.listed.as_ref();
        listed.err().map(ToString::to_string)
    })
}

/// Presses `key` without running the executors, so no read can answer before the next assertion.
fn press_before_any_read_answers(visual: &mut VisualTestContext, key: &'static str) {
    visual.update(|window, cx| {
        window.dispatch_keystroke(Keystroke::parse(key).expect("the key parses"), cx);
    });
}

#[gpui::test]
async fn before_the_macros_are_read_the_drawer_says_so_and_then_lists_them(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let (opened, _) = set_up_passkey(&dir, passkey("drawer")).expect("the database is created");
    insert_macro(&opened.database, "greet", "Hello");
    drop(opened);
    let startup = launch::acquire(&Target::explicit(&dir));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_input("drawer");
    press_before_any_read_answers(&mut visual, "enter");
    // The tick that shows the chat asks for the Macros, and only a later one can bring them.
    while !view.read_with(&visual, |view, _| matches!(view.screen(), Screen::Main)) {
        if !visual.executor().tick() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    visual.write_to_clipboard(ClipboardItem::new_string("/macro ".to_owned()));
    press_before_any_read_answers(&mut visual, PASTE_KEYS);

    assert_eq!(
        drawer_macro_failure(&view, &visual).as_deref(),
        Some("The macros are still being read.")
    );
    settle_stored_work(&mut visual);
    assert_eq!(macro_list(&view, &visual), ["greet"]);
}

#[gpui::test]
async fn a_failed_macro_list_stays_in_the_drawer_while_the_name_is_typed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = startup_after(|_| ());
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch("ALTER TABLE macros RENAME TO macros_gone")
        .expect("the macros can no longer be listed");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    focus_composer(&mut visual);
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);

    type_into_focus(&mut visual, "/macro ");
    let failure = drawer_macro_failure(&view, &visual).expect("the drawer says why");
    type_into_focus(&mut visual, "gr");

    assert_eq!(drawer_macro_failure(&view, &visual), Some(failure));
    assert!(rendered(&mut visual, DRAWER_FAILURE_SELECTOR).is_some());
    assert_docked_on_the_card(&mut visual, DRAWER_SELECTOR);
    assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), card);
    assert_eq!(chat_note(&view, &visual), None);
    replace_composer_text(&mut visual, "hello");
    assert_eq!(drawer_macro_failure(&view, &visual), None);
    assert!(rendered(&mut visual, DRAWER_FAILURE_SELECTOR).is_none());
}

#[gpui::test]
async fn enter_right_after_a_partial_macro_name_fills_it_at_once(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_with_macros(
        cx,
        "http://127.0.0.1:9/v1",
        &[("name", "Hello {{1}}"), ("other", "Other")],
    );
    focus_composer(&mut visual);
    visual.write_to_clipboard(ClipboardItem::new_string("/macro na".to_owned()));
    for key in [PASTE_KEYS, "enter"] {
        press_before_any_read_answers(&mut visual, key);
    }

    assert_eq!(composer_text(&view, &visual), "/macro name ");
    assert_eq!(chat_note(&view, &visual), None);
    assert!(stored_messages(&id).is_empty());
}

#[gpui::test]
async fn escape_puts_back_what_was_typed_before_the_drawer_filled_anything(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) =
        open_chat_with_macros(cx, "http://127.0.0.1:9/v1", &[("greet", "Hello")]);

    for (typed, keys, filled, left) in [
        ("/re", "tab", "/retry", "/re"),
        ("/c", "down tab tab", "/clear", "/c"),
        ("/mac", "enter", "/macro ", "/mac"),
        ("/mac", "tab enter", "/macro ", "/mac"),
        ("/mac", "enter g", "/macro g", "/macro g"),
        ("/macro", "escape enter", "/macro ", "/macro"),
    ] {
        replace_composer_text(&mut visual, typed);
        for key in keys.split(' ') {
            match key {
                "enter" => press_enter(&mut visual),
                key => press(&mut visual, key),
            }
        }
        assert_eq!(composer_text(&view, &visual), filled, "{typed} {keys}");
        assert!(drawer_open(&view, &visual), "{typed} {keys}");

        press(&mut visual, "escape");

        assert!(!drawer_open(&view, &visual), "{typed} {keys}");
        assert_eq!(composer_text(&view, &visual), left, "{typed} {keys}");
        assert!(composer_focused(&view, &mut visual));
    }
}

/// The Macros the drawer lists once `/macro ` is typed into the emptied composer.
fn next_drawer(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Vec<String> {
    select_all_and_clear(visual);
    type_into_focus(visual, "/macro ");
    macro_list(view, visual)
}

#[gpui::test]
async fn the_next_drawer_lists_what_the_library_saved_deleted_and_imported(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) =
        open_chat_with_macros(cx, "http://127.0.0.1:9/v1", &[("first", "One")]);
    allow_library_reads(&visual);
    assert_eq!(next_drawer(&view, &mut visual), ["first"]);
    click(&mut visual, LIBRARY_BUTTON_SELECTOR);
    click(&mut visual, leak(rail_selector(Kind::Macro)));

    click(&mut visual, LIBRARY_NEW_SELECTOR);
    type_into_focus(&mut visual, "second");
    click(&mut visual, "macro-editor-template");
    type_into_focus(&mut visual, "Two");
    press(&mut visual, SAVE_DRAFT_KEYS);
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    assert_eq!(next_drawer(&view, &mut visual), ["first", "second"]);

    click(&mut visual, LIBRARY_BUTTON_SELECTOR);
    click(&mut visual, leak(rail_selector(Kind::Macro)));
    click(&mut visual, "library-macro-row-first");
    press(&mut visual, "delete");
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    assert_eq!(next_drawer(&view, &mut visual), ["second"]);

    let third = r#"{"kind": "macro", "name": "third", "template": "Three"}"#;
    let (_files, paths) = files_to_import(&[("third.json", third)]);
    let over = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, over, &paths);
    import_rows(&view, &mut visual);
    commit_import(&view, &mut visual);
    press(&mut visual, "escape");
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    assert_eq!(next_drawer(&view, &mut visual), ["second", "third"]);
}

#[gpui::test]
async fn tab_or_enter_on_a_macro_fills_its_name_for_arguments_and_closes_the_drawer(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_with_macros(
        cx,
        "http://127.0.0.1:9/v1",
        &[("Greet", "Hello {{1}}"), ("grumble", "Ugh")],
    );
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/macro gr");
    press(&mut visual, "tab");
    assert_eq!(composer_text(&view, &visual), "/macro Greet ");
    assert!(!drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    type_into_focus(&mut visual, "Ada");
    assert_eq!(composer_text(&view, &visual), "/macro Greet Ada");

    replace_composer_text(&mut visual, "/m GR");
    press(&mut visual, "down");
    assert_eq!(macro_list(&view, &visual), ["Greet", "grumble"]);
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(composer_text(&view, &visual), "/macro grumble ");
    assert!(!drawer_open(&view, &visual));
    assert!(stored_messages(&id).is_empty(), "Enter only fills");
}

#[gpui::test]
async fn clicking_a_macro_row_fills_its_name(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) =
        open_chat_with_macros(cx, "http://127.0.0.1:9/v1", &[("greet", "Hello")]);
    focus_composer(&mut visual);
    type_into_focus(&mut visual, "/macro ");

    click(&mut visual, leak(drawer_row_selector("greet")));

    assert_eq!(composer_text(&view, &visual), "/macro greet ");
    assert!(!drawer_open(&view, &visual));
}

#[gpui::test]
async fn running_bare_macro_fills_it_and_shows_the_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) =
        open_chat_with_macros(cx, "http://127.0.0.1:9/v1", &[("greet", "Hello")]);

    for typed in ["/macro", "/m", "/macro  "] {
        replace_composer_text(&mut visual, "");
        submit(&mut visual, typed);
        assert_eq!(composer_text(&view, &visual), "/macro ", "{typed:?}");
        assert_eq!(macro_list(&view, &visual), ["greet"], "{typed:?}");
        assert_eq!(chat_note(&view, &visual), None);
    }

    replace_composer_text(&mut visual, "");
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "mac");
    press_enter(&mut visual);
    assert_eq!(composer_text(&view, &visual), "/macro ", "one Enter fills");
    assert_eq!(macro_list(&view, &visual), ["greet"]);

    replace_composer_text(&mut visual, "");
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "mac");
    click(&mut visual, leak(drawer_row_selector("/macro")));
    assert_eq!(composer_text(&view, &visual), "/macro ");
    assert_eq!(macro_list(&view, &visual), ["greet"]);
}

#[gpui::test]
async fn without_macros_the_list_offers_new_macro_which_returns_to_the_composer(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);
    // Focus events, which open the drawer again, reach only an active window.
    activate_window(&mut visual);
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/macro ");
    settle_stored_work(&mut visual);
    assert!(drawer_open(&view, &visual));
    assert!(drawer_macros(&view, &visual).is_empty());
    assert!(rendered(&mut visual, leak(drawer_row_selector(NEW_MACRO_LABEL))).is_some());

    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert!(
        rendered(&mut visual, "macro-editor").is_some(),
        "a new draft"
    );
    assert!(!drawer_open(&view, &visual));
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    assert!(!dialog_open(&mut visual));
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), "/macro ");
    assert!(
        rendered(&mut visual, leak(drawer_row_selector(NEW_MACRO_LABEL))).is_some(),
        "the list is shown again"
    );

    press(&mut visual, "tab");
    click(&mut visual, EDITOR_NAME_SELECTOR);
    type_into_focus(&mut visual, "welcome");
    click(&mut visual, "macro-editor-template");
    type_into_focus(&mut visual, "Welcome {{}}!");
    press(&mut visual, SAVE_DRAFT_KEYS);

    assert!(library_closed(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), "/macro ");
    assert_eq!(
        drawer_macros(&view, &visual),
        [("welcome".to_owned(), "Welcome {{}}!".to_owned())],
        "the list is read again after the Library"
    );
    assert_eq!(
        rendered(&mut visual, leak(drawer_row_selector(NEW_MACRO_LABEL))),
        None
    );
}

#[gpui::test]
async fn clicking_new_macro_opens_the_library_at_a_new_draft(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);
    focus_composer(&mut visual);
    type_into_focus(&mut visual, "/m ");
    settle_stored_work(&mut visual);

    click(&mut visual, leak(drawer_row_selector(NEW_MACRO_LABEL)));

    assert!(rendered(&mut visual, "macro-editor").is_some());
    assert!(!library_closed(&view, &visual));
}

#[gpui::test]
async fn enter_on_a_macro_typed_in_full_runs_it_and_tab_fills_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["ok"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_with_macros(
        cx,
        &format!("{}/v1", server.uri()),
        &[("Summary", "Summarise the chat")],
    );
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/macro SUMMARY");
    assert_eq!(macro_list(&view, &visual), ["Summary"]);
    press(&mut visual, "tab");
    assert_eq!(composer_text(&view, &visual), "/macro Summary ");
    assert!(stored_messages(&id).is_empty());

    replace_composer_text(&mut visual, "");
    type_into_focus(&mut visual, "/m SUMMARY");
    assert_eq!(macro_list(&view, &visual), ["Summary"]);
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert!(stored_messages(&id).contains(&(Role::User, "Summarise the chat".to_owned())));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn each_drawer_row_is_announced_with_its_description_and_which_one_enter_takes(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    type_message(&mut visual, "/c");

    let continue_row = "/continue, Continue the last assistant response".to_owned();
    let clear_row = "/clear, Start a new, empty session".to_owned();
    assert_eq!(
        drawer_options(&view, &visual)[..2],
        [(continue_row.clone(), true), (clear_row.clone(), false)]
    );
    press(&mut visual, "down");
    assert_eq!(
        drawer_options(&view, &visual)[..2],
        [(continue_row, false), (clear_row, true)]
    );
}
