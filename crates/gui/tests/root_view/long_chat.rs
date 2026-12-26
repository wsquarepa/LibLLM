//! A chat of more messages than fit in view: only those in view are drawn, and what depends on the
//! others goes on as if they were.

use adamantine_app::settings::SettingChange;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::regex_rules::Target as RuleTarget;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    ACTIVE_TICK_SELECTOR, ChatMessage, EDITOR_SELECTOR, MESSAGE_LIST_SELECTOR,
    PROMPT_GROUP_SELECTOR, attachment_chip_selector, body_selector, message_selector,
    prompt_tick_selector, raw_selector, raw_toggle_selector,
};
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, px,
};
use gpui_base::TextSelection;
use tokio::runtime::Runtime;

use crate::support::*;

const NO_SERVER: &str = "http://127.0.0.1:9/v1";
const MESSAGES: usize = 300;
const TEXT: &str = "Words";

/// Opens a chat of `count` short messages, the user's own and replies by turns.
fn open_messages(
    cx: &mut TestAppContext,
    api_url: &str,
    count: usize,
) -> (Entity<AppView>, VisualTestContext) {
    let messages: Vec<_> = [(Role::User, TEXT), (Role::Assistant, TEXT)]
        .into_iter()
        .cycle()
        .take(count)
        .collect();
    let (view, mut visual, _) = open_chat(cx, api_url, &messages);
    resize(&mut visual, WIDE);
    (view, visual)
}

fn row(visual: &mut VisualTestContext, index: usize) -> Option<Bounds<Pixels>> {
    rendered(visual, leak(message_selector(index)))
}

fn rows_drawn(visual: &mut VisualTestContext) -> Vec<usize> {
    (0..MESSAGES)
        .filter(|&index| row(visual, index).is_some())
        .collect()
}

#[gpui::test]
async fn only_the_messages_in_view_are_built(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_messages(cx, NO_SERVER, MESSAGES);

    let drawn = rows_drawn(&mut visual);

    assert_eq!(drawn.last(), Some(&(MESSAGES - 1)));
    assert!((2..20).contains(&drawn.len()), "{drawn:?}");
    let text = |index| chat_value(&view, &visual, |chat, cx| chat.rendered_text(index, cx));
    assert_eq!(text(0), None, "a text never in view is not parsed");
    assert!(text(MESSAGES - 1).is_some());
}

#[gpui::test]
async fn prompts_too_many_for_the_rail_share_ticks_that_say_so(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_messages(cx, NO_SERVER, MESSAGES);
    resize(&mut visual, (1600., 400.));
    draw_next_frame(&mut visual);

    let ticks: Vec<_> = (0..MESSAGES)
        .filter(|&index| rendered(&mut visual, leak(prompt_tick_selector(index))).is_some())
        .collect();
    assert!((2..MESSAGES / 4).contains(&ticks.len()), "{ticks:?}");
    let labels: Vec<_> = spoken(&mut visual, "Button")
        .into_iter()
        .filter(|(label, _)| label.starts_with("Jump to prompt "))
        .collect();
    assert_eq!(labels.len(), ticks.len());
    let count = ticks[1] / 2;
    let first = format!("Jump to prompt 1, the first of {count} here: {TEXT}");
    assert!(
        labels.iter().any(|(label, _)| *label == first),
        "{labels:?}"
    );

    let middle = ticks[ticks.len() / 2];
    hover(&mut visual, leak(prompt_tick_selector(middle)));
    draw_next_frame(&mut visual);
    assert!(rendered(&mut visual, PROMPT_GROUP_SELECTOR).is_some());
    click(&mut visual, leak(prompt_tick_selector(middle)));
    draw_next_frame(&mut visual);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let prompt = bounds_of(&mut visual, leak(message_selector(middle)));
    assert!((prompt.top() - list.top()).abs() < px(24.), "{prompt:?}");
}

#[gpui::test]
async fn a_selection_ends_once_a_message_in_it_is_out_of_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_messages(cx, NO_SERVER, MESSAGES);
    let selected = |visual: &mut VisualTestContext| visual.update(TextSelection::selected_text);
    wheel(&mut visual, 2000.);
    let (first, last) = (283, 285);
    let [from, to] = [first, last].map(|index| bounds_of(&mut visual, leak(body_selector(index))));

    let start = from.origin + gpui::point(px(25.), px(10.));
    visual.simulate_mouse_move(start, None, Modifiers::none());
    draw_again(&mut visual);
    visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    draw_again(&mut visual);
    visual.simulate_mouse_move(to.center(), MouseButton::Left, Modifiers::none());
    draw_again(&mut visual);
    visual.simulate_mouse_up(to.center(), MouseButton::Left, Modifiers::none());
    draw_again(&mut visual);
    assert_eq!(selected(&mut visual).split_whitespace().count(), 3);

    wheel(&mut visual, -400.);

    // The press gave the first of them the focus, so the list still draws it, but after the others.
    let [first, last] = [first, last].map(|index| row(&mut visual, index));
    assert!(first.expect("drawn").top() > last.expect("in view").top());
    assert_eq!(selected(&mut visual), "");
}

#[gpui::test]
async fn a_text_changed_out_of_view_is_right_when_it_comes_into_view(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_messages(cx, &mock_backend_url(&server), 40);
    let first = |visual: &mut VisualTestContext| {
        wheel(visual, 100_000.);
        assert!(row(visual, 0).is_some());
        let text = chat_value(&view, visual, |chat, cx| chat.rendered_text(0, cx));
        text.map(|text| text.trim_end().to_owned())
    };
    assert_eq!(first(&mut visual).as_deref(), Some(TEXT));
    wheel(&mut visual, -100_000.);
    assert_eq!(row(&mut visual, 0), None);

    // A turn reads the rules anew.
    store_rules(&[display_rule(TEXT, "Other words", RuleTarget::User)]);
    send(&mut visual, "Go on");
    wait_for_idle_chat(&view, &mut visual);
    settle_stored_work(&mut visual);

    assert_eq!(first(&mut visual).as_deref(), Some("Other words"));
}

#[gpui::test]
async fn an_editor_opened_out_of_view_is_shown_and_takes_the_typing(cx: &mut TestAppContext) {
    for (index, away) in [(3, -100_000.), (31, 100_000.)] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_messages(cx, NO_SERVER, 40);
        focus_message(&mut visual, index);
        wheel(&mut visual, away);
        let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
        assert!(
            row(&mut visual, index).is_none_or(|row| row.top() >= list.bottom() - px(2.)),
            "out of view"
        );

        keys(&mut visual, "e");
        draw_next_frame(&mut visual);

        let editor = bounds_of(&mut visual, EDITOR_SELECTOR);
        assert!(
            editor.top() >= list.top() && editor.bottom() <= list.bottom(),
            "{editor:?} {list:?}"
        );
        visual.simulate_input("!");
        keys(&mut visual, "ctrl-enter");
        settle_stored_work(&mut visual);
        draw_again(&mut visual);
        assert_eq!(shown_texts(&view, &visual)[index], format!("{TEXT}!"));
    }
}

#[gpui::test]
async fn a_message_says_its_place_among_all_of_them(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_messages(cx, NO_SERVER, MESSAGES);
    let drawn = rows_drawn(&mut visual);

    let mut places: Vec<_> = spoken_nodes(&mut visual, "Article")
        .iter()
        .map(|aria| {
            let number = |key: &str| aria[key].as_u64().map(|number| number as usize);
            (number("position_in_set"), number("size_of_set"))
        })
        .collect();
    places.sort_unstable();

    let expected: Vec<_> = drawn
        .iter()
        .map(|index| (Some(index + 1), Some(MESSAGES)))
        .collect();
    assert_eq!(places, expected);
}

fn is_following(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chat_value(view, visual, |chat, _| chat.is_following())
}

/// The rows of a chat of `count` that are in view, and where each starts.
fn rows_in_view(visual: &mut VisualTestContext, count: usize) -> Vec<(usize, Pixels)> {
    let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
    (0..count)
        .filter_map(|index| Some((index, row(visual, index)?)))
        .filter(|(_, row)| row.bottom() > list.top() && row.top() < list.bottom())
        .map(|(index, row)| (index, row.top()))
        .collect()
}

/// Shows the open session again with its messages changed by `change`, as after something stored.
fn show_changed(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    change: impl FnOnce(&mut Vec<ChatMessage>),
) {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            let mut session = chat.shown().expect("a session is open").clone();
            change(&mut session.messages);
            chat.show(Some(session), window, cx);
        });
    });
    draw_again(visual);
}

/// Scrolls up to the first of `count` messages, and fails once a step of the wheel moves a message
/// by another distance than its own.
fn assert_scrolls_up_evenly(visual: &mut VisualTestContext, count: usize) {
    const STEP: f32 = 100.;
    for step in 0..1000 {
        let before = rows_in_view(visual, count);
        wheel(visual, STEP);
        draw_next_frame(visual);
        let after = rows_in_view(visual, count);
        if after[0].0 == 0 {
            return;
        }
        let (index, from) = before[0];
        let to = after.iter().find(|(row, _)| *row == index);
        let moved = to.map(|(_, to)| (*to - from).as_f32());
        assert!(
            moved.is_some_and(|moved| (moved - STEP).abs() <= 1.),
            "step {step} moved message {index} by {moved:?}"
        );
    }
    panic!("the first message is never reached");
}

/// Opens a chat of prompts and replies by turns, each reply `lines` paragraphs long.
fn open_replies(
    cx: &mut TestAppContext,
    count: usize,
    lines: usize,
) -> (Entity<AppView>, VisualTestContext) {
    let reply = "Some words of a reply that goes on for a while.\n\n".repeat(lines);
    let messages: Vec<_> = [(Role::User, TEXT), (Role::Assistant, &reply)]
        .into_iter()
        .cycle()
        .take(count)
        .collect();
    let (view, mut visual, _) = open_chat(cx, NO_SERVER, &messages);
    resize(&mut visual, WIDE);
    (view, visual)
}

#[gpui::test]
async fn scrolling_from_a_message_changed_near_the_end_goes_on_from_there(cx: &mut TestAppContext) {
    for window in [WIDE, (1600., 2100.)] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_messages(cx, NO_SERVER, 120);
        resize(&mut visual, window);
        wheel(&mut visual, 300.);
        let (changed, _) = rows_in_view(&mut visual, 120)[3];
        hover(&mut visual, leak(message_selector(changed)));
        click(&mut visual, leak(raw_toggle_selector(changed)));
        assert!(rendered(&mut visual, leak(raw_selector(changed))).is_some());
        let before = rows_in_view(&mut visual, 120)[1];

        wheel(&mut visual, 60.);

        let after = row(&mut visual, before.0).expect("still in view");
        assert_eq!(after.top(), before.1 + px(60.), "{window:?}");
        assert!(!is_following(&view, &visual), "{window:?}");
    }
}

#[gpui::test]
async fn a_jump_to_long_replies_shows_no_frame_without_their_text(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_replies(cx, 60, 150);
    resize(&mut visual, (1600., 900.));
    draw_next_frame(&mut visual);
    let tick = leak(prompt_tick_selector(10));
    hover(&mut visual, tick);
    let before = rows_in_view(&mut visual, 60);
    let mut frames = Vec::new();

    click_without_running_tasks(&mut visual, tick);
    loop {
        frames.push(rows_in_view(&mut visual, 60));
        if !visual.executor().tick() {
            break;
        }
    }

    let shown = rows_in_view(&mut visual, 60);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    assert_eq!(shown, [(10, list.top() + px(2.)), shown[1]]);
    assert_eq!(shown[1].0, 11);
    let others: Vec<_> = frames
        .iter()
        .filter(|frame| **frame != before && **frame != shown)
        .collect();
    assert_eq!(others, Vec::<&Vec<_>>::new());
}

#[gpui::test]
async fn down_brings_a_long_message_not_yet_read_to_the_top(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let long = "Some words of a message that goes on for a while.\n\n".repeat(160);
    let (_view, mut visual, _) = open_chat(cx, NO_SERVER, &[(Role::User, long.as_str()); 16]);
    resize(&mut visual, WIDE);
    focus_message(&mut visual, 0);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    for index in 1..10 {
        keys(&mut visual, "down");
        let top = bounds_of(&mut visual, leak(message_selector(index))).top();
        assert_eq!(top, list.top() + px(2.), "message {index}");
    }
}

#[gpui::test]
async fn down_brings_a_message_into_view_with_its_whole_focus_ring(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_messages(cx, NO_SERVER, 40);
    focus_message(&mut visual, 0);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    for index in 1..30 {
        keys(&mut visual, "down");
        let bottom = bounds_of(&mut visual, leak(message_selector(index))).bottom();
        assert!(
            bottom <= list.bottom() - px(2.),
            "message {index}: {bottom:?} {list:?}"
        );
    }

    let next = leak(message_selector(30));
    wheel(&mut visual, -100.);
    let bottom = bounds_of(&mut visual, next).bottom();
    wheel(&mut visual, (list.bottom() - px(1.) - bottom).as_f32());
    assert_eq!(
        bounds_of(&mut visual, next).bottom(),
        list.bottom() - px(1.)
    );
    keys(&mut visual, "down");
    assert_eq!(
        bounds_of(&mut visual, next).bottom(),
        list.bottom() - px(2.)
    );
}

#[gpui::test]
async fn a_message_at_the_top_edge_stays_there_under_a_sliver_of_the_one_above(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let text = "word ".repeat(150);
    let (_view, mut visual, _) = open_chat(cx, NO_SERVER, &[(Role::Assistant, text.as_str()); 40]);
    resize(&mut visual, WIDE);
    wheel(&mut visual, 1500.);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let (index, top) = rows_in_view(&mut visual, 40)[1];
    wheel(&mut visual, (list.top() + px(2.2) - top).as_f32());

    resize(&mut visual, NARROWEST);

    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let top = bounds_of(&mut visual, leak(message_selector(index))).top();
    assert!((top - list.top()).abs() < px(3.), "{top:?} {list:?}");
}

#[gpui::test]
async fn a_message_at_the_top_edge_stays_there_after_a_wheel_past_what_was_laid_out(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_messages(cx, NO_SERVER, MESSAGES);
    for distance in [2600., 4000., 5000.] {
        wheel(&mut visual, distance);
        let top = rows_in_view(&mut visual, MESSAGES)[0];
        resize(&mut visual, (WIDE.0, WIDE.1 - 1.));
        assert_eq!(rows_in_view(&mut visual, MESSAGES)[0], top, "{distance}");
        resize(&mut visual, WIDE);

        wheel(&mut visual, distance);
        let top = rows_in_view(&mut visual, MESSAGES)[0];
        show_changed(&view, &mut visual, |_| ());
        assert_eq!(rows_in_view(&mut visual, MESSAGES)[0], top, "{distance}");
    }
}

#[gpui::test]
async fn an_end_reached_past_messages_not_laid_out_is_followed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_messages(cx, NO_SERVER, MESSAGES);
    focus_message(&mut visual, 200);
    // In another width no height is known any more.
    resize(&mut visual, (WIDE.0 - 1., WIDE.1));
    assert!(!is_following(&view, &visual));

    // Those not laid out count as higher than they are, so this is well short of the end they
    // seem to have.
    wheel(&mut visual, -26_900.);

    let last = bounds_of(&mut visual, leak(message_selector(MESSAGES - 1)));
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    assert!(last.bottom() <= list.bottom(), "{last:?} {list:?}");
    assert!(is_following(&view, &visual));
}

#[gpui::test]
async fn long_replies_scroll_into_view_as_high_as_they_are(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_replies(cx, 12, 120);
    assert_scrolls_up_evenly(&mut visual, 12);
}

#[gpui::test]
async fn messages_scroll_evenly_once_thinking_is_shown_by_default(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let thought = "I think about it.\n".repeat(40);
    let reply = format!("<think>\n{thought}</think>\n\nWords");
    let messages: Vec<_> = [(Role::User, TEXT), (Role::Assistant, &reply)]
        .into_iter()
        .cycle()
        .take(30)
        .collect();
    let (view, mut visual, _) = open_chat_configured(cx, reasoning_config(), NO_SERVER, &messages);
    resize(&mut visual, WIDE);
    wheel(&mut visual, 700.);

    visual.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.change_setting(SettingChange::ShowThinking(true), window, cx);
        });
    });
    settle_stored_work(&mut visual);

    assert_scrolls_up_evenly(&mut visual, 30);
}

#[gpui::test]
async fn messages_scroll_evenly_once_those_out_of_view_are_stored_longer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_messages(cx, NO_SERVER, 40);
    // All but those in view.
    show_changed(&view, &mut visual, |messages| {
        for message in &mut messages[..33] {
            message.text = "Words\n\n".repeat(5);
        }
    });
    assert_scrolls_up_evenly(&mut visual, 40);
}

#[gpui::test]
async fn a_wheel_past_messages_that_came_since_does_not_pass_over_them_all(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_messages(cx, NO_SERVER, MESSAGES);
    let all = chat_value(&view, &visual, |chat, _| chat.messages().to_vec());
    show_changed(&view, &mut visual, |messages| messages.truncate(1));
    show_changed(&view, &mut visual, |messages| *messages = all);

    wheel(&mut visual, 5000.);

    let (first, _) = rows_in_view(&mut visual, MESSAGES)[0];
    assert!(first > MESSAGES / 2, "{first}");
}

#[gpui::test]
async fn long_summaries_scroll_into_view_as_high_as_they_are(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let summary = "They met at the harbour. ".repeat(60);
    let round = [(Role::Summary, summary.as_str())]
        .into_iter()
        .chain([(Role::User, TEXT); 9]);
    let messages: Vec<_> = round.cycle().take(80).collect();
    let (_view, mut visual, _) = open_chat(cx, NO_SERVER, &messages);
    resize(&mut visual, WIDE);
    assert_scrolls_up_evenly(&mut visual, 80);
}

#[gpui::test]
async fn an_open_editor_out_of_view_keeps_its_place_in_the_tab_order(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_messages(cx, NO_SERVER, 100);
    focus_message(&mut visual, 51);
    keys(&mut visual, "e");
    focus_composer(&mut visual);

    wheel(&mut visual, 100_000.);

    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let editor = bounds_of(&mut visual, EDITOR_SELECTOR);
    assert!(editor.top() >= list.bottom(), "{editor:?} {list:?}");
}

#[gpui::test]
async fn typing_in_an_editor_left_above_the_view_brings_it_back_from_there(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_messages(cx, NO_SERVER, 100);
    focus_message(&mut visual, 51);
    keys(&mut visual, "e");
    wheel(&mut visual, -2000.);
    let (other, _) = rows_in_view(&mut visual, 100)[2];
    hover(&mut visual, leak(message_selector(other)));
    click(&mut visual, leak(raw_toggle_selector(other)));
    keys(&mut visual, "left");
    draw_next_frame(&mut visual);

    let first = rows_in_view(&mut visual, 100)[0];
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    assert_eq!(first.0, 51);
    assert!(first.1 <= list.top(), "{first:?} {list:?}");
}

#[gpui::test]
async fn the_rail_marks_where_a_scroll_came_to_rest_without_another_event(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_messages(cx, NO_SERVER, 40);
    resize(&mut visual, (1600., 800.));
    draw_next_frame(&mut visual);
    let marked = |visual: &mut VisualTestContext| {
        let line = bounds_of(visual, ACTIVE_TICK_SELECTOR).center().y;
        (0..40).find(|&prompt| {
            rendered(visual, leak(prompt_tick_selector(prompt)))
                .is_some_and(|tick| tick.top() < line && line < tick.bottom())
        })
    };
    assert_eq!(marked(&mut visual), Some(38), "at the end");

    // Beside the messages, as one that comes under the pointer asks for another frame too.
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let position = gpui::point(list.left() + px(10.), list.center().y);
    let delta = ScrollDelta::Pixels(gpui::point(px(0.), px(2000.)));
    visual.simulate_event(ScrollEvent {
        position,
        delta,
        ..ScrollEvent::default()
    });

    let (first, _) = rows_in_view(&mut visual, 40)[0];
    assert!(first < 30, "{first}");
    assert_eq!(marked(&mut visual), Some(first / 2 * 2));
}

#[gpui::test]
async fn tab_scrolls_back_to_the_chip_of_a_message_whose_header_a_wheel_moved_away(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let snapshot = build_snapshot_body("notes.md", "Some notes");
    let text = "Line\n\n".repeat(80);
    let messages = [(Role::System, snapshot.as_str()), (Role::User, &text)];
    let (_view, mut visual, _) = open_chat(cx, NO_SERVER, &messages);
    let chip = leak(attachment_chip_selector(0, 0));
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    focus_message(&mut visual, 0);
    wheel(&mut visual, -300.);
    assert!(bounds_of(&mut visual, chip).bottom() < list.top());

    keys(&mut visual, "tab");
    assert_eq!(focused_name(&mut visual).as_deref(), Some("notes.md, 10 B"));

    let shown = bounds_of(&mut visual, chip);
    assert!(
        shown.top() >= list.top() && shown.bottom() <= list.bottom(),
        "{shown:?} in {list:?}"
    );
}

/// Two links on one line, the next Tab stop after the first being the second.
const TWO_LINKS: &str = "[one](https://example.com/1) and [two](https://example.com/2)";

/// Asserts that Tab from the first link of [`TWO_LINKS`] in message `index`, which is out of view,
/// goes to the second and shows it, and that Shift+Tab from there, moved away by `delta_y` again,
/// goes back.
fn assert_tab_comes_back_to(visual: &mut VisualTestContext, index: usize, delta_y: f32) {
    let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
    for (key, name) in [("tab", "two"), ("shift-tab", "one")] {
        wheel(visual, delta_y);
        let away = bounds_of(visual, leak(body_selector(index)));
        assert!(
            away.top() >= list.bottom() || away.bottom() <= list.top(),
            "before {key}: {away:?} in {list:?}"
        );

        keys(visual, key);

        assert_eq!(focused_name(visual).as_deref(), Some(name));
        let text = bounds_of(visual, leak(body_selector(index)));
        assert!(
            text.top() >= list.top() && text.bottom() <= list.bottom(),
            "{key} to {name}: {text:?} in {list:?}"
        );
    }
}

#[gpui::test]
async fn tab_comes_back_to_a_message_the_wheel_moved_out_of_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let long = "Line\n\n".repeat(120);
    let messages = [(Role::User, TWO_LINKS), (Role::Assistant, &long)];
    let (_view, mut visual, _) = open_chat(cx, NO_SERVER, &messages);
    focus_message(&mut visual, 0);
    press_until_focused(&mut visual, "tab", "one");

    assert_tab_comes_back_to(&mut visual, 0, -900.);

    wheel(&mut visual, -900.);
    keys(&mut visual, "shift-tab");
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let shown = bounds_of(&mut visual, leak(message_selector(0)));
    assert!(
        shown.top() >= list.top() && shown.bottom() <= list.bottom(),
        "a button over the text: {shown:?} in {list:?}"
    );
}

#[gpui::test]
async fn tab_comes_back_to_a_message_far_above_or_below_what_is_in_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut messages = vec![(Role::User, TEXT); 60];
    messages[30].1 = TWO_LINKS;
    let (_view, mut visual, _) = open_chat(cx, NO_SERVER, &messages);
    focus_message(&mut visual, 30);
    press_until_focused(&mut visual, "tab", "one");

    for delta_y in [-1200., 1200.] {
        assert_tab_comes_back_to(&mut visual, 30, delta_y);
    }
}

#[gpui::test]
async fn a_chip_that_left_the_view_under_its_viewer_gets_the_focus_back(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let snapshot = build_snapshot_body("notes.md", "Some notes");
    let mut messages = vec![(Role::User, TEXT); 24];
    messages.insert(4, (Role::System, &snapshot));
    let (view, mut visual, _) = open_chat(cx, NO_SERVER, &messages);
    resize(&mut visual, WIDE);
    let chip_focused = |visual: &mut VisualTestContext| {
        let chat = view.read_with(visual, |view, _| view.chat().clone());
        visual.update(|window, cx| chat.read(cx).chip_focused(4, 0, window))
    };
    focus_message(&mut visual, 0);
    keys(&mut visual, "down down down down tab");
    assert!(chip_focused(&mut visual));
    activate_focused(&mut visual);
    assert!(dialog_open(&mut visual));

    resize(&mut visual, NARROWEST);
    keys(&mut visual, "escape");

    assert!(chip_focused(&mut visual));
}
