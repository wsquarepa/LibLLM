//! What stays where it is when a reply ends or the window changes size, and what gives way to a long
//! name.

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_core::config::Config;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::regex_rules::{RegexRule, Target as RuleTarget};
use adamantine_core::session::{Message, MessageTree, Role, Session, generate_session_id};
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    COMPOSER_CARD_SELECTOR, COMPOSER_EDIT_SELECTOR, DRAFT_BODY_SELECTOR, EDITOR_SELECTOR,
    MESSAGE_LIST_SELECTOR, STOP_SELECTOR, WRITING_ACTIVITY_SELECTOR, attachment_chip_selector,
    author_selector, body_selector, display_rules_badge_selector, drawer_name_selector,
    drawer_row_selector, edit_selector, header_portrait_selector, message_selector,
    shown_actions_selector,
};
use adamantine_gui::launch::{self, Target};
use adamantine_gui::panes::SIDEBAR_SELECTOR;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{
    Bounds, Entity, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px,
    size,
};
use tokio::runtime::Runtime;

use crate::support::*;

const NARROWEST: (f32, f32) = (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);
const WIDE: (f32, f32) = (1200., 800.);
const LONG_NAME: &str = "Bartholomew Ansel-Whittington the Younger";

/// What a test does to the app before it measures.
type Step = fn(&mut VisualTestContext);

fn resize(visual: &mut VisualTestContext, (width, height): (f32, f32)) {
    visual.simulate_resize(size(px(width), px(height)));
    draw_again(visual);
}

/// Opens a chat of the characters called `names`, the first of whom has answered twice.
fn open_chat_with(
    cx: &mut TestAppContext,
    api_url: &str,
    names: &[&str],
    rules: &[RegexRule],
) -> (Entity<AppView>, VisualTestContext) {
    open_tree(cx, api_url, names, rules, |tree| {
        let roles = [Role::User, Role::Assistant, Role::User, Role::Assistant];
        roles.into_iter().fold(None, |parent, role| {
            Some(tree.push(parent, Message::new(role, "Words".to_owned())))
        });
    })
}

/// Opens a chat of the characters called `names` with the messages `fill` gives it.
fn open_tree(
    cx: &mut TestAppContext,
    api_url: &str,
    names: &[&str],
    rules: &[RegexRule],
    fill: impl FnOnce(&mut MessageTree),
) -> (Entity<AppView>, VisualTestContext) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let characters = names.iter().map(|name| {
        CharacterAttachment::new(import_card(&db, &format!("{{\"name\": \"{name}\"}}")))
    });
    let mut session = Session {
        characters: characters.collect(),
        ..Session::default()
    };
    fill(&mut session.tree);
    db.insert_session(&generate_session_id(), &session, None)
        .expect("session is stored");
    drop(db);
    store_rules(rules);
    open_chatting(cx, api_url, launch::acquire(&Target::explicit(&dir)))
}

/// Where the portrait, the name and the text of the first `count` rows are, the last of which is
/// the reply streaming in or stored.
fn places(visual: &mut VisualTestContext, count: usize) -> Vec<[Bounds<Pixels>; 3]> {
    (0..count)
        .map(|index| {
            let body = rendered(visual, leak(body_selector(index)))
                .unwrap_or_else(|| bounds_of(visual, DRAFT_BODY_SELECTOR));
            let portrait = bounds_of(visual, leak(header_portrait_selector(index)));
            [
                portrait,
                bounds_of(visual, leak(author_selector(index))),
                body,
            ]
        })
        .collect()
}

#[gpui::test]
async fn a_reply_that_ends_moves_no_message(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    let rules = [display_rule("reply", "answer", RuleTarget::Assistant)];
    for (window, name, fails) in [
        (NARROWEST, LONG_NAME, false),
        (NARROWEST, "Sam", true),
        (WIDE, LONG_NAME, false),
    ] {
        let start = if fails {
            ScriptedStream::failing
        } else {
            ScriptedStream::start
        };
        let stream = start(&runtime, vec![phase(&["A short reply."])]);
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_chat_with(cx, &stream.api_url, &[name], &rules);
        resize(&mut visual, window);
        type_message(&mut visual, "Go on");
        press_enter(&mut visual);
        wait_for_draft(&view, &mut visual, "A short reply.");
        settle_stored_work(&mut visual);
        draw_again(&mut visual);
        let before = places(&mut visual, 6);

        stream.release();
        wait_for_idle_chat(&view, &mut visual);
        settle_stored_work(&mut visual);
        draw_again(&mut visual);

        let case = (window, name, fails);
        assert_eq!(chat_error(&view, &visual).is_some(), fails, "{case:?}");
        assert_eq!(places(&mut visual, 6), before, "{case:?}");
    }
}

#[gpui::test]
async fn a_name_takes_at_most_two_lines_and_as_much_of_its_row_as_it_needs(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_chat_with(cx, "http://127.0.0.1:9/v1", &[LONG_NAME], &[]);
    resize(&mut visual, WIDE);
    let [user, reply] = [0, 1].map(|index| header_bounds(&mut visual, index)[1]);

    resize(&mut visual, NARROWEST);

    let [portrait, narrow, sent] = header_bounds(&mut visual, 0);
    assert_eq!(
        narrow.size, user.size,
        "a short name stays whole on its line"
    );
    assert!(narrow.right() <= portrait.left(), "{narrow:?} {portrait:?}");
    assert!(
        !sent.intersects(&narrow) && !sent.intersects(&portrait),
        "{sent:?} {narrow:?}"
    );
    let [_, long, sent] = header_bounds(&mut visual, 1);
    let body = bounds_of(&mut visual, leak(body_selector(1)));
    assert!(
        long.size.height <= reply.size.height * 2.,
        "{long:?} {reply:?}"
    );
    assert!(long.bottom() <= body.top() + px(2.), "{long:?} {body:?}");
    assert!(sent.right() <= body.right(), "{sent:?} {body:?}");
}

#[gpui::test]
async fn the_action_pill_lies_over_no_chip_and_no_badge(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let rules = [
        display_rule("Words", "words", RuleTarget::User),
        display_rule("Words", "words", RuleTarget::Assistant),
    ];
    let (_view, mut visual) =
        open_tree(cx, "http://127.0.0.1:9/v1", &[LONG_NAME], &rules, |tree| {
            let file = build_snapshot_body(&format!("{}.md", "n".repeat(60)), "notes");
            let file = tree.push(None, Message::new(Role::System, file));
            let [_, asked] = [Role::User; 2]
                .map(|role| tree.push(Some(file), Message::new(role, "Words".to_owned())));
            for role in [Role::Assistant; 2] {
                tree.push(Some(asked), Message::new(role, "Words".to_owned()));
            }
        });
    for window in [NARROWEST, (700., 500.), WIDE] {
        resize(&mut visual, window);
        for index in [0, 1] {
            focus_message(&mut visual, index);
            let pill = bounds_of(&mut visual, leak(shown_actions_selector(index)));
            let badge = bounds_of(&mut visual, leak(display_rules_badge_selector(index)));
            assert!(!pill.intersects(&badge), "{window:?} {pill:?} {badge:?}");
        }
        focus_message(&mut visual, 0);
        let pill = bounds_of(&mut visual, leak(shown_actions_selector(0)));
        let chip = bounds_of(&mut visual, leak(attachment_chip_selector(0, 0)));
        assert!(!pill.intersects(&chip), "{window:?} {pill:?} {chip:?}");
    }
}

#[gpui::test]
async fn the_status_line_cuts_the_name_and_never_what_its_owner_does(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chat_with(cx, &stream.api_url, &[LONG_NAME], &[]);
    type_message(&mut visual, "Go on");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    resize(&mut visual, WIDE);
    let whole = bounds_of(&mut visual, WRITING_ACTIVITY_SELECTOR).size;

    resize(&mut visual, NARROWEST);

    let activity = bounds_of(&mut visual, WRITING_ACTIVITY_SELECTOR);
    let stop = bounds_of(&mut visual, STOP_SELECTOR);
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    assert_eq!(activity.size, whole);
    assert!(activity.right() <= card.right(), "{activity:?} {card:?}");
    assert!(stop.top() >= activity.bottom(), "{stop:?} {activity:?}");
    assert!(stop.right() <= card.right(), "{stop:?} {card:?}");
}

#[gpui::test]
async fn a_long_name_in_the_mention_drawer_ends_inside_its_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let longest = format!("{LONG_NAME} of {LONG_NAME}");
    let (_view, mut visual) = open_chat_with(cx, "http://127.0.0.1:9/v1", &[&longest, "Sam"], &[]);
    resize(&mut visual, NARROWEST);

    type_message(&mut visual, "@");

    let long_row = drawer_row_selector(&longest);
    let [long, short] = [&*longest, "Sam"].map(|name| leak(drawer_name_selector(name)));
    let (long_row, long) = (
        bounds_of(&mut visual, leak(long_row)),
        bounds_of(&mut visual, long),
    );
    assert!(long.right() <= long_row.right(), "{long:?} {long_row:?}");
    assert_eq!(long.size.height, bounds_of(&mut visual, short).size.height);
}

/// Fourteen messages of several lines each, which wrap differently at every width.
fn open_long_chat(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let text = "Words that wrap onto more lines the narrower the chat is. ".repeat(4);
    let messages: Vec<_> = (0..7)
        .flat_map(|_| [(Role::User, &*text), (Role::Assistant, &*text)])
        .collect();
    let (view, visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);
    (view, visual)
}

#[track_caller]
fn assert_in_view(visual: &mut VisualTestContext, index: usize, what: &str) {
    let list = bounds_of(visual, MESSAGE_LIST_SELECTOR);
    let name = bounds_of(visual, leak(author_selector(index)));
    assert!(
        name.top() >= list.top() && name.top() < list.bottom(),
        "{what}: {name:?} {list:?}"
    );
}

#[gpui::test]
async fn the_message_the_user_is_on_stays_in_view_when_the_window_changes_size(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_long_chat(cx);
    let cases: [(&str, usize, Step); 4] = [
        ("focused", 6, |visual| focus_message(visual, 6)),
        ("edited in its row", 7, |visual| {
            focus_message(visual, 7);
            keys(visual, "e");
            assert!(rendered(visual, EDITOR_SELECTOR).is_some());
        }),
        ("edited in the composer", 12, |visual| {
            focus_message(visual, 12);
            keys(visual, "e");
            assert!(rendered(visual, COMPOSER_EDIT_SELECTOR).is_some());
        }),
        ("clicked at the end", 12, |visual| {
            click(visual, leak(author_selector(12)));
        }),
    ];
    resize(&mut visual, WIDE);
    for (what, index, go) in cases {
        go(&mut visual);
        draw_again(&mut visual);
        assert_in_view(&mut visual, index, what);

        for window in [NARROWEST, WIDE] {
            resize(&mut visual, window);
            assert_in_view(&mut visual, index, &format!("{what} at {window:?}"));
        }
        keys(&mut visual, "escape");
    }
}

#[gpui::test]
async fn what_is_being_read_stays_at_the_top_edge_when_the_window_changes_size(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_long_chat(cx);
    for window in [NARROWEST, WIDE] {
        resize(&mut visual, window);
        let at_end = chat_value(&view, &visual, |chat, _| chat.is_at_bottom());
        assert!(at_end, "a chat at its end at {window:?}");
    }
    let top_row = |visual: &mut VisualTestContext| {
        let top = bounds_of(visual, MESSAGE_LIST_SELECTOR).top();
        (0..14)
            .find(|index| bounds_of(visual, leak(message_selector(*index))).bottom() > top)
            .expect("a message is in view")
    };
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    visual.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(500.))),
        ..ScrollEvent::default()
    });
    draw_again(&mut visual);
    let read = top_row(&mut visual);
    assert!((3..11).contains(&read), "{read}");

    for window in [NARROWEST, WIDE] {
        resize(&mut visual, window);
        assert_eq!(top_row(&mut visual), read, "{window:?}");
    }
}

#[gpui::test]
async fn a_list_back_at_its_end_follows_it_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_long_chat(cx);
    let comes_back_to_its_end: [(&str, Step); 2] = [
        ("an edit cancelled in the composer", |visual| {
            hover(visual, leak(message_selector(12)));
            click(visual, leak(edit_selector(12)));
            keys(visual, "escape");
            assert_eq!(rendered(visual, COMPOSER_EDIT_SELECTOR), None);
        }),
        ("a message clicked, then a narrow window", |visual| {
            click(visual, leak(author_selector(12)));
            resize(visual, NARROWEST);
            resize(visual, WIDE);
        }),
    ];
    for (what, go) in comes_back_to_its_end {
        resize(&mut visual, WIDE);
        go(&mut visual);

        paste_into_composer(&mut visual, "1\n2\n3\n4\n5\n6");

        let at_end = chat_value(&view, &visual, |chat, _| {
            chat.is_at_bottom() && chat.is_following()
        });
        assert!(at_end, "{what}");
        press_unsettled(&mut visual, &["backspace"; 11].join(" "));
    }
}

#[gpui::test]
async fn a_streaming_reply_is_followed_when_the_window_changes_size_with_its_prompt_focused(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let more: Vec<String> = (0..40).map(|line| format!("more {line}\n")).collect();
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"]), more]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chat_with(cx, &stream.api_url, &["Sam"], &[]);
    resize(&mut visual, WIDE);
    type_message(&mut visual, "Go on");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    click_unsettled(&mut visual, leak(author_selector(4)));

    resize(&mut visual, (700., 500.));
    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.contains("more 39"))
    });
    draw_again(&mut visual);

    assert!(chat_value(&view, &visual, |chat, _| chat.is_at_bottom()));
}

#[gpui::test]
async fn the_sidebar_gets_its_saved_width_once_a_window_opened_narrow_widens(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    (config.window.width, config.window.height) = NARROWEST;
    config.window.sidebar_width = 320.;
    let (_window, _view, mut visual) = open_visual_app(cx, config);
    resize(&mut visual, NARROWEST);
    assert_eq!(
        bounds_of(&mut visual, SIDEBAR_SELECTOR).size.width,
        px(200.)
    );

    resize(&mut visual, WIDE);

    assert_eq!(
        bounds_of(&mut visual, SIDEBAR_SELECTOR).size.width,
        px(320.)
    );
}
