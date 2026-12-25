//! What stays where it is when a reply ends or the window changes size, and what gives way to a long
//! name.

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_core::config::Config;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::regex_rules::{RegexRule, Target as RuleTarget};
use adamantine_core::session::{Message, MessageTree, Role, Session, generate_session_id};
use adamantine_gui::app_view::{AppView, OPEN_SETTINGS_KEYS, TOGGLE_SIDEBAR_KEYS};
use adamantine_gui::chat_view::{
    ATTACH_REFUSAL_SELECTOR, ATTACH_SELECTOR, ATTACHMENTS_SELECTOR, CHAT_ERROR_SELECTOR,
    COMPOSER_CARD_SELECTOR, COMPOSER_EDIT_SELECTOR, COMPOSER_SELECTOR, CONTEXT_STRIP_SELECTOR,
    DRAFT_BODY_SELECTOR, DRAFT_SELECTOR, EDITOR_SELECTOR, MESSAGE_LIST_SELECTOR,
    NO_SESSION_SELECTOR, SEND_HINT_SELECTOR, SEND_SELECTOR, START_CHARACTER_SELECTOR,
    STOP_SELECTOR, UNAVAILABLE_SELECTOR, WRITING_ACTIVITY_SELECTOR, attachment_chip_selector,
    attachment_chip_size_selector, author_selector, body_selector, covered_name_selector,
    display_rules_badge_selector, drawer_name_selector, drawer_row_selector, edit_selector,
    header_portrait_selector, message_selector, raw_selector, shown_actions_selector,
    thumbnail_selector, timestamp_selector, uncovered_badge_selector, uncovered_time_selector,
};
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::panes::{CHAT_SELECTOR, SIDEBAR_SELECTOR};
use adamantine_gui::sidebar::{SEARCH_FIELD_SELECTOR, SESSION_LIST_SELECTOR, row_selector};
use gpui::{
    Bounds, Entity, Keystroke, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point, px,
};
use tokio::runtime::Runtime;

use crate::support::*;

const LONG_NAME: &str = "Bartholomew Ansel-Whittington the Younger";

/// What a test does to the app before it measures.
type Step = fn(&mut VisualTestContext);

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
pub(crate) fn open_tree(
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
fn places(visual: &mut VisualTestContext, count: usize) -> Vec<Option<[Bounds<Pixels>; 3]>> {
    let places: Vec<_> = (0..count)
        .map(|index| {
            let portrait = rendered(visual, leak(header_portrait_selector(index)))?;
            let body = rendered(visual, leak(body_selector(index)))
                .unwrap_or_else(|| bounds_of(visual, DRAFT_BODY_SELECTOR));
            let author = bounds_of(visual, leak(author_selector(index)));
            Some([portrait, author, body])
        })
        .collect();
    assert!(places.iter().any(Option::is_some), "a message is in view");
    places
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

    focus_message(&mut visual, 0);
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
async fn the_action_pill_lies_over_no_chip_and_draws_no_badge_under_it(cx: &mut TestAppContext) {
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
            let drawn = rendered(&mut visual, leak(uncovered_badge_selector(index))).is_some();
            assert_eq!(
                drawn,
                !pill.intersects(&badge),
                "{window:?} {pill:?} {badge:?}"
            );
        }
        focus_message(&mut visual, 0);
        let pill = bounds_of(&mut visual, leak(shown_actions_selector(0)));
        let chip = bounds_of(&mut visual, leak(attachment_chip_selector(0, 0)));
        assert!(!pill.intersects(&chip), "{window:?} {pill:?} {chip:?}");
    }
}

#[gpui::test]
async fn a_rule_that_first_matches_while_the_reply_streams_moves_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Wo"]), phase(&["rds"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let rules = [display_rule("Words", "words", RuleTarget::Assistant)];
    let (view, mut visual) = open_tree(cx, &stream.api_url, &["Ada"], &rules, |tree| {
        tree.push(None, Message::new(Role::User, "Hi".to_owned()));
    });
    resize(&mut visual, NARROWEST);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Wo");
    let row = |visual: &mut VisualTestContext| {
        [
            DRAFT_SELECTOR.to_owned(),
            author_selector(2),
            DRAFT_BODY_SELECTOR.to_owned(),
        ]
        .map(|selector| bounds_of(visual, leak(selector)))
    };
    hover(&mut visual, COMPOSER_SELECTOR);
    let before = row(&mut visual);
    let badge = leak(display_rules_badge_selector(2));
    assert_eq!(rendered(&mut visual, badge), None);

    stream.release();
    wait_until(&mut visual, |visual| rendered(visual, badge).is_some());
    draw_again(&mut visual);

    assert_eq!(row(&mut visual), before);
    hover(&mut visual, DRAFT_SELECTOR);
    draw_again(&mut visual);
    assert_eq!(row(&mut visual), before, "under the pill");
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn tab_passes_over_an_icon_that_the_pill_covers(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let rules = [display_rule("Words", "words", RuleTarget::Assistant)];
    let (_view, mut visual) = open_tree(cx, "http://127.0.0.1:9/v1", &["Ada"], &rules, |tree| {
        let asked = tree.push(None, Message::new(Role::User, "Hi".to_owned()));
        // Two branches, whose arrows make the pill long enough to reach the icon.
        for _ in 0..2 {
            tree.push(
                Some(asked),
                Message::new(Role::Assistant, "Words".to_owned()),
            );
        }
    });
    resize(&mut visual, NARROWEST);
    focus_message(&mut visual, 1);
    draw_again(&mut visual);
    assert_eq!(
        rendered(&mut visual, leak(uncovered_badge_selector(1))),
        None
    );

    // The first control after the row. The icon would show the stored text.
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    draw_again(&mut visual);

    assert_eq!(rendered(&mut visual, leak(raw_selector(1))), None);
}

#[gpui::test]
async fn a_users_file_chips_stay_in_the_text_column_and_keep_their_sizes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_tree(cx, "http://127.0.0.1:9/v1", &["Ada"], &[], |tree| {
        let long = build_snapshot_body(&format!("{}.md", "n".repeat(60)), "notes");
        let long = tree.push(None, Message::new(Role::System, long));
        let short = build_snapshot_body("a.md", "notes");
        let short = tree.push(Some(long), Message::new(Role::System, short));
        let asked = tree.push(Some(short), Message::new(Role::User, "Words".to_owned()));
        tree.push(
            Some(asked),
            Message::new(Role::Assistant, "Words".to_owned()),
        );
    });
    for window in [NARROWEST, WIDE] {
        resize(&mut visual, window);
        // A reply's text starts where the portraits' column ends, and the user's name ends
        // where their column does.
        let column_left = bounds_of(&mut visual, leak(body_selector(1))).left();
        let name = bounds_of(&mut visual, leak(author_selector(0)));
        let widths = [0, 1].map(|index| {
            let chip = bounds_of(&mut visual, leak(attachment_chip_selector(0, index)));
            let size = bounds_of(&mut visual, leak(attachment_chip_size_selector(0, index)));
            assert!(
                chip.left() >= column_left && chip.right() <= name.right(),
                "{window:?} {chip:?} {column_left:?} {name:?}"
            );
            assert!(size.right() <= chip.right(), "{window:?} {size:?} {chip:?}");
            if window == NARROWEST {
                assert_eq!(
                    chip.right(),
                    name.right(),
                    "a wrapped line ends under the name"
                );
            }
            size.size.width
        });
        assert_eq!(widths[0], widths[1], "{window:?}: a long name cuts no size");
    }
}

#[gpui::test]
async fn the_display_rules_icon_sits_on_the_names_line_and_makes_the_header_no_higher(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let rules = [display_rule("Words", "words", RuleTarget::User)];
    let (_view, mut visual) = open_tree(cx, "http://127.0.0.1:9/v1", &["Ada"], &rules, |tree| {
        let asked = tree.push(None, Message::new(Role::User, "Words".to_owned()));
        tree.push(
            Some(asked),
            Message::new(Role::Assistant, "Words".to_owned()),
        );
    });
    for window in [NARROWEST, (700., 500.), WIDE] {
        resize(&mut visual, window);
        let [with_icon, without] = [0, 1].map(|index| {
            let name = bounds_of(&mut visual, leak(author_selector(index)));
            bounds_of(&mut visual, leak(body_selector(index))).top() - name.top()
        });
        assert_eq!(with_icon, without, "{window:?}");
        let name = bounds_of(&mut visual, leak(author_selector(0)));
        let icon = bounds_of(&mut visual, leak(display_rules_badge_selector(0)));
        assert!(
            (icon.center().y - name.center().y).abs() <= px(0.5),
            "{window:?} {icon:?} {name:?}"
        );
    }
}

#[gpui::test]
async fn the_shown_pill_half_covers_neither_the_name_nor_the_time(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_chat_with(cx, "http://127.0.0.1:9/v1", &[LONG_NAME], &[]);
    let header = |visual: &mut VisualTestContext| {
        [author_selector(3), timestamp_selector(3), body_selector(3)]
            .map(|selector| bounds_of(visual, leak(selector)))
    };
    for window in [NARROWEST, WIDE] {
        resize(&mut visual, window);
        hover(&mut visual, COMPOSER_SELECTOR);
        let before = header(&mut visual);
        assert_eq!(rendered(&mut visual, leak(covered_name_selector(3))), None);

        hover(&mut visual, leak(message_selector(3)));
        draw_again(&mut visual);

        assert_eq!(header(&mut visual), before, "{window:?}: nothing moves");
        let pill = bounds_of(&mut visual, leak(shown_actions_selector(3)));
        let [name, time, _] = before;
        let cut = rendered(&mut visual, leak(covered_name_selector(3)));
        assert_eq!(cut.is_some(), pill.intersects(&name), "{window:?} {pill:?}");
        if let Some(cut) = cut {
            assert!(cut.right() <= pill.left(), "{window:?} {cut:?} {pill:?}");
        }
        let time_seen = rendered(&mut visual, leak(uncovered_time_selector(3))).is_some();
        assert_eq!(time_seen, !pill.intersects(&time), "{window:?} {pill:?}");
        if window == NARROWEST {
            assert!(
                cut.is_some(),
                "the pill reaches the name: {pill:?} {name:?}"
            );
        }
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
            .find(|index| {
                rendered(visual, leak(message_selector(*index)))
                    .is_some_and(|row| row.bottom() > top)
            })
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

#[gpui::test]
async fn the_start_screen_centres_the_composer_under_the_headline(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    for window in [WIDE, NARROWEST] {
        resize(&mut visual, window);
        let chat = bounds_of(&mut visual, CHAT_SELECTOR);
        let headline = bounds_of(&mut visual, NO_SESSION_SELECTOR);
        let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
        assert!(headline.bottom() <= card.top(), "{headline:?} {card:?}");
        assert!(
            (card.center().y - chat.center().y).abs() <= px(1.),
            "{window:?} {chat:?} {card:?}"
        );
        assert!(
            (card.center().x - chat.center().x).abs() <= px(1.),
            "{window:?} {chat:?} {card:?}"
        );
    }
}

/// Opens the app in a window of size `window` and stops at its first frame with the panes, before
/// the sessions are listed.
fn start_before_the_first_listing(
    cx: &mut TestAppContext,
    startup: Startup,
    window: (f32, f32),
) -> (Entity<AppView>, VisualTestContext) {
    let mut config = Config::default();
    (config.window.width, config.window.height) = window;
    let inputs = TestInputs {
        askpass: None,
        environment: Default::default(),
        store: None,
        authenticator: no_os_check(),
        policy_installer: None,
    };
    let (handle, view) = start_app(cx, config, startup, dev_update_check(), inputs);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for _ in 0..WAIT_STEPS {
        if showing_layout(&view, &visual) {
            break;
        }
        if !visual.executor().tick() {
            std::thread::sleep(WAIT_STEP);
        }
    }
    visual.update(|window, cx| window.draw(cx).clear(cx));
    (view, visual)
}

#[gpui::test]
async fn app_shortcuts_work_before_the_first_listing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = start_before_the_first_listing(cx, plaintext_startup(), WIDE);
    assert_eq!(rendered(&mut visual, COMPOSER_CARD_SELECTOR), None);
    let collapsed =
        |visual: &VisualTestContext| view.read_with(visual, |view, cx| view.sidebar_collapsed(cx));

    visual.update(|window, cx| {
        let key = Keystroke::parse(TOGGLE_SIDEBAR_KEYS).expect("the key parses");
        window.dispatch_keystroke(key, cx);
    });

    assert!(collapsed(&visual));
    settle_stored_work(&mut visual);
    draw_again(&mut visual);
    assert!(composer_focused(&view, &mut visual));
    visual.simulate_input("Hello");
    assert_eq!(composer_text(&view, &visual), "Hello");
}

#[gpui::test]
async fn the_start_screen_waits_for_the_first_listing(cx: &mut TestAppContext) {
    for window in [WIDE, NARROWEST] {
        for seeds in [&[][..], &[("Alpha", 1), ("Beta", 1)]] {
            let _data_dir = isolated_data_dir();
            let (startup, ids) = seeded_startup(seeds);
            let (view, mut visual) = start_before_the_first_listing(cx, startup, window);
            let search = bounds_of(&mut visual, SEARCH_FIELD_SELECTOR);
            let list = bounds_of(&mut visual, SESSION_LIST_SELECTOR);
            assert_eq!(rendered(&mut visual, NO_SESSION_SELECTOR), None);
            assert_eq!(rendered(&mut visual, COMPOSER_CARD_SELECTOR), None);
            assert!(listed_names(&view, &visual).is_empty());

            settle_stored_work(&mut visual);
            draw_again(&mut visual);
            assert_eq!(bounds_of(&mut visual, SEARCH_FIELD_SELECTOR), search);
            assert_eq!(bounds_of(&mut visual, SESSION_LIST_SELECTOR), list);
            let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
            let chat = bounds_of(&mut visual, CHAT_SELECTOR);
            assert_eq!(open_id(&view, &visual).as_ref(), ids.last());
            assert_eq!(
                rendered(&mut visual, NO_SESSION_SELECTOR).is_some(),
                ids.is_empty()
            );
            assert_eq!(card.contains(&chat.center()), ids.is_empty());
            let first = ids
                .last()
                .map(|id| bounds_of(&mut visual, leak(row_selector(id))));
            if let Some(row) = first {
                assert_eq!(row.top(), list.top());
            }
            draw_next_frame(&mut visual);
            assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), card);
            assert_eq!(
                ids.last()
                    .map(|id| bounds_of(&mut visual, leak(row_selector(id)))),
                first
            );
        }
    }
}

#[gpui::test]
async fn a_failed_first_listing_shows_the_start_screen(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Unreadable", 0)]);
    stored_database()
        .execute_batch("UPDATE sessions SET custom_name = x'ff'")
        .expect("the stored name becomes unreadable");

    let (view, mut visual) = open_visual_app_with(cx, startup);

    assert!(sidebar_error(&view, &visual).is_some());
    start_places(&mut visual);
}

#[gpui::test]
async fn settings_that_become_readable_move_nothing_on_the_start_screen(cx: &mut TestAppContext) {
    for window in [WIDE, NARROWEST] {
        let _data_dir = isolated_data_dir();
        let startup = plaintext_startup();
        std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
            .expect("the config becomes unreadable");
        let (_view, mut visual) = open_visual_app_with(cx, startup);
        resize(&mut visual, window);
        let places = start_places(&mut visual);
        let reason = bounds_of(&mut visual, UNAVAILABLE_SELECTOR);
        assert!(reason.bottom() <= places[0].top(), "{reason:?} {places:?}");
        assert!(reason.top() >= bounds_of(&mut visual, CHAT_SELECTOR).top());

        std::fs::write(adamantine_config::config_path(), "").expect("the config is repaired");
        press(&mut visual, OPEN_SETTINGS_KEYS);
        settle_stored_work(&mut visual);
        press(&mut visual, "escape");

        assert_eq!(rendered(&mut visual, UNAVAILABLE_SELECTOR), None);
        assert_eq!(start_places(&mut visual), places);
    }
}

#[gpui::test]
async fn a_draft_keeps_its_files_focus_and_undo_when_a_character_is_chosen(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    let _data_dir = isolated_data_dir();
    let startup = startup_after(|db| {
        import_card(db, BOB_CARD);
    });
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    wait_for_backend_probe(&view, &mut visual);
    let (_files, paths) = files_on_disk(&[("notes.txt", "For later")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(0))
    });
    let files = thumbnails(&view, &visual);
    paste_into_composer(&mut visual, "Before choosing");
    let start = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    new_chat_with(&view, &mut visual, "Bob Builder");
    assert!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR).top() > start.top());
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), "Before choosing");
    assert_eq!(thumbnails(&view, &visual), files);
    keys(
        &mut visual,
        if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        },
    );
    assert_eq!(composer_text(&view, &visual), "");
}

/// Where the start screen's parts are: the headline, the count, the hint, the character button and
/// the card, which stand in their order without a gap to notice.
fn start_places(visual: &mut VisualTestContext) -> [Bounds<Pixels>; 5] {
    draw_again(visual);
    let fixed = [
        NO_SESSION_SELECTOR,
        CONTEXT_STRIP_SELECTOR,
        SEND_HINT_SELECTOR,
        START_CHARACTER_SELECTOR,
        COMPOSER_CARD_SELECTOR,
    ]
    .map(|selector| bounds_of(visual, selector));
    let [headline, count, hint, choose, card] = fixed;
    let chat = bounds_of(visual, CHAT_SELECTOR);
    assert!(
        headline.top() >= chat.top() && headline.bottom() <= card.top(),
        "{fixed:?}"
    );
    let gap = count.top() - card.bottom();
    assert!(gap >= px(0.) && gap <= px(8.), "{fixed:?}");
    assert!(
        hint.bottom() <= choose.top() && choose.bottom() <= chat.bottom(),
        "{fixed:?} {chat:?}"
    );
    assert!(card.contains(&bounds_of(visual, SEND_SELECTOR).center()));
    fixed
}

#[gpui::test]
async fn the_start_card_keeps_its_size_whatever_it_holds_and_keeps_a_failed_draft(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    for window in [WIDE, NARROWEST] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), plaintext_startup());
        wait_for_backend_probe(&view, &mut visual);
        resize(&mut visual, window);
        let fixed = start_places(&mut visual);
        submit(&mut visual, "/zzz");
        assert_eq!(start_places(&mut visual), fixed);
        assert_said_by_the_hint(&view, &mut visual, "Unknown command /zzz");
        select_all_and_clear(&mut visual);
        let text = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten";
        paste_into_composer(&mut visual, text);
        assert_eq!(start_places(&mut visual), fixed);

        let (directory, paths) = files_on_disk(&[("notes.txt", "For later")]);
        attach(&mut visual, &paths);
        wait_until(&mut visual, |visual| {
            chat_value(&view, visual, |chat, _| {
                assert!(
                    chat.attach_refusals().is_empty(),
                    "{:?}",
                    chat.attach_refusals()
                );
                chat.thumbnail_read(0)
            })
        });
        assert_eq!(start_places(&mut visual), fixed);
        let files = thumbnails(&view, &visual);
        assert!(files[0].starts_with("notes.txt"));
        assert!(
            bounds_of(&mut visual, ATTACHMENTS_SELECTOR).bottom()
                <= bounds_of(&mut visual, SEND_SELECTOR).top()
        );

        attach(&mut visual, &[directory.path().join("gone.md")]);
        wait_until(&mut visual, |visual| {
            chat_value(&view, visual, |chat, _| chat.attach_refusals().len() == 1)
        });
        assert_eq!(start_places(&mut visual), fixed);
        let refusal = bounds_of(&mut visual, ATTACH_REFUSAL_SELECTOR);
        assert!(refusal.bottom() <= fixed[0].top(), "{refusal:?} {fixed:?}");

        stored_database()
            .execute_batch(
                "CREATE TRIGGER refuse_session BEFORE INSERT ON sessions
            BEGIN SELECT RAISE(ABORT, 'cannot create session'); END;",
            )
            .expect("the next insert is refused");
        focus_composer(&mut visual);
        press_enter(&mut visual);
        wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
        assert_eq!(start_places(&mut visual), fixed);
        let error = bounds_of(&mut visual, CHAT_ERROR_SELECTOR);
        assert!(
            !error.intersects(&fixed[0]) && !error.intersects(&fixed[4]),
            "{error:?} {fixed:?}"
        );
        assert_eq!(composer_text(&view, &visual), text);
        assert_eq!(thumbnails(&view, &visual), files);
        assert!(composer_focused(&view, &mut visual));
        assert!(stored_sessions().is_empty());
    }
}

#[gpui::test]
async fn a_focused_file_on_a_later_row_of_the_start_card_scrolls_into_view(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), plaintext_startup());
    wait_for_backend_probe(&view, &mut visual);
    resize(&mut visual, NARROWEST);
    let names: Vec<String> = (0..8).map(|index| format!("notes-{index}.txt")).collect();
    let files: Vec<_> = names.iter().map(|name| (name.as_str(), "Later")).collect();
    let (_files, paths) = files_on_disk(&files);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| {
            (0..names.len()).all(|index| chat.thumbnail_read(index))
        })
    });
    let last = names.len() - 1;
    let first = bounds_of(&mut visual, leak(thumbnail_selector(0)));
    assert!(bounds_of(&mut visual, leak(thumbnail_selector(last))).top() > first.bottom());

    focus_composer(&mut visual);
    for index in 0..names.len() {
        press(&mut visual, "tab");
        draw_again(&mut visual);
        assert!(thumbnail_focused(&view, &mut visual, index), "{index}");
        let file = bounds_of(&mut visual, leak(thumbnail_selector(index)));
        assert!(
            file.top() >= bounds_of(&mut visual, COMPOSER_SELECTOR).bottom()
                && file.bottom() <= bounds_of(&mut visual, SEND_SELECTOR).top(),
            "{index}: {file:?}"
        );
    }
}

#[gpui::test]
async fn losing_the_connection_moves_nothing_on_the_start_screen(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    for window in [WIDE, NARROWEST] {
        resize(&mut visual, window);
        let fixed = start_places(&mut visual);

        // As a restore, a passkey change and settings that cannot be read do.
        for reason in ["Offline".to_owned(), "A long reason. ".repeat(100)] {
            visual.update(|_, cx| {
                let chat = view.read(cx).chat().clone();
                chat.update(cx, |chat, cx| chat.disconnect(reason, cx));
            });

            assert_eq!(start_places(&mut visual), fixed);
            let said = bounds_of(&mut visual, UNAVAILABLE_SELECTOR);
            assert!(said.bottom() <= fixed[0].top(), "{said:?} {fixed:?}");
            assert!(said.top() >= bounds_of(&mut visual, CHAT_SELECTOR).top());
        }
    }
}

/// The footer controls as seen from the card's lower left corner, independent of where it sits, and
/// how far the status line is under it.
fn footer_places(visual: &mut VisualTestContext) -> ([Bounds<Pixels>; 2], Pixels) {
    let card = bounds_of(visual, COMPOSER_CARD_SELECTOR);
    let controls = [ATTACH_SELECTOR, SEND_SELECTOR]
        .map(|selector| bounds_of(visual, selector) - card.bottom_left());
    let strip = bounds_of(visual, CONTEXT_STRIP_SELECTOR);
    (controls, strip.top() - card.bottom())
}

#[gpui::test]
async fn the_start_screen_docks_only_after_storage_and_chips_leave_the_buttons_in_place(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    for window in [WIDE, NARROWEST] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), plaintext_startup());
        resize(&mut visual, window);
        let fixed = start_places(&mut visual);
        let top = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
        let buttons = footer_places(&mut visual);
        type_message(&mut visual, "First");
        let (release, holder) = hold_write_lock();
        press_enter(&mut visual);
        assert_eq!(start_places(&mut visual), fixed);
        assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), top);
        assert_eq!(open_id(&view, &visual), None);
        release.send(()).expect("the write can proceed");
        holder.join().expect("the lock holder ends");
        wait_until(&mut visual, |visual| shown_texts(&view, visual).len() == 2);
        wait_for_idle_chat(&view, &mut visual);
        draw_again(&mut visual);
        let docked = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
        assert!(docked.top() > top.top());
        assert_eq!(rendered(&mut visual, NO_SESSION_SELECTOR), None);
        assert_eq!(footer_places(&mut visual), buttons);
        let first = open_id(&view, &visual).expect("the session opened");
        let row = bounds_of(&mut visual, leak(row_selector(&first)));
        let count = bounds_of(&mut visual, CONTEXT_STRIP_SELECTOR);
        wait_for_strip(&view, &mut visual, |strip| strip_count(strip).is_some());
        draw_next_frame(&mut visual);
        assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), docked);
        assert_eq!(bounds_of(&mut visual, CONTEXT_STRIP_SELECTOR), count);
        assert_eq!(bounds_of(&mut visual, leak(row_selector(&first))), row);
        assert!(composer_focused(&view, &mut visual));

        submit(&mut visual, "/clear");
        assert_eq!(start_places(&mut visual), fixed);
        assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), top);
        submit(&mut visual, "Second");
        wait_until(&mut visual, |visual| shown_texts(&view, visual).len() == 2);
        wait_for_idle_chat(&view, &mut visual);
        let second = open_id(&view, &visual).expect("the next session opened");
        assert_ne!(second, first);
        assert_eq!(
            bounds_of(&mut visual, leak(row_selector(&second))).top(),
            row.top()
        );
        assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), docked);
    }
}
