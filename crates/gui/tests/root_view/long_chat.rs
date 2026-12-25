//! A chat of more messages than fit in view: only those in view are drawn, and what depends on the
//! others goes on as if they were.

use adamantine_core::regex_rules::Target as RuleTarget;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    EDITOR_SELECTOR, MESSAGE_LIST_SELECTOR, PROMPT_GROUP_SELECTOR, body_selector, message_selector,
    prompt_tick_selector,
};
use gpui::{Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, px};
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
