//! A message the user changes stays under the pointer, also at the end of the chat, and what that
//! leaves empty under a message that got shorter is taken for no part of the chat.

use std::cell::Cell;
use std::rc::Rc;

use adamantine_core::session::{Message, MessageTree, NodeId, Role};
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    COMPOSER_EDIT_SELECTOR, COMPOSER_SELECTOR, DRAFT_SELECTOR, EDIT_CANCEL_SELECTOR,
    EDITOR_SELECTOR, MESSAGE_LIST_SELECTOR, author_selector, edit_selector, fork_selector,
    message_selector, next_selector, previous_selector, prompt_tick_selector, raw_selector,
    raw_toggle_selector, reasoning_body_selector, reasoning_toggle_selector, retry_row_selector,
    summary_toggle_selector,
};
use adamantine_gui::sidebar::row_selector;
use gpui::{
    Bounds, Entity, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, px,
};
use tokio::runtime::Runtime;

use crate::steady_layout::open_tree;
use crate::support::*;

const NO_SERVER: &str = "http://127.0.0.1:9/v1";
/// The reply whose versions the tests switch, after five rounds of messages.
const REPLY: usize = 11;
/// How far over the end of the chat a list that is not at it stands.
const ABOVE_THE_END: f32 = 30.;
/// Less than any version is shorter than the one before it.
const LEAST_ROOM: Pixels = px(20.);

/// More frames than any one thing the user does here takes.
const ENDLESS: usize = 50;

/// What a user does to have a reply written.
type Ask = fn(&mut VisualTestContext);

fn lines(count: usize) -> String {
    (0..count).map(|line| format!("Line {line}\n\n")).collect()
}

/// Versions of a reply, each much shorter or longer than the ones beside it, and the last one low
/// enough for its header to be in view at the end of the chat in every window.
fn versions() -> [String; 5] {
    [
        lines(60),
        "Short.".to_owned(),
        lines(30),
        "Brief.".to_owned(),
        lines(4),
    ]
}

fn push(tree: &mut MessageTree, parent: Option<NodeId>, role: Role, text: &str) -> NodeId {
    tree.push(parent, Message::new(role, text.to_owned()))
}

/// Five rounds of messages and the prompt that row [`REPLY`] answers.
fn push_rounds(tree: &mut MessageTree) -> NodeId {
    let last = (0..5).fold(None, |parent, _| {
        let asked = push(tree, parent, Role::User, "Go on");
        Some(push(tree, Some(asked), Role::Assistant, &lines(3)))
    });
    push(tree, last, Role::User, "And then?")
}

/// Opens a chat whose last reply has the [`versions`], the last of them shown.
fn open_versions(cx: &mut TestAppContext, api_url: &str) -> (Entity<AppView>, VisualTestContext) {
    open_tree(cx, api_url, &["Ada"], &[], |tree| {
        let asked = push_rounds(tree);
        for version in versions() {
            push(tree, Some(asked), Role::Assistant, &version);
        }
    })
}

/// Opens a chat whose last reply is `text`.
fn open_reply(cx: &mut TestAppContext, text: &str) -> (Entity<AppView>, VisualTestContext) {
    open_tree(cx, NO_SERVER, &["Ada"], &[], |tree| {
        let asked = push_rounds(tree);
        push(tree, Some(asked), Role::Assistant, text);
    })
}

fn wheel(visual: &mut VisualTestContext, delta_y: f32) {
    let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
    visual.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(delta_y))),
        ..ScrollEvent::default()
    });
    draw_again(visual);
}

fn click_at(visual: &mut VisualTestContext, place: Point<Pixels>) {
    visual.simulate_click(place, Modifiers::none());
    settle_stored_work(visual);
    draw_next_frame(visual);
}

/// Where the button `selector` of row `index` is once the pointer is over the row.
fn button(visual: &mut VisualTestContext, index: usize, selector: String) -> Bounds<Pixels> {
    hover(visual, leak(author_selector(index)));
    draw_again(visual);
    let button = bounds_of(visual, leak(selector));
    let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
    assert!(
        button.top() >= list.top() && button.bottom() <= list.bottom(),
        "in view: {button:?} {list:?}"
    );
    button
}

/// Scrolls the header of row `index` into the list when it is over its top edge.
fn show_header(visual: &mut VisualTestContext, index: usize) {
    let row = bounds_of(visual, leak(message_selector(index)));
    let over = bounds_of(visual, MESSAGE_LIST_SELECTOR).top() - row.top();
    if over > px(0.) {
        wheel(visual, over.as_f32());
    }
}

fn name(visual: &mut VisualTestContext, index: usize) -> Bounds<Pixels> {
    bounds_of(visual, leak(author_selector(index)))
}

/// What is empty between the end of row `index` and the end of the list.
fn under(visual: &mut VisualTestContext, index: usize) -> Pixels {
    let row = bounds_of(visual, leak(message_selector(index)));
    bounds_of(visual, MESSAGE_LIST_SELECTOR).bottom() - row.bottom()
}

fn version(view: &Entity<AppView>, visual: &VisualTestContext, index: usize) -> Option<String> {
    branch_labels(view, visual)[index].clone()
}

/// Every window size, with the list at its end and a little over it.
fn everywhere(visual: &mut VisualTestContext, mut check: impl FnMut(&mut VisualTestContext, &str)) {
    for window in [WIDE, NARROWEST] {
        for above in [0., ABOVE_THE_END] {
            resize(visual, window);
            wheel(visual, -100_000.);
            wheel(visual, above);
            check(visual, &format!("{window:?}, {above} above the end"));
        }
    }
}

#[gpui::test]
async fn the_version_arrows_stay_under_the_pointer_through_every_version(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_versions(cx, NO_SERVER);
    everywhere(&mut visual, |visual, at| {
        let header = name(visual, REPLY);
        let back = button(visual, REPLY, previous_selector(REPLY));
        let on = button(visual, REPLY, next_selector(REPLY));
        let there_and_back = [(4, back), (3, back), (2, back), (1, back)]
            .into_iter()
            .chain([(2, on), (3, on), (4, on), (5, on)]);
        for (shown, arrow) in there_and_back {
            click_at(visual, arrow.center());

            assert_eq!(
                version(&view, visual, REPLY),
                Some(format!("{shown}/5")),
                "{at}"
            );
            assert_eq!(name(visual, REPLY), header, "{at}, version {shown}");
            let arrows = [previous_selector(REPLY), next_selector(REPLY)]
                .map(|selector| bounds_of(visual, leak(selector)));
            assert_eq!(arrows, [back, on], "{at}, version {shown}");
        }
    });
}

#[gpui::test]
async fn an_older_message_stays_as_its_versions_replace_the_rows_after_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_tree(cx, NO_SERVER, &["Ada"], &[], |tree| {
        let asked = push_rounds(tree);
        for (text, after) in [(lines(2), 6), ("Short.".to_owned(), 0), (lines(1), 1)] {
            let reply = push(tree, Some(asked), Role::Assistant, &text);
            (0..after).fold(reply, |parent, _| {
                push(tree, Some(parent), Role::User, "More")
            });
        }
    });
    everywhere(&mut visual, |visual, at| {
        show_header(visual, REPLY);
        let header = name(visual, REPLY);
        let back = button(visual, REPLY, previous_selector(REPLY));
        let on = button(visual, REPLY, next_selector(REPLY));
        for (shown, arrow, rows) in [(2, back, 12), (1, back, 18), (2, on, 12), (3, on, 13)] {
            click_at(visual, arrow.center());

            assert_eq!(version(&view, visual, REPLY), Some(format!("{shown}/3")));
            assert_eq!(shown_texts(&view, visual).len(), rows);
            assert_eq!(name(visual, REPLY), header, "{at}, version {shown}");
        }
    });
}

#[gpui::test]
async fn a_message_switched_to_its_end_by_key_from_below_its_header_stays_in_view(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_tree(cx, NO_SERVER, &["Ada"], &[], |tree| {
        let asked = push_rounds(tree);
        for text in ["Short.".to_owned(), lines(60)] {
            push(tree, Some(asked), Role::Assistant, &text);
        }
    });
    resize(&mut visual, WIDE);
    focus_message(&mut visual, REPLY);
    wheel(&mut visual, -100_000.);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    assert!(name(&mut visual, REPLY).bottom() < list.top());

    keys(&mut visual, "left");
    settle_stored_work(&mut visual);
    draw_next_frame(&mut visual);

    let row = bounds_of(&mut visual, leak(message_selector(REPLY)));
    assert!(
        row.top() >= list.top() && row.bottom() <= list.bottom(),
        "{row:?} {list:?}"
    );
}

#[gpui::test]
async fn thinking_and_stored_text_open_and_close_under_the_pointer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let thought = "I think about it.\n".repeat(30);
    let reply = format!("<think>\n{thought}</think>\n\n**The** answer.");
    let rounds = lines(3);
    let index = 7;
    let messages: Vec<_> = (0..=index)
        .map(|row| match row {
            _ if row == index => (Role::Assistant, &*reply),
            _ if row % 2 == 0 => (Role::User, "Go on"),
            _ => (Role::Assistant, &*rounds),
        })
        .collect();
    let (_view, mut visual, _) = open_chat_configured(cx, reasoning_config(), NO_SERVER, &messages);
    let toggles = [
        (
            reasoning_toggle_selector(index),
            reasoning_body_selector(index),
        ),
        (raw_toggle_selector(index), raw_selector(index)),
    ];
    everywhere(&mut visual, |visual, at| {
        for (toggle, opened) in toggles.clone() {
            let header = name(visual, index);
            let place = button(visual, index, toggle.clone());
            for open in [true, false, true, false] {
                click_at(visual, place.center());

                let drawn = rendered(visual, leak(opened.clone())).is_some();
                assert_eq!(drawn, open, "{at}, {opened}");
                assert_eq!(name(visual, index), header, "{at}, {opened}");
                let toggle = bounds_of(visual, leak(toggle.clone()));
                assert_eq!(toggle.origin, place.origin, "{at}, {opened}");
            }
        }
    });
}

#[gpui::test]
async fn a_summary_opens_and_closes_under_a_header_that_stays(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_tree(cx, NO_SERVER, &["Ada"], &[], |tree| {
        let asked = push_rounds(tree);
        let text = "They met at the harbour. ".repeat(60);
        push(tree, Some(asked), Role::Summary, &text);
    });
    let toggle = leak(summary_toggle_selector(REPLY));
    everywhere(&mut visual, |visual, at| {
        draw_next_frame(visual);
        let row = bounds_of(visual, leak(message_selector(REPLY)));
        let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
        click(visual, toggle);
        draw_next_frame(visual);
        let opened = bounds_of(visual, leak(message_selector(REPLY)));
        assert_eq!(opened.origin, row.origin, "{at}");
        assert!(opened.size.height > row.size.height, "{at}");

        // From the end of the opened Summary, where its toggle is.
        let below = bounds_of(visual, toggle).bottom() - list.bottom() + px(30.);
        wheel(visual, -below.max(px(0.)).as_f32());
        let from = bounds_of(visual, leak(message_selector(REPLY)));
        click(visual, toggle);
        draw_next_frame(visual);
        let closed = bounds_of(visual, leak(message_selector(REPLY)));
        assert_eq!(closed.size, row.size, "{at}");
        // Its header stays, unless that would leave the closed Summary over the list.
        let top = if from.top() + closed.size.height < list.top() + px(40.) {
            list.top()
        } else {
            from.top()
        };
        assert_eq!(closed.top(), top, "{at}");
    });
}

#[gpui::test]
async fn an_edited_reply_keeps_its_header_while_the_carets_line_is_in_view(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_reply(cx, &lines(4));
    everywhere(&mut visual, |visual, at| {
        let header = name(visual, REPLY);
        let pencil = button(visual, REPLY, edit_selector(REPLY));
        click_at(visual, pencil.center());

        let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
        let editor = bounds_of(visual, EDITOR_SELECTOR);
        // The caret is after the text, on the editor's last line.
        assert!(
            editor.bottom() <= list.bottom(),
            "{at}: {editor:?} {list:?}"
        );
        let moved = name(visual, REPLY).top() - header.top();
        let fits = header.top() + editor.size.height + px(60.) < list.bottom();
        assert!(
            moved <= px(0.) && (!fits || moved == px(0.)),
            "{at}: {moved:?}"
        );

        // It goes on being in view as lines are added, and no more moves than shows it.
        for _ in 0..30 {
            keys(visual, "shift-enter");
        }
        draw_next_frame(visual);
        let editor = bounds_of(visual, EDITOR_SELECTOR);
        assert!(
            editor.bottom() <= list.bottom() && editor.bottom() > list.bottom() - px(80.),
            "{at}: {editor:?} {list:?}"
        );

        for _ in 0..40 {
            keys(visual, "up");
        }
        draw_next_frame(visual);
        let editor = bounds_of(visual, EDITOR_SELECTOR);
        assert!(
            editor.top() >= list.top() && editor.top() < list.bottom(),
            "{at}, at the first line: {editor:?} {list:?}"
        );

        keys(visual, "escape");
        draw_next_frame(visual);
        assert_eq!(rendered(visual, EDITOR_SELECTOR), None);
        let row = bounds_of(visual, leak(message_selector(REPLY)));
        assert!(row.bottom() > list.top(), "{at}: {row:?} {list:?}");
    });
}

#[gpui::test]
async fn cancel_leaves_the_header_where_the_pencil_was_pressed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_tree(cx, NO_SERVER, &["Ada"], &[], |tree| {
        let asked = push_rounds(tree);
        let reply = push(tree, Some(asked), Role::Assistant, "One\n\n\nTwo");
        // Keeps the last line of the open editor over the end of the list.
        push(tree, Some(reply), Role::User, "Thanks");
    });
    everywhere(&mut visual, |visual, at| {
        show_header(visual, REPLY);
        let header = name(visual, REPLY);
        for _ in 0..2 {
            let pencil = button(visual, REPLY, edit_selector(REPLY));
            click_at(visual, pencil.center());
            assert_eq!(name(visual, REPLY), header, "{at}");
            let cancel = bounds_of(visual, EDIT_CANCEL_SELECTOR);
            click_at(visual, cancel.center());
            assert_eq!(rendered(visual, EDITOR_SELECTOR), None);
            assert_eq!(name(visual, REPLY), header, "{at}");
        }
    });
}

#[gpui::test]
async fn an_edit_saved_as_a_new_version_leaves_the_header_in_place(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_reply(cx, "Words");
    for window in [WIDE, NARROWEST] {
        resize(&mut visual, window);
        wheel(&mut visual, -100_000.);
        let header = name(&mut visual, REPLY);
        let versions = version(&view, &visual, REPLY);
        let pencil = button(&mut visual, REPLY, edit_selector(REPLY));
        click_at(&mut visual, pencil.center());
        type_text(&mut visual, " and more");
        let place = name(&mut visual, REPLY);
        assert_eq!(place, header, "{window:?}");

        keys(&mut visual, "enter");
        settle_stored_work(&mut visual);
        draw_next_frame(&mut visual);

        assert_ne!(version(&view, &visual, REPLY), versions);
        assert_eq!(name(&mut visual, REPLY), header, "{window:?}");
    }
}

#[gpui::test]
async fn an_edit_cancelled_out_of_view_leaves_the_list_at_its_end(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_versions(cx, NO_SERVER);
    resize(&mut visual, NARROWEST);
    wheel(&mut visual, -100_000.);
    let at_end = under(&mut visual, REPLY);
    focus_message(&mut visual, 1);
    keys(&mut visual, "e");
    draw_next_frame(&mut visual);
    wheel(&mut visual, -100_000.);
    assert_eq!(under(&mut visual, REPLY), at_end);

    keys(&mut visual, "escape");
    draw_next_frame(&mut visual);

    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));
    assert_eq!(under(&mut visual, REPLY), at_end);
}

#[gpui::test]
async fn a_user_message_opened_in_the_composer_stays_as_the_composer_grows(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    let _data_dir = isolated_data_dir();
    let asked = REPLY - 1;
    let api_url = format!("{}/v1", server.uri());
    let (_view, mut visual) = open_tree(cx, &api_url, &["Ada"], &[], |tree| {
        let before = push_rounds(tree);
        let sibling = tree.nodes()[before].parent;
        let asked = push(tree, sibling, Role::User, "One\nTwo\nThree");
        push(tree, Some(asked), Role::Assistant, "Yes.");
    });
    everywhere(&mut visual, |visual, at| {
        show_header(visual, asked);
        let header = name(visual, asked);
        let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
        let pencil = button(visual, asked, edit_selector(asked));
        click_at(visual, pencil.center());
        assert!(rendered(visual, COMPOSER_EDIT_SELECTOR).is_some());
        assert!(bounds_of(visual, MESSAGE_LIST_SELECTOR).bottom() < list.bottom());

        assert_eq!(name(visual, asked), header, "{at}");

        keys(visual, "escape");
        draw_next_frame(visual);
        assert_eq!(name(visual, asked), header, "{at}, cancelled");
    });
}

/// Shows the short version of the last reply, which leaves empty room under it, and returns how
/// much there is under a reply at the end of the chat.
fn leave_room(visual: &mut VisualTestContext) -> Pixels {
    wheel(visual, -100_000.);
    let at_end = under(visual, REPLY);
    let back = button(visual, REPLY, previous_selector(REPLY));
    click_at(visual, back.center());
    assert!(under(visual, REPLY) > at_end + LEAST_ROOM);
    at_end
}

fn show_last_version(visual: &mut VisualTestContext) {
    let on = button(visual, REPLY, next_selector(REPLY));
    click_at(visual, on.center());
}

#[gpui::test]
async fn the_room_under_a_shorter_version_goes_once_the_list_is_scrolled_or_resized(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_versions(cx, NO_SERVER);
    for window in [WIDE, NARROWEST] {
        let other = if window == WIDE { NARROWEST } else { WIDE };
        for (what, over) in [("up", 10.), ("down", -10.), ("a new size", 0.)] {
            resize(&mut visual, window);
            let at_end = leave_room(&mut visual);
            // Nothing else takes the room away.
            wheel(&mut visual, 0.);
            click(&mut visual, leak(author_selector(REPLY)));
            type_message(&mut visual, "a");
            keys(&mut visual, "backspace");
            assert!(under(&mut visual, REPLY) > at_end + LEAST_ROOM, "{what}");

            if over == 0. {
                resize(&mut visual, other);
            } else {
                wheel(&mut visual, over);
            }

            assert_eq!(under(&mut visual, REPLY), at_end, "{what} at {window:?}");
            assert!(chat_value(&view, &visual, |chat, _| {
                chat.is_at_bottom() && chat.is_following()
            }));
            show_last_version(&mut visual);
        }
    }
}

#[gpui::test]
async fn typing_uses_up_the_room_before_it_moves_the_messages(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_versions(cx, NO_SERVER);
    resize(&mut visual, WIDE);
    let at_end = leave_room(&mut visual);
    let header = name(&mut visual, REPLY);
    let room = under(&mut visual, REPLY) - at_end;

    paste_into_composer(&mut visual, "1\n2\n3\n4\n5\n6\n7\n8");
    draw_next_frame(&mut visual);

    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let moved = header.top() - name(&mut visual, REPLY).top();
    assert!(under(&mut visual, REPLY) >= at_end, "{list:?}");
    assert!(
        moved == px(0.) || under(&mut visual, REPLY) == at_end,
        "{moved:?} for {room:?}"
    );
    press_unsettled(&mut visual, &["backspace"; 15].join(" "));
    draw_next_frame(&mut visual);
    assert_eq!(name(&mut visual, REPLY), header);
}

#[gpui::test]
async fn another_chat_and_the_way_back_show_no_room(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_versions(cx, NO_SERVER);
    resize(&mut visual, WIDE);
    let at_end = leave_room(&mut visual);
    let first = open_id(&view, &visual).expect("a session is open");

    // The copy ends with the same reply.
    let fork = button(&mut visual, REPLY, fork_selector(REPLY));
    click_at(&mut visual, fork.center());
    assert_ne!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(under(&mut visual, REPLY), at_end);

    click(&mut visual, leak(row_selector(&first)));
    draw_next_frame(&mut visual);
    assert_eq!(under(&mut visual, REPLY), at_end);
}

#[gpui::test]
async fn a_reply_asked_for_over_the_room_is_followed(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    let asks: [(&str, Ask); 3] = [
        ("send", |visual| send(visual, "Go on")),
        ("continue", |visual| submit(visual, "/continue")),
        ("retry", |visual| {
            let retry = button(visual, REPLY, retry_row_selector(REPLY));
            visual.simulate_click(retry.center(), Modifiers::none());
        }),
    ];
    for (what, ask) in asks {
        let more: Vec<String> = (0..60).map(|line| format!("more {line}\n\n")).collect();
        let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"]), more]);
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_versions(cx, &stream.api_url);
        resize(&mut visual, WIDE);
        let at_end = leave_room(&mut visual);

        ask(&mut visual);
        for text in ["Once", "more 59"] {
            wait_until(&mut visual, |visual| {
                draft(&view, visual).is_some_and(|draft| draft.contains(text))
            });
            draw_again(&mut visual);
            let row = bounds_of(&mut visual, DRAFT_SELECTOR);
            let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
            assert_eq!(list.bottom() - row.bottom(), at_end, "{text}, {what}");
            stream.release();
        }
        wait_for_idle_chat(&view, &mut visual);
        draw_again(&mut visual);
        let last = shown_texts(&view, &visual).len() - 1;
        assert_eq!(under(&mut visual, last), at_end, "{what}");
    }
}

#[gpui::test]
async fn the_prompt_rail_places_its_ticks_as_if_the_room_were_not_there(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_versions(cx, NO_SERVER);
    let ticks = |visual: &mut VisualTestContext| {
        for _ in 0..3 {
            draw_again(visual);
        }
        [0, 2, 4, 6, 8, 10].map(|prompt| bounds_of(visual, leak(prompt_tick_selector(prompt))))
    };
    resize(&mut visual, (1600., 800.));
    leave_room(&mut visual);
    let with_room = ticks(&mut visual);

    wheel(&mut visual, -10.);

    assert_eq!(ticks(&mut visual), with_room);
}

#[gpui::test]
async fn a_tick_of_the_rail_jumps_from_the_room_to_its_prompt(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_versions(cx, NO_SERVER);
    resize(&mut visual, (1600., 500.));
    let at_end = leave_room(&mut visual);

    click(&mut visual, leak(prompt_tick_selector(0)));
    draw_next_frame(&mut visual);

    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let first = bounds_of(&mut visual, leak(message_selector(0)));
    assert!((first.top() - list.top()).abs() < px(24.), "{first:?}");
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_following()));
    wheel(&mut visual, -100_000.);
    assert_eq!(under(&mut visual, REPLY), at_end);
}

/// Counts how often the chat asks for a frame, and fails the test once it does so without end,
/// which would hang it. A test sets the count back before each thing the user does.
fn count_frames(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Rc<Cell<usize>> {
    let asked = Rc::new(Cell::new(0));
    let count = asked.clone();
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|_, cx| {
        cx.observe(&chat, move |_, _| {
            count.set(count.get() + 1);
            assert!(
                count.get() < ENDLESS,
                "the chat asks for frames without end"
            );
        })
        .detach();
    });
    asked
}

fn edit_at_the_end(visual: &mut VisualTestContext) {
    wheel(visual, -100_000.);
    show_header(visual, REPLY);
    let pencil = button(visual, REPLY, edit_selector(REPLY));
    click_at(visual, pencil.center());
}

/// Fails unless the first line of the open editor is in the list.
fn assert_first_line_shown(visual: &mut VisualTestContext, at: &str) {
    let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
    let editor = bounds_of(visual, EDITOR_SELECTOR);
    assert!(
        editor.top() > list.top() - px(8.) && editor.top() < list.bottom() - px(20.),
        "{at}: {editor:?} {list:?}"
    );
}

/// Fails unless the last line of the open editor is in the list.
fn assert_last_line_shown(visual: &mut VisualTestContext, at: &str) {
    let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
    let editor = bounds_of(visual, EDITOR_SELECTOR);
    assert!(
        editor.bottom() > list.top() + px(20.) && editor.bottom() <= list.bottom(),
        "{at}: {editor:?} {list:?}"
    );
}

#[gpui::test]
async fn the_caret_stays_in_view_once_the_dock_grew_over_the_end(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    // Lower in the editor than as headings, so the list is at its end around the open editor.
    let (view, mut visual) = open_reply(cx, ["# Line"; 7].join("\n").as_str());
    let frames = count_frames(&view, &mut visual);
    let to_first_line = ["up"; 7].join(" ");
    for up_first in [true, false] {
        let at = format!("up before the paste: {up_first}");
        frames.set(0);
        resize(&mut visual, (NARROWEST.0, 440.));
        edit_at_the_end(&mut visual);
        if up_first {
            press(&mut visual, &to_first_line);
        }
        assert!(chat_value(&view, &visual, |chat, _| chat.is_at_bottom()));

        frames.set(0);
        paste_into_composer(&mut visual, "1\n2\n3\n4\n5\n6\n7\n8");
        let editor = bounds_of(&mut visual, EDITOR_SELECTOR);
        let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
        assert!(editor.size.height > list.size.height, "{editor:?} {list:?}");
        if !up_first {
            assert_last_line_shown(&mut visual, &at);
            let last_line = point(editor.center().x, editor.bottom() - px(12.));
            visual.simulate_click(last_line, Modifiers::none());
            press(&mut visual, &to_first_line);
        }

        assert_first_line_shown(&mut visual, &at);
        frames.set(0);
        press(&mut visual, "escape");
        click(&mut visual, COMPOSER_SELECTOR);
        press(&mut visual, SELECT_ALL_KEYS);
        press(&mut visual, "backspace");
    }
}

#[gpui::test]
async fn typing_shows_the_caret_after_another_message_pushed_it_out_of_view(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let other = REPLY;
    let edited = REPLY + 2;
    let (view, mut visual) = open_tree(cx, NO_SERVER, &["Ada"], &[], |tree| {
        // One line, and many as stored text.
        let link = format!("[Link](http://127.0.0.1/{})", "long".repeat(800));
        let asked = push_rounds(tree);
        let reply = push(tree, Some(asked), Role::Assistant, &link);
        let asked = push(tree, Some(reply), Role::User, "And then?");
        push(tree, Some(asked), Role::Assistant, "Words");
    });
    let frames = count_frames(&view, &mut visual);
    resize(&mut visual, WIDE);
    for (key, times) in [("shift-enter", 40), ("delete", 1), ("down", 1)] {
        wheel(&mut visual, -100_000.);
        let pencil = button(&mut visual, edited, edit_selector(edited));
        click_at(&mut visual, pencil.center());
        press(&mut visual, "shift-enter shift-enter up");
        let toggle = button(&mut visual, other, raw_toggle_selector(other));
        click_at(&mut visual, toggle.center());
        let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
        assert!(bounds_of(&mut visual, leak(message_selector(edited))).top() > list.bottom());

        for _ in 0..times {
            frames.set(0);
            press(&mut visual, key);
        }

        // The caret is on it.
        assert_last_line_shown(&mut visual, key);
        press(&mut visual, "escape");
        show_header(&mut visual, other);
        click(&mut visual, leak(raw_toggle_selector(other)));
    }
}

#[gpui::test]
async fn the_view_comes_to_rest_after_the_caret_moves_at_a_scale_between_whole_ones(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_reply(cx, &lines(4));
    let frames = count_frames(&view, &mut visual);
    for scale in [1.25, 1.5, 1.75] {
        for height in [400., 401., 403.] {
            let at = format!("{height} high at scale {scale}");
            frames.set(0);
            visual.simulate_scale_factor_change(scale);
            resize(&mut visual, (520., height));
            frames.set(0);
            edit_at_the_end(&mut visual);
            for (key, times) in [("shift-enter", 5), ("up", 14), ("down", 14)] {
                for _ in 0..times {
                    frames.set(0);
                    press(&mut visual, key);
                }
                if key == "up" {
                    assert_first_line_shown(&mut visual, &at);
                } else {
                    assert_last_line_shown(&mut visual, &at);
                }
            }
            frames.set(0);
            press(&mut visual, "escape");
        }
    }
}

#[gpui::test]
async fn a_list_as_low_as_a_line_comes_to_rest_with_the_caret_in_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_reply(cx, &lines(4));
    let frames = count_frames(&view, &mut visual);
    visual.simulate_scale_factor_change(1.25);
    // Stands in for the smallest window with a banner docked over the composer.
    resize(&mut visual, (NARROWEST.0, 328.));
    edit_at_the_end(&mut visual);

    frames.set(0);
    paste_into_composer(&mut visual, "1\n2\n3\n4\n5\n6\n7\n8");

    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let editor = bounds_of(&mut visual, EDITOR_SELECTOR);
    assert!(list.size.height < px(24.), "{list:?}");
    let last_line = editor.bottom() - list.top();
    assert!(
        last_line > px(19.) && last_line <= list.size.height + px(1.),
        "{editor:?} {list:?}"
    );
}

#[gpui::test]
async fn up_and_down_leave_the_room_until_the_list_has_to_scroll(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_versions(cx, NO_SERVER);
    // High enough for the prompt over the reply to be in view.
    for window in [WIDE, (NARROWEST.0, 480.)] {
        resize(&mut visual, window);
        focus_message(&mut visual, REPLY);
        wheel(&mut visual, -100_000.);
        let at_end = under(&mut visual, REPLY);
        press(&mut visual, "left");
        draw_next_frame(&mut visual);
        let header = name(&mut visual, REPLY);
        assert!(under(&mut visual, REPLY) > at_end + LEAST_ROOM);

        for key in ["up", "down", "up"] {
            press(&mut visual, key);
            draw_next_frame(&mut visual);
            assert_eq!(name(&mut visual, REPLY), header, "{key} at {window:?}");
        }

        press(&mut visual, &"up ".repeat(REPLY - 1));
        draw_next_frame(&mut visual);
        let first = bounds_of(&mut visual, leak(message_selector(0)));
        let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
        assert!(first.top() >= list.top(), "{window:?}: {first:?} {list:?}");
        wheel(&mut visual, -100_000.);
        assert_eq!(under(&mut visual, REPLY), at_end, "{window:?}");
        show_last_version(&mut visual);
    }
}

#[gpui::test]
async fn a_header_at_the_lower_edge_of_the_list_stays_too(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_versions(cx, NO_SERVER);
    for window in [WIDE, NARROWEST] {
        resize(&mut visual, window);
        wheel(&mut visual, -100_000.);
        let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
        let row = bounds_of(&mut visual, leak(message_selector(REPLY)));
        let down = list.bottom() - px(36.) - row.top();
        wheel(&mut visual, down.as_f32());
        let header = name(&mut visual, REPLY);
        let back = button(&mut visual, REPLY, previous_selector(REPLY));

        click_at(&mut visual, back.center());

        assert_eq!(name(&mut visual, REPLY), header, "{window:?}");
        // It gives way to a list that gets lower.
        paste_into_composer(&mut visual, "1\n2\n3\n4");
        let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
        let shown = name(&mut visual, REPLY);
        assert!(shown.bottom() <= list.bottom(), "{shown:?} {list:?}");
        press_unsettled(&mut visual, &["backspace"; 7].join(" "));
        show_last_version(&mut visual);
    }
}
