//! The prompt rail over the right edge of the message list: when it is shown, where its ticks
//! lie, what hovering and clicking a tick does.

use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    MESSAGE_COLUMN_SELECTOR, MESSAGE_LIST_SELECTOR, PROMPT_PREVIEW_SELECTOR, PROMPT_RAIL_SELECTOR,
    message_selector, prompt_tick_selector,
};
use adamantine_gui::startup::MIN_WINDOW_WIDTH;
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use tokio::runtime::Runtime;

use crate::support::*;

/// The most of the gutter the rail may leave to the messages: its own width and margin.
const RAIL_ROOM: f32 = 22.;

const PROMPTS: [&str; 4] = [
    "First prompt about harbours",
    "Second prompt about lighthouses and their keepers",
    "Third prompt",
    "Fourth prompt about the tide",
];

/// A chat of four prompts, each answered, with replies of differing lengths so that the prompts
/// are unevenly spaced down the transcript.
fn open_prompted_chat(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let replies = [
        "short".to_owned(),
        "A line of reply\n".repeat(30),
        "A line of reply\n".repeat(6),
        "A line of reply\n".repeat(40),
    ];
    let mut messages = Vec::new();
    for (prompt, reply) in PROMPTS.iter().zip(&replies) {
        messages.push((Role::User, *prompt));
        messages.push((Role::Assistant, reply.as_str()));
    }
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);
    visual.simulate_resize(size(px(1600.), px(800.)));
    settle_rail(&mut visual);
    (view, visual)
}

/// Lets the rail catch up with the layout of the frame before it.
fn settle_rail(visual: &mut VisualTestContext) {
    for _ in 0..3 {
        draw_again(visual);
    }
}

fn ticks_drawn(visual: &mut VisualTestContext, messages: usize) -> Vec<usize> {
    (0..messages)
        .filter(|&message| rendered(visual, leak(prompt_tick_selector(message))).is_some())
        .collect()
}

/// Whether the rail is drawn over a chat of `messages`.
fn rail_shown_over(cx: &mut TestAppContext, messages: &[(Role, &str)]) -> bool {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", messages);
    settle_rail(&mut visual);
    rendered(&mut visual, PROMPT_RAIL_SELECTOR).is_some()
}

#[gpui::test]
async fn the_rail_is_hidden_without_a_prompt(cx: &mut TestAppContext) {
    assert!(!rail_shown_over(cx, &[]));
}

#[gpui::test]
async fn the_rail_is_hidden_with_one_prompt(cx: &mut TestAppContext) {
    assert!(!rail_shown_over(
        cx,
        &[(Role::User, "One"), (Role::Assistant, "Reply")]
    ));
}

#[gpui::test]
async fn the_rail_shows_with_two_prompts(cx: &mut TestAppContext) {
    assert!(rail_shown_over(
        cx,
        &[
            (Role::User, "One"),
            (Role::Assistant, "Reply"),
            (Role::User, "Two"),
        ]
    ));
}

#[gpui::test]
async fn the_rail_hides_where_the_gutter_cannot_hold_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_prompted_chat(cx);
    assert!(rendered(&mut visual, PROMPT_RAIL_SELECTOR).is_some());

    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(800.)));
    settle_rail(&mut visual);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let column = bounds_of(&mut visual, MESSAGE_COLUMN_SELECTOR);
    assert!(
        (list.right() - column.right()).as_f32() < RAIL_ROOM,
        "the narrowest pane leaves no room beside the column: list {list:?}, column {column:?}"
    );
    assert!(rendered(&mut visual, PROMPT_RAIL_SELECTOR).is_none());

    visual.simulate_resize(size(px(1600.), px(800.)));
    settle_rail(&mut visual);
    assert!(rendered(&mut visual, PROMPT_RAIL_SELECTOR).is_some());
}

#[gpui::test]
async fn the_rail_lies_clear_of_the_message_column(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_prompted_chat(cx);

    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let column = bounds_of(&mut visual, MESSAGE_COLUMN_SELECTOR);
    let rail = bounds_of(&mut visual, PROMPT_RAIL_SELECTOR);
    assert!(
        rail.left() >= column.right(),
        "rail {rail:?}, column {column:?}"
    );
    assert!(rail.right() <= list.right(), "rail {rail:?}, list {list:?}");
    assert!(rail.top() >= list.top() && rail.bottom() <= list.bottom());
}

#[gpui::test]
async fn there_is_one_tick_per_prompt_placed_by_its_place_in_the_transcript(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_prompted_chat(cx);
    let messages = chat_value(&view, &visual, |chat, _| chat.messages().len());
    assert_eq!(ticks_drawn(&mut visual, messages), [0, 2, 4, 6]);

    // At the top of the transcript, each prompt's row lies at its place in the whole of it, so
    // the rail, which is that whole in little, has the ticks as far apart as the rows are.
    visual.update(|window, _| window.refresh());
    let ticks: Vec<f32> = [0, 2, 4, 6]
        .map(|message| {
            bounds_of(&mut visual, leak(prompt_tick_selector(message)))
                .center()
                .y
                .as_f32()
        })
        .into();
    assert!(ticks.windows(2).all(|pair| pair[0] < pair[1]), "{ticks:?}");

    let rows: Vec<f32> = [0, 2, 4, 6]
        .map(|message| {
            bounds_of(&mut visual, leak(message_selector(message)))
                .top()
                .as_f32()
        })
        .into();
    let scale = (ticks[3] - ticks[0]) / (rows[3] - rows[0]);
    for (tick, row) in ticks.iter().zip(&rows) {
        let expected = ticks[0] + (row - rows[0]) * scale;
        assert!(
            (tick - expected).abs() < 1.5,
            "tick at {tick} where the rows put it at {expected}: ticks {ticks:?}, rows {rows:?}"
        );
    }
}

#[gpui::test]
async fn clicking_a_tick_scrolls_its_prompt_to_the_top_and_stops_following(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_prompted_chat(cx);
    assert!(chat_value(&view, &visual, |chat, _| chat.is_following()));
    let viewport = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);

    focus_composer(&mut visual);
    click(&mut visual, leak(prompt_tick_selector(2)));
    settle_rail(&mut visual);

    let row = bounds_of(&mut visual, leak(message_selector(2)));
    assert!(
        (row.top() - viewport.top()).abs() < px(24.),
        "the prompt is at the top of the list: row {row:?}, list {viewport:?}"
    );
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_following()));
    assert!(
        composer_focused(&view, &mut visual),
        "the composer keeps the focus"
    );

    click(&mut visual, leak(prompt_tick_selector(0)));
    settle_rail(&mut visual);
    let row = bounds_of(&mut visual, leak(message_selector(0)));
    assert!((row.top() - viewport.top()).abs() < px(24.), "{row:?}");
}

#[gpui::test]
async fn hovering_a_tick_previews_its_prompt_to_the_left_of_the_rail(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_prompted_chat(cx);
    assert!(rendered(&mut visual, PROMPT_PREVIEW_SELECTOR).is_none());

    hover(&mut visual, leak(prompt_tick_selector(2)));
    settle_rail(&mut visual);

    let card = rendered(&mut visual, PROMPT_PREVIEW_SELECTOR).expect("the card is drawn");
    let text = rendered(&mut visual, PROMPTS[1]).expect("the card holds the prompt");
    let rail = bounds_of(&mut visual, PROMPT_RAIL_SELECTOR);
    assert!(card.right() <= rail.left(), "card {card:?}, rail {rail:?}");
    assert!(text.left() >= card.left() && text.right() <= card.right());

    hover(&mut visual, leak(prompt_tick_selector(4)));
    settle_rail(&mut visual);
    assert!(rendered(&mut visual, PROMPTS[1]).is_none());
    assert!(rendered(&mut visual, PROMPTS[2]).is_some());
}

#[gpui::test]
async fn the_rail_follows_the_messages_as_they_are_sent(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "A reply");
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "One"), (Role::Assistant, "Hi")],
    );
    settle_rail(&mut visual);
    assert!(rendered(&mut visual, PROMPT_RAIL_SELECTOR).is_none());

    send(&mut visual, "Two");
    wait_until(&mut visual, |visual| {
        shown_messages(&view, visual).len() == 4
    });
    settle_rail(&mut visual);

    assert_eq!(ticks_drawn(&mut visual, 4), [0, 2]);
}
