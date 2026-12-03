//! The command drawer and the banner docked on the composer card.

use adamantine_core::commands::COMMANDS;
use adamantine_core::session::Role;
use adamantine_gui::app_view::{AppView, OPEN_COMMAND_DRAWER_KEYS};
use adamantine_gui::chat_view::{
    BANNER_DISMISS_SELECTOR, COMMAND_DRAWER_HEADING_SELECTOR, COMMAND_DRAWER_SELECTOR,
    COMPOSER_CARD_SELECTOR, COMPOSER_SELECTOR, DOCKED_BANNER_SELECTOR, MACRO_LIST_FAILURE_SELECTOR,
    NEW_MACRO_ROW_SELECTOR, REVIEW_SESSION_ROLES_SELECTOR, WRITING_STATUS_SELECTOR,
    drawer_category_selector, drawer_macro_row_selector, drawer_row_selector,
};
use adamantine_gui::composer_chips::{CHARACTER_CHIP_SELECTOR, ChipKind, PERSONA_CHIP_SELECTOR};
use adamantine_gui::keyboard::{PANE_FOCUS_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::LIBRARY_SELECTOR;
use adamantine_gui::panes::{CHAT_SELECTOR, SIDEBAR_SELECTOR};
use adamantine_gui::settings_modal::SETTINGS_SELECTOR;
use adamantine_gui::sidebar::LIBRARY_BUTTON_SELECTOR;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{
    Background, Bounds, ClipboardItem, Entity, Hsla, InputEvent as _, KeyDownEvent, Keystroke,
    Modifiers, Pixels, TestAppContext, VisualTestContext, px, size,
};
use gpui_component::Theme;
use tokio::runtime::Runtime;

use crate::support::*;

/// Replaces the whole of the focused composer's text with `text`, as selecting it and typing does.
fn replace_composer_text(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_keystrokes("ctrl-a backspace");
    type_into_focus(visual, text);
}

/// Opens the drawer on the empty composer, types `query` after its slash, and presses Enter until
/// the command has run: once to take the highlighted name into the composer, once to run it.
fn run_from_drawer(view: &Entity<AppView>, visual: &mut VisualTestContext, query: &str) {
    open_drawer_with_keys(view, visual);
    type_into_focus(visual, query);
    press_enter(visual);
    visual.run_until_parked();
    if composer_text(view, visual).starts_with('/') {
        press_enter(visual);
        visual.run_until_parked();
    }
    assert!(!drawer_open(view, visual), "running closes the drawer");
    assert_eq!(rendered(visual, COMMAND_DRAWER_SELECTOR), None);
}

const DRAFT: &str = "a half-written reply";

#[gpui::test]
async fn the_drawer_opens_on_top_of_the_composer_and_lists_every_command(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    assert!(!drawer_open(&view, &visual));
    assert_eq!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR), None);

    open_drawer_with_keys(&view, &mut visual);

    assert!(!dialog_open(&mut visual), "the drawer is not a dialog");
    let drawer = rendered(&mut visual, COMMAND_DRAWER_SELECTOR).expect("the drawer renders");
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).expect("the composer renders");
    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    assert!(drawer.bottom() <= composer.top(), "{drawer:?} {composer:?}");
    assert!(drawer.left() >= chat.left() && drawer.right() <= chat.right());
    assert_eq!(drawer_commands(&view, &visual).len(), COMMANDS.len());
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
        type_into_focus(&mut visual, "lib");
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(!drawer_open(&view, &visual), "{pane}");
        open_drawer_with_keys(&view, &mut visual);
        assert_eq!(composer_text(&view, &visual), "/lib", "{pane}");
        assert_eq!(drawer_commands(&view, &visual).first(), Some(&"/library"));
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

    for command in ["library", "config"] {
        run_from_drawer(&view, &mut visual, command);
        assert!(dialog_open(&mut visual), "{command} opens a modal");

        assert_drawer_stays_closed(&view, &mut visual);

        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        assert!(!dialog_open(&mut visual), "{command} is closed again");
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
    run_from_drawer(&view, &mut visual, "passkey");
    assert!(view.read_with(&visual, |view, _| view.passkey_dialog().is_some()));

    assert_drawer_stays_closed(&view, &mut visual);
}

#[gpui::test]
async fn the_drawer_filters_by_name_alias_and_description(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);

    for (text, expected, matched_through) in [
        ("/qui", "/quit", "a name"),
        ("/lorebook", "/worldbook", "an alias"),
        ("/exit", "/quit", "an alias"),
        ("/system", "/prompt", "an alias"),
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

    run_from_drawer(&view, &mut visual, "chat");

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("/chat is not available yet")
    );
    assert_eq!(composer_text(&view, &visual), "");
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn arrow_keys_move_the_highlight_and_enter_takes_it_then_runs_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");
    assert_eq!(
        drawer_commands(&view, &visual)[..3],
        ["/retry", "/regex", "/report"]
    );

    visual.simulate_keystrokes("down");
    visual.run_until_parked();
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(composer_text(&view, &visual), "/regex");
    assert_eq!(
        chat_note(&view, &visual),
        None,
        "the first Enter only takes it"
    );
    press_enter(&mut visual);
    settle_stored_work(&mut visual);

    assert!(!library_closed(&view, &visual), "/regex opens the Library");
    assert_eq!(chat_note(&view, &visual), None);
    assert!(!drawer_open(&view, &visual));
}

#[gpui::test]
async fn clicking_a_drawer_row_runs_its_command(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);
    type_into_focus(&mut visual, "re");

    click(&mut visual, leak(drawer_row_selector("/report")));

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("/report is not available yet")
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
    type_into_focus(&mut visual, "new");

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert!(!drawer_open(&view, &visual));
    assert_eq!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR), None);
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(
        composer_text(&view, &visual),
        "/new",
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
async fn the_drawer_rests_on_the_composer_card_under_the_status_line_too(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["A partial reply"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &stream.api_url, &[]);

    open_drawer_with_keys(&view, &mut visual);
    assert_docked_on_the_card(&mut visual, COMMAND_DRAWER_SELECTOR);
    replace_composer_text(&mut visual, "Tell a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "A partial reply");
    open_drawer_with_keys(&view, &mut visual);

    assert_docked_on_the_card(&mut visual, COMMAND_DRAWER_SELECTOR);
    let status = bounds_of(&mut visual, WRITING_STATUS_SELECTOR);
    let drawer = bounds_of(&mut visual, COMMAND_DRAWER_SELECTOR);
    assert!(status.bottom() <= drawer.top(), "{status:?} {drawer:?}");
    visual.simulate_keystrokes("escape");
    visual.simulate_keystrokes("escape");
    wait_for_idle_chat(&view, &mut visual);
}

/// The height of a category's badge: the 11 px text's line and 1 px of padding over and under it.
const CATEGORY_BADGE_HEIGHT: Pixels = px(17.);

#[gpui::test]
async fn every_drawer_row_ends_in_its_category(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);

    let heading = bounds_of(&mut visual, COMMAND_DRAWER_HEADING_SELECTOR);
    let first = leak(drawer_row_selector(drawer_commands(&view, &visual)[0]));
    assert!(heading.bottom() <= bounds_of(&mut visual, first).top());

    for command in COMMANDS {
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
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_drawer_with_keys(&view, &mut visual);
    let last = *drawer_commands(&view, &visual)
        .last()
        .expect("the drawer lists commands");
    let drawer = bounds_of(&mut visual, COMMAND_DRAWER_SELECTOR);
    assert!(
        bounds_of(&mut visual, leak(drawer_row_selector(last))).bottom() > drawer.bottom(),
        "the last row starts out of view"
    );

    visual.simulate_keystrokes("up");
    visual.run_until_parked();

    assert_eq!(highlighted_command(&view, &visual), Some(last));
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
        (Some("down"), "/regex"),
        (Some("down"), "/report"),
        (Some("up"), "/regex"),
    ] {
        if let Some(keys) = keys {
            visual.simulate_keystrokes(keys);
            visual.run_until_parked();
        }
        for name in ["/retry", "/regex", "/report"] {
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
    let drawer = bounds_of(&mut visual, COMMAND_DRAWER_SELECTOR);
    assert!(drawer.top() >= chat.top(), "{drawer:?} {chat:?}");
    assert_docked_on_the_card(&mut visual, COMMAND_DRAWER_SELECTOR);

    for command in COMMANDS {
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

/// Opens a chat whose persona can no longer be read, which docks the banner about its roles.
/// Returns the ids of that chat and of one without the problem.
fn open_chat_with_unreadable_persona(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext, String, String) {
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some(ADA_NAME)),
    );
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option(Some(CHARLES_NAME)),
    );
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

    // Choosing a character reads the session again.
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some(BOB_NAME)),
    );
    assert_eq!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(
        chosen_roles(&view, &visual).and_then(|chosen| chosen.character.id),
        Some(character_id(BOB_NAME))
    );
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
        CHARACTER_CHIP_SELECTOR,
        character_option(Some(ADA_NAME)),
    );

    assert_eq!(open_id(&view, &visual), Some(first));
    assert!(rendered(&mut visual, DOCKED_BANNER_SELECTOR).is_some());
}

#[gpui::test]
async fn the_open_drawer_takes_the_banners_place_on_the_card(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _first, _second) = open_chat_with_unreadable_persona(cx);

    open_drawer_with_keys(&view, &mut visual);

    assert_eq!(rendered(&mut visual, DOCKED_BANNER_SELECTOR), None);
    assert_docked_on_the_card(&mut visual, COMMAND_DRAWER_SELECTOR);

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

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
async fn a_slash_in_an_empty_composer_opens_the_drawer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    type_message(&mut visual, "/");

    assert!(drawer_open(&view, &visual));
    assert!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR).is_some());
    assert_eq!(
        composer_text(&view, &visual),
        "/",
        "the slash stays in the composer"
    );
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(drawer_commands(&view, &visual).len(), COMMANDS.len());

    type_into_focus(&mut visual, "lib");
    assert_eq!(drawer_commands(&view, &visual).first(), Some(&"/library"));
    assert_eq!(composer_text(&view, &visual), "/lib");

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(!drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), "/lib");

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
    assert_eq!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR), None);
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

#[gpui::test]
async fn slash_sidebar_from_the_drawer_toggles_the_sidebar(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    run_from_drawer(&view, &mut visual, "sidebar");
    settle_config_writes(&mut visual);
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);
    assert!(saved_config().window.sidebar_collapsed);

    run_from_drawer(&view, &mut visual, "sidebar");
    settle_config_writes(&mut visual);
    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
    assert!(!saved_config().window.sidebar_collapsed);
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn slash_config_from_the_drawer_opens_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    run_from_drawer(&view, &mut visual, "settings");

    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn slash_library_from_the_drawer_opens_the_library(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);

    run_from_drawer(&view, &mut visual, "library");

    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn slash_prompt_from_the_drawer_opens_the_prompt_chip_menu(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    run_from_drawer(&view, &mut visual, "prompt");

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Prompt));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn slash_preset_from_the_drawer_opens_the_sampling_chip_menu(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    run_from_drawer(&view, &mut visual, "preset");

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    assert_eq!(composer_text(&view, &visual), "");

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));
}

#[gpui::test]
async fn slash_character_from_the_drawer_puts_the_focus_in_the_character_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    run_from_drawer(&view, &mut visual, "character");

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));
    type_into_focus(&mut visual, "bob");
    activate_focused(&mut visual);
    assert_eq!(stored_roles(&id).0.as_deref(), Some("Bob Builder"));
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn slash_composer_from_the_drawer_focuses_the_composer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);

    run_from_drawer(&view, &mut visual, "composer");

    assert!(composer_focused(&view, &mut visual));
    // Only closing the drawer would keep the focus too, but would leave the typed command.
    assert_eq!(composer_text(&view, &visual), "", "the command ran");
    assert_eq!(chat_note(&view, &visual), None);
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
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    store_macro("summary", "Sum {{}}");
    store_macro("Greet", "Hello {{1}}\nsecond line");
    store_macro("grumble", "Ugh");
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/macro");
    assert!(
        drawer_macros(&view, &visual).is_empty(),
        "the command list is shown until the space"
    );
    type_into_focus(&mut visual, " ");
    settle_stored_work(&mut visual);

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
    assert!(rendered(&mut visual, COMMAND_DRAWER_SELECTOR).is_some());
    for name in ["Greet", "grumble", "summary"] {
        assert!(
            rendered(&mut visual, leak(drawer_macro_row_selector(name))).is_some(),
            "{name}"
        );
    }
    assert_eq!(rendered(&mut visual, NEW_MACRO_ROW_SELECTOR), None);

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
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    store_macro("greet", "Hello");
    store_macro("other", "Other");
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/m g");
    settle_stored_work(&mut visual);

    assert_eq!(macro_list(&view, &visual), ["greet"]);
}

#[gpui::test]
async fn the_list_is_read_when_the_mode_is_entered_not_on_every_keystroke(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    store_macro("first", "One");
    focus_composer(&mut visual);
    type_into_focus(&mut visual, "/macro ");
    settle_stored_work(&mut visual);
    assert_eq!(macro_list(&view, &visual), ["first"]);

    store_macro("second", "Two");
    type_into_focus(&mut visual, "s");
    assert!(!drawer_open(&view, &visual), "the list read is reused");
    press(&mut visual, "backspace");
    assert_eq!(macro_list(&view, &visual), ["first"]);

    replace_composer_text(&mut visual, "");
    type_into_focus(&mut visual, "/macro ");
    settle_stored_work(&mut visual);
    assert_eq!(macro_list(&view, &visual), ["first", "second"]);
}

#[gpui::test]
async fn a_read_that_fails_after_the_composer_left_macro_mode_shows_no_note(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch("ALTER TABLE macros RENAME TO macros_gone")
        .expect("the macros can no longer be listed");
    focus_composer(&mut visual);
    visual.write_to_clipboard(ClipboardItem::new_string("/macro ".to_owned()));
    // Each update ends by handling the events it raised, so the first enters Macro mode and asks
    // for the list. Nothing pumps the foreground executor until both have run, so the read can
    // only answer after the second has left Macro mode.
    visual.update(|window, cx| {
        window.dispatch_keystroke(Keystroke::parse(PASTE_KEYS).expect("parses"), cx);
    });
    visual.update(|window, cx| {
        window.dispatch_keystroke(Keystroke::parse(SELECT_ALL_KEYS).expect("parses"), cx);
        window.dispatch_keystroke(Keystroke::parse("h").expect("parses"), cx);
    });
    settle_stored_work(&mut visual);

    assert_eq!(composer_text(&view, &visual), "h");
    assert!(!drawer_open(&view, &visual));
    assert_eq!(
        chat_note(&view, &visual),
        None,
        "the late failure is dropped"
    );

    replace_composer_text(&mut visual, "/macro ");
    settle_stored_work(&mut visual);
    assert!(
        drawer_macro_failure(&view, &visual).is_some(),
        "the same read fails in Macro mode"
    );
}

/// Why the drawer says the Macros could not be listed, while it does.
fn drawer_macro_failure(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| {
        chat.drawer_macro_failure().map(str::to_owned)
    })
}

#[gpui::test]
async fn a_failed_macro_list_stays_in_the_drawer_while_the_name_is_typed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch("ALTER TABLE macros RENAME TO macros_gone")
        .expect("the macros can no longer be listed");
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/macro ");
    settle_stored_work(&mut visual);
    let failure = drawer_macro_failure(&view, &visual).expect("the drawer says why");
    type_into_focus(&mut visual, "gr");
    settle_stored_work(&mut visual);

    assert_eq!(drawer_macro_failure(&view, &visual), Some(failure));
    assert!(rendered(&mut visual, MACRO_LIST_FAILURE_SELECTOR).is_some());
    assert_eq!(chat_note(&view, &visual), None);
    replace_composer_text(&mut visual, "hello");
    assert_eq!(drawer_macro_failure(&view, &visual), None);
    assert!(rendered(&mut visual, MACRO_LIST_FAILURE_SELECTOR).is_none());
}

#[gpui::test]
async fn enter_on_a_partial_name_while_the_list_is_read_fills_it_once_read(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    store_macro("Greet", "Hello {{1}}");
    focus_composer(&mut visual);
    visual.write_to_clipboard(ClipboardItem::new_string("/macro gr".to_owned()));
    // Each update ends by handling the events it raised, so the first enters Macro mode and asks
    // for the list. Nothing pumps the foreground executor until both have run, so the read can
    // only answer after Enter.
    visual.update(|window, cx| {
        window.dispatch_keystroke(Keystroke::parse(PASTE_KEYS).expect("parses"), cx);
    });
    visual.update(|window, cx| {
        let enter = KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers::none(),
                key: "enter".to_owned(),
                key_char: None,
            },
            is_held: false,
            prefer_character_input: false,
        };
        window.dispatch_event(enter.to_platform_input(), cx);
    });
    settle_stored_work(&mut visual);

    assert_eq!(composer_text(&view, &visual), "/macro Greet ");
    assert_eq!(chat_note(&view, &visual), None);
    assert!(stored_messages(&id).is_empty());
}

#[gpui::test]
async fn tab_or_enter_on_a_macro_fills_its_name_for_arguments_and_closes_the_drawer(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    store_macro("Greet", "Hello {{1}}");
    store_macro("grumble", "Ugh");
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/macro gr");
    settle_stored_work(&mut visual);
    press(&mut visual, "tab");
    assert_eq!(composer_text(&view, &visual), "/macro Greet ");
    assert!(!drawer_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    type_into_focus(&mut visual, "Ada");
    assert_eq!(composer_text(&view, &visual), "/macro Greet Ada");

    replace_composer_text(&mut visual, "/m GR");
    settle_stored_work(&mut visual);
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
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    store_macro("greet", "Hello");
    focus_composer(&mut visual);
    type_into_focus(&mut visual, "/macro ");
    settle_stored_work(&mut visual);

    click(&mut visual, leak(drawer_macro_row_selector("greet")));

    assert_eq!(composer_text(&view, &visual), "/macro greet ");
    assert!(!drawer_open(&view, &visual));
}

#[gpui::test]
async fn running_bare_macro_fills_it_and_shows_the_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    store_macro("greet", "Hello");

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
    assert_eq!(composer_text(&view, &visual), "/macro", "Enter completes");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(composer_text(&view, &visual), "/macro ", "Enter runs");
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
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/macro ");
    settle_stored_work(&mut visual);
    assert!(drawer_open(&view, &visual));
    assert!(drawer_macros(&view, &visual).is_empty());
    assert!(rendered(&mut visual, NEW_MACRO_ROW_SELECTOR).is_some());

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
        rendered(&mut visual, NEW_MACRO_ROW_SELECTOR).is_some(),
        "the list is shown again"
    );

    press(&mut visual, "tab");
    click(&mut visual, "macro-editor-name");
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
    assert_eq!(rendered(&mut visual, NEW_MACRO_ROW_SELECTOR), None);
}

#[gpui::test]
async fn clicking_new_macro_opens_the_library_at_a_new_draft(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);
    focus_composer(&mut visual);
    type_into_focus(&mut visual, "/m ");
    settle_stored_work(&mut visual);

    click(&mut visual, NEW_MACRO_ROW_SELECTOR);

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
    let (view, mut visual, id) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    store_macro("Summary", "Summarise the chat");
    focus_composer(&mut visual);

    type_into_focus(&mut visual, "/macro SUMMARY");
    settle_stored_work(&mut visual);
    assert_eq!(
        macro_list(&view, &visual),
        ["Summary"],
        "the list has loaded"
    );
    press(&mut visual, "tab");
    assert_eq!(composer_text(&view, &visual), "/macro Summary ");
    assert!(stored_messages(&id).is_empty());

    replace_composer_text(&mut visual, "");
    type_into_focus(&mut visual, "/m SUMMARY");
    settle_stored_work(&mut visual);
    assert_eq!(
        macro_list(&view, &visual),
        ["Summary"],
        "the list has loaded"
    );
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    wait_for_idle_chat(&view, &mut visual);

    assert!(stored_messages(&id).contains(&(Role::User, "Summarise the chat".to_owned())));
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn the_library_closing_reads_the_macros_again_for_a_list_that_was_loaded(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    allow_library_reads(&visual);
    store_macro("first", "One");
    focus_composer(&mut visual);
    type_into_focus(&mut visual, "/macro ");
    settle_stored_work(&mut visual);
    assert_eq!(macro_list(&view, &visual), ["first"]);

    click(&mut visual, LIBRARY_BUTTON_SELECTOR);
    assert!(dialog_open(&mut visual));
    store_macro("second", "Two");
    press(&mut visual, "escape");
    settle_stored_work(&mut visual);

    assert!(library_closed(&view, &visual));
    assert_eq!(macro_list(&view, &visual), ["first", "second"]);
}
