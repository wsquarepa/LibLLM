//! How message text is drawn: markdown, the raw view, reasoning, links and display names.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use adamantine_core::config::{Config, MessagesConfig};
use adamantine_core::preset::OFF_REASONING_PRESET_ID;
use adamantine_core::regex_rules::{RegexRule, Target as RuleTarget};
use adamantine_core::session::{Message, Role};
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    DRAFT_BODY_SELECTOR, DRAFT_REASONING_BODY_SELECTOR, DRAFT_REASONING_TOGGLE_SELECTOR,
    MESSAGE_COLUMN_SELECTOR, MESSAGE_LIST_SELECTOR, STOP_SELECTOR, UNANSWERED_SELECTOR,
    WRITING_STATUS_SELECTOR, author_selector, body_selector, copy_selector,
    display_rules_badge_selector, previous_selector, raw_selector, raw_toggle_selector,
    reasoning_body_selector, reasoning_toggle_selector, retry_row_selector, thought_brain_selector,
    thought_chevron_selector, timestamp_selector,
};
use adamantine_gui::copy_feedback::SHOWN_CODE_COPY_SELECTOR;
use adamantine_gui::keyboard::PANE_FOCUS_KEYS;
use adamantine_gui::settings_modal::SHOW_THINKING_SELECTOR;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use adamantine_storage::db::{Database, SessionChanges, Under};
use gpui::{
    Entity, KeyUpEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext, point, px, size,
};
use tokio::runtime::Runtime;

use crate::support::*;

const MARKDOWN_REPLY: &str = "# Title\n\nSome *emphasis* and a [link](https://example.com).\n\n- first item\n- second item\n\n> quoted words\n\n```rust\nfn main() {}\n```";

fn rendered_text(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    index: usize,
) -> Option<String> {
    chat_value(view, visual, |chat, cx| chat.rendered_text(index, cx))
}

#[gpui::test]
async fn a_reply_is_rendered_as_markdown(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "Show me"), (Role::Assistant, MARKDOWN_REPLY)],
    );
    visual.run_until_parked();

    let rendered = rendered_text(&view, &visual, 1).expect("the reply is rendered");

    for shown in [
        "Title",
        "emphasis",
        "link",
        "first item",
        "second item",
        "quoted words",
        "fn main() {}",
    ] {
        assert!(
            rendered.contains(shown),
            "{shown:?} is missing from {rendered:?}"
        );
    }
    for markup in [
        "# ",
        "*emphasis*",
        "](https://example.com)",
        "- first",
        "> quoted",
        "```",
    ] {
        assert!(
            !rendered.contains(markup),
            "{markup:?} was not rendered in {rendered:?}"
        );
    }
    assert_eq!(
        shown_texts(&view, &visual)[1],
        MARKDOWN_REPLY,
        "the shown text stays the markdown source that Copy takes"
    );
}

/// A tag kept as written wraps like the same characters written as text, where the toolkit
/// would shrink a kept tag to the width of a narrow column.
#[gpui::test]
async fn a_long_tag_kept_as_written_wraps_in_the_narrowest_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let tag = r#"<custom-element data-attribute="a-rather-long-attribute-value">"#;
    let tagged = format!("Before {tag} after");
    let as_text = format!("Before {} after", tag.replace('<', "&lt;"));
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::Assistant, tagged.as_str()),
            (Role::Assistant, as_text.as_str()),
        ],
    );
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    let kept = body_text_bounds(&mut visual, 0);
    let written = body_text_bounds(&mut visual, 1);

    assert_eq!(
        rendered_text(&view, &visual, 0),
        rendered_text(&view, &visual, 1)
    );
    assert_near(
        kept.size.height,
        written.size.height.as_f32(),
        "the tag wraps",
    );
}

/// An opening formatting tag the toolkit cannot pair is drawn as written, and wraps as the same
/// text written out does in the narrowest chat.
#[gpui::test]
async fn an_unpaired_formatting_tag_wraps_in_the_narrowest_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let tag = r#"<b data-attribute="a-rather-long-attribute-value-that-goes-on">"#;
    let tagged = format!("Before {tag} after");
    let as_text = format!("Before {} after", tag.replace('<', "&lt;"));
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::Assistant, tagged.as_str()),
            (Role::Assistant, as_text.as_str()),
        ],
    );
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    let kept = body_text_bounds(&mut visual, 0);
    let written = body_text_bounds(&mut visual, 1);

    assert_eq!(
        rendered_text(&view, &visual, 0),
        rendered_text(&view, &visual, 1)
    );
    assert_near(
        kept.size.height,
        written.size.height.as_f32(),
        "the tag wraps",
    );
}

#[gpui::test]
async fn a_user_message_is_rendered_as_markdown_too(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "some **bold** words")],
    );
    visual.run_until_parked();

    assert_eq!(
        rendered_text(&view, &visual, 0)
            .as_deref()
            .map(str::trim_end),
        Some("some bold words")
    );
}

#[gpui::test]
async fn a_streaming_reply_is_rendered_as_markdown_as_it_arrives(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![
            phase(&["# Hea"]),
            phase(&["ding\n\nwith **bo", "ld** text"]),
        ],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "# Hea");
    stream.release();
    wait_for_draft(&view, &mut visual, "# Heading\n\nwith **bold** text");
    visual.run_until_parked();

    let rendered = chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx))
        .expect("the draft is rendered");
    assert!(rendered.contains("Heading"), "{rendered:?}");
    assert!(rendered.contains("with bold text"), "{rendered:?}");
    assert!(!rendered.contains("**"), "{rendered:?}");
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_streaming_code_block_stays_intact_when_its_fence_closes(cx: &mut TestAppContext) {
    const CODE: &str = "fn main() {\n    // **first**\n    // **second**\n}";
    const COMPLETE_REPLY: &str = "fn main() {\n    // **first**\n    // **second**\n}\nAfterward.";
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![
            phase(&["```rust\nfn main() {\n    // **first**"]),
            phase(&["\n    // **second**\n}"]),
            phase(&["\n```\n\n**Afterward.**"]),
        ],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    for (source, code) in [
        (
            "```rust\nfn main() {\n    // **first**",
            "fn main() {\n    // **first**",
        ),
        (
            "```rust\nfn main() {\n    // **first**\n    // **second**\n}",
            "fn main() {\n    // **first**\n    // **second**\n}",
        ),
        (
            "```rust\nfn main() {\n    // **first**\n    // **second**\n}\n```\n\n**Afterward.**",
            COMPLETE_REPLY,
        ),
    ] {
        wait_for_draft(&view, &mut visual, source);
        assert_eq!(
            chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx))
                .as_deref()
                .map(|text| text.trim_end_matches('\n')),
            Some(code)
        );
        if code == COMPLETE_REPLY {
            // Flattened text reads the same for two adjacent blocks; the drawn block's own Copy
            // and the menu tell one block from two.
            assert_eq!(
                chat_value(&view, &visual, |chat, _| chat.code_copy_labels(1)),
                ["Copy code"]
            );
            focus_message(&mut visual, 1);
            // The streaming reply's Copy, then the block's.
            tab(&mut visual, 2);
            activate_focused(&mut visual);
            assert_eq!(
                visual
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some(CODE)
            );
        }
        stream.release();
    }
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        rendered_text(&view, &visual, 1)
            .as_deref()
            .map(|text| text.trim_end_matches('\n')),
        Some(COMPLETE_REPLY)
    );
}

#[gpui::test]
async fn a_streaming_reply_is_shown_through_the_display_rules(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["the colour red"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, _) = startup_with_roles(&[]);
    store_rules(&[display_rule("colour", "color", RuleTarget::Assistant)]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "the colour red");
    visual.run_until_parked();

    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx))
            .as_deref()
            .map(str::trim_end),
        Some("the color red")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_display_rule_stored_while_the_app_runs_shows_from_the_next_turn(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["the colour red"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    store_rules(&[display_rule("colour", "color", RuleTarget::Assistant)]);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "the colour red");
    visual.run_until_parked();

    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx))
            .as_deref()
            .map(str::trim_end),
        Some("the color red")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    let stored = rendered_text(&view, &visual, 1).expect("the reply is rendered");
    assert_eq!(stored.trim_end(), "the color red");
}

#[gpui::test]
async fn a_user_messages_display_rule_badge_follows_its_mirrored_header(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat_showing_with_rules(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "Which colour?"), (Role::Assistant, "Red")],
        &[display_rule("colour", "color", RuleTarget::User)],
    );

    let badge = bounds_of(&mut visual, leak(display_rules_badge_selector(0)));
    let timestamp = bounds_of(&mut visual, leak(timestamp_selector(0)));
    let author = bounds_of(&mut visual, leak(author_selector(0)));

    assert!(
        timestamp.right() <= author.left(),
        "{timestamp:?} {author:?}"
    );
    assert!(badge.right() <= timestamp.left(), "{badge:?} {timestamp:?}");
    assert_eq!(
        rendered(&mut visual, leak(display_rules_badge_selector(1))),
        None
    );
}

const RAW_REPLY: &str = "# Title\n\n- first\n- second  \n\n  indented *line*  \n";

#[gpui::test]
async fn the_display_rule_badge_names_the_rules_and_toggles_raw_text(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing_with_rules(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "Show me"), (Role::Assistant, "# Colour chart")],
        &[
            RegexRule {
                name: "Spelling".to_owned(),
                ..display_rule("Colour", "Color", RuleTarget::Assistant)
            },
            RegexRule {
                name: "Chart title".to_owned(),
                ..display_rule("chart", "guide", RuleTarget::Assistant)
            },
        ],
    );
    let badge = leak(display_rules_badge_selector(1));
    let label = "Changed by display rules: Spelling, Chart title";
    assert_eq!(
        rendered(&mut visual, leak(display_rules_badge_selector(0))),
        None
    );
    assert_eq!(rendered(&mut visual, label), None);
    let badge_bounds = bounds_of(&mut visual, badge);
    let [_, _, timestamp] = header_bounds(&mut visual, 1);
    assert!(badge_bounds.left() >= timestamp.right());
    assert!(badge_bounds.top() < body_text_bounds(&mut visual, 1).top());
    hover(&mut visual, badge);
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(rendered(&mut visual, label).is_some());

    click(&mut visual, badge);
    assert_eq!(
        raw_text(&view, &visual, 1).as_deref(),
        Some("# Colour chart")
    );
    focus_message(&mut visual, 1);
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    assert_eq!(raw_text(&view, &visual, 1), None);
    assert_eq!(
        rendered_text(&view, &visual, 1)
            .as_deref()
            .map(str::trim_end),
        Some("Color guide")
    );
    keys(&mut visual, "space");
    visual.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("space").expect("Space is a keystroke"),
    });
    visual.run_until_parked();
    assert_eq!(
        raw_text(&view, &visual, 1).as_deref(),
        Some("# Colour chart")
    );
}

#[gpui::test]
async fn the_raw_toggle_shows_the_exact_stored_text_and_toggling_back_restores_the_rendered_view(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing_with_rules(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "Show me"), (Role::Assistant, RAW_REPLY)],
        &[display_rule("Title", "Heading", RuleTarget::Assistant)],
    );
    visual.run_until_parked();
    let rendered_before = rendered_text(&view, &visual, 1).expect("the reply is rendered");
    assert!(rendered_before.contains("Heading"), "{rendered_before:?}");
    assert_eq!(raw_text(&view, &visual, 1), None);
    assert!(rendered(&mut visual, leak(body_selector(1))).is_some());
    assert_eq!(rendered(&mut visual, leak(raw_selector(1))), None);

    click(&mut visual, leak(raw_toggle_selector(1)));

    assert_eq!(
        raw_text(&view, &visual, 1).as_deref(),
        Some(RAW_REPLY),
        "no macros, no rules, no markdown, whitespace kept"
    );
    assert_eq!(
        raw_text(&view, &visual, 0),
        None,
        "only the toggled message"
    );
    assert_eq!(rendered_text(&view, &visual, 1), None);
    assert!(rendered(&mut visual, leak(raw_selector(1))).is_some());
    assert_eq!(rendered(&mut visual, leak(body_selector(1))), None);
    // The field grows to its text a frame after it appears, which moves the buttons under it.
    draw_again(&mut visual);
    click(&mut visual, leak(copy_selector(1)));
    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some(RAW_REPLY.replace("Title", "Heading").as_str()),
        "Copy still takes the shown text"
    );

    click(&mut visual, leak(raw_toggle_selector(1)));
    visual.run_until_parked();

    assert_eq!(raw_text(&view, &visual, 1), None);
    assert_eq!(rendered_text(&view, &visual, 1), Some(rendered_before));
    assert!(rendered(&mut visual, leak(body_selector(1))).is_some());
    assert_eq!(rendered(&mut visual, leak(raw_selector(1))), None);
}

#[gpui::test]
async fn the_raw_view_follows_the_message_to_its_new_row_when_the_branch_changes(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["second *answer*"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[
            (Role::User, "Question"),
            (Role::Assistant, "first *answer*"),
        ],
    );
    click(&mut visual, leak(raw_toggle_selector(1)));
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        raw_text(&view, &visual, 1),
        None,
        "the new reply was not toggled"
    );
    click(&mut visual, leak(previous_selector(1)));
    assert_eq!(
        raw_text(&view, &visual, 1).as_deref(),
        Some("first *answer*"),
        "the message that was toggled is still raw when it comes back"
    );
}

#[gpui::test]
async fn a_stored_reasoning_is_collapsed_above_the_reply_and_expands(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );
    visual.run_until_parked();

    let message = chat_value(&view, &visual, |chat, _| chat.messages()[1].clone());
    assert_eq!(message.reasoning.as_deref(), Some("plan the answer"));
    assert_eq!(message.text, "The **answer**.");
    assert_eq!(message.stored_text, THINKING_REPLY);
    assert!(!reasoning_open(&view, &visual, 1), "collapsed by default");
    let toggle = rendered(&mut visual, leak(reasoning_toggle_selector(1)))
        .expect("the reasoning is offered");
    let reply = rendered(&mut visual, leak(body_selector(1))).expect("the reply renders");
    assert!(
        toggle.origin.y < reply.origin.y,
        "the reasoning sits above the reply"
    );
    assert_eq!(
        rendered(&mut visual, leak(reasoning_body_selector(1))),
        None,
        "its text is hidden"
    );
    assert_eq!(
        rendered(&mut visual, leak(reasoning_toggle_selector(0))),
        None,
        "a message without reasoning offers none"
    );

    click(&mut visual, leak(reasoning_toggle_selector(1)));

    assert!(reasoning_open(&view, &visual, 1));
    assert!(rendered(&mut visual, leak(reasoning_body_selector(1))).is_some());

    click(&mut visual, leak(reasoning_toggle_selector(1)));

    assert!(!reasoning_open(&view, &visual, 1));
    assert_eq!(
        rendered(&mut visual, leak(reasoning_body_selector(1))),
        None
    );
}

/// Whether the toggle over the reasoning of row `index` is drawn with the chevron that points up
/// and with the one that points down.
fn thought_chevrons(visual: &mut VisualTestContext, index: usize) -> (bool, bool) {
    let [up, down] = [true, false]
        .map(|open| rendered(visual, leak(thought_chevron_selector(index, open))).is_some());
    (up, down)
}

#[gpui::test]
async fn the_thought_toggle_sits_under_the_name_and_opens_onto_ruled_thinking(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );
    visual.run_until_parked();
    let column = bounds_of(&mut visual, MESSAGE_COLUMN_SELECTOR);
    let [_, name, _] = header_bounds(&mut visual, 1);
    let toggle = bounds_of(&mut visual, leak(reasoning_toggle_selector(1)));
    let brain = bounds_of(&mut visual, leak(thought_brain_selector(1)));

    assert_near(
        toggle.left() - name.left(),
        0.,
        "the toggle starts the column",
    );
    assert_near(toggle.top() - name.bottom(), 4., "header to toggle");
    assert_near(toggle.size.height, 18., "no padding around 13 px text");
    assert!(toggle.size.width < column.size.width / 2., "{toggle:?}");
    assert_near(brain.left() - toggle.left(), 0., "the brain leads");
    assert_eq!(brain.size, size(px(14.), px(14.)));
    assert_eq!(thought_chevrons(&mut visual, 1), (false, true));
    assert_near(
        body_text_bounds(&mut visual, 1).top() - toggle.bottom(),
        4.,
        "toggle to text",
    );

    click(&mut visual, leak(reasoning_toggle_selector(1)));

    assert_eq!(thought_chevrons(&mut visual, 1), (true, false));
    let thinking = bounds_of(&mut visual, leak(reasoning_body_selector(1)));
    assert_near(
        thinking.left() - name.left(),
        0.,
        "the rule starts the column",
    );
    assert_near(
        column.right() - thinking.right(),
        20.,
        "the block fills the column",
    );
    assert_near(thinking.top() - toggle.bottom(), 4., "toggle to thinking");
    assert_near(thinking.size.height, 26., "one line of 13 px, padded by 4");
    assert_near(
        body_text_bounds(&mut visual, 1).top() - thinking.bottom(),
        4.,
        "thinking to text",
    );
}

fn reasoning_label(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    index: usize,
) -> Option<String> {
    chat_value(view, visual, |chat, _| chat.reasoning_label(index))
}

#[gpui::test]
async fn a_reply_that_thought_in_this_run_says_for_how_long(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![phase(&["plan"]), phase(&["\n</think>\n\n", "Done."])],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, id) = startup_with_roles(&[]);
    let started = Instant::now();
    let elapsed_seconds = Arc::new(AtomicU64::new(0));
    let read_elapsed = elapsed_seconds.clone();
    cx.update(|cx| {
        cx.set_global(TestClock(Arc::new(move || {
            started + Duration::from_secs(read_elapsed.load(Ordering::SeqCst))
        })));
    });
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.reasoning().contains("plan"))
    });
    visual.run_until_parked();
    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thinking"),
        "the reasoning block is still open"
    );

    elapsed_seconds.store(7, Ordering::SeqCst);
    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.trim() == "Done.")
    });
    visual.run_until_parked();
    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thought for 7s")
    );
    // Later fragments do not lengthen the thinking.
    elapsed_seconds.store(90, Ordering::SeqCst);
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);
    visual.run_until_parked();

    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thought for 7s"),
        "the stored reply keeps the duration"
    );
    assert_eq!(reasoning_label(&view, &visual, 0), None);
}

fn switch_show_thinking(visual: &mut VisualTestContext) {
    open_settings(visual);
    click(visual, SHOW_THINKING_SELECTOR);
    keys(visual, "escape");
}

#[gpui::test]
async fn show_thinking_by_default_is_off_and_sets_whether_reasoning_starts_open(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[
            (Role::User, "Why?"),
            (Role::Assistant, THINKING_REPLY),
            (Role::User, "And then?"),
            (Role::Assistant, THINKING_REPLY),
        ],
    );
    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thought"),
        "no duration was recorded for this stored reply"
    );
    assert!(!reasoning_open(&view, &visual, 1));
    open_settings(&mut visual);
    let settings = settings_modal(&view, &visual);
    assert!(!settings.read_with(&visual, |s, cx| s.shows_thinking(cx)));

    click(&mut visual, SHOW_THINKING_SELECTOR);

    assert!(settings.read_with(&visual, |s, cx| s.shows_thinking(cx)));
    assert!(saved_config().messages.show_thinking);
    keys(&mut visual, "escape");
    assert!(reasoning_open(&view, &visual, 1));
    assert!(rendered(&mut visual, leak(reasoning_body_selector(3))).is_some());

    click(&mut visual, leak(reasoning_toggle_selector(1)));
    assert!(!reasoning_open(&view, &visual, 1));
    assert!(
        reasoning_open(&view, &visual, 3),
        "each block has its own toggle"
    );

    switch_show_thinking(&mut visual);
    assert!(!saved_config().messages.show_thinking);
    assert!(!reasoning_open(&view, &visual, 1));
    assert!(!reasoning_open(&view, &visual, 3));
    click(&mut visual, leak(reasoning_toggle_selector(3)));
    switch_show_thinking(&mut visual);
    assert!(
        !reasoning_open(&view, &visual, 1),
        "a block the user closed stays closed"
    );
    assert!(reasoning_open(&view, &visual, 3));
}

#[gpui::test]
async fn with_show_thinking_saved_the_streaming_reasoning_starts_open_and_a_recorded_duration_shows(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["plan"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        messages: MessagesConfig {
            show_thinking: true,
        },
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let dir = adamantine_config::data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let mut db = Database::open(&dir.join("data.db"), None).expect("the database opens");
    let question = Message::new(Role::User, "Before".to_owned());
    let reply =
        Message::new(Role::Assistant, THINKING_REPLY.to_owned()).with_thought_seconds(Some(42));
    db.append_message(
        &id,
        Under::Head,
        &[question],
        &reply,
        &SessionChanges::default(),
    )
    .expect("the messages are stored");
    drop(db);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    assert_eq!(
        reasoning_label(&view, &visual, 1).as_deref(),
        Some("Thought for 42s")
    );
    assert!(rendered(&mut visual, leak(reasoning_body_selector(1))).is_some());

    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.reasoning().contains("plan"))
    });
    visual.run_until_parked();

    assert!(rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR).is_some());
    click(&mut visual, DRAFT_REASONING_TOGGLE_SELECTOR);
    assert_eq!(rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR), None);
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_focused_reasoning_toggle_is_still_focused_once_the_reply_is_stored(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["<think>plan</think>Done"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Done");
    visual.run_until_parked();
    focus_message(&mut visual, 1);
    // The streaming reply's Copy, then the toggle.
    tab(&mut visual, 2);

    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    visual.run_until_parked();
    activate_focused(&mut visual);

    assert!(rendered(&mut visual, leak(reasoning_body_selector(1))).is_some());
}

#[gpui::test]
async fn the_raw_view_of_a_reply_with_reasoning_shows_the_thinking_markers(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        reasoning_config(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );

    click(&mut visual, leak(raw_toggle_selector(1)));

    assert_eq!(raw_text(&view, &visual, 1).as_deref(), Some(THINKING_REPLY));
}

#[gpui::test]
async fn without_a_reasoning_preset_the_thinking_markers_stay_in_the_reply(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "Why?"), (Role::Assistant, THINKING_REPLY)],
    );

    assert_eq!(shown_texts(&view, &visual)[1], THINKING_REPLY);
    assert_eq!(
        rendered(&mut visual, leak(reasoning_toggle_selector(1))),
        None
    );
}

#[gpui::test]
async fn reasoning_off_renders_thinking_tags_literally(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        reasoning_preset: Some(OFF_REASONING_PRESET_ID.to_string()),
        ..Config::default()
    };
    let (view, visual, _) = open_chat_showing(
        cx,
        &server,
        config,
        &[
            (Role::Assistant, "<think>a</think>b"),
            (
                Role::Assistant,
                r#"first<br>second <sample data="**x** &amp;">*emphasis*</sample>"#,
            ),
        ],
    );
    visual.run_until_parked();

    assert_eq!(
        rendered_text(&view, &visual, 0)
            .as_deref()
            .map(str::trim_end),
        Some("<think>a</think>b")
    );
    assert_eq!(
        rendered_text(&view, &visual, 1)
            .as_deref()
            .map(str::trim_end),
        Some("first\nsecond <sample data=\"**x** &amp;\">emphasis</sample>")
    );
}

#[gpui::test]
async fn reasoning_off_renders_multiline_thinking_tags_literally(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        reasoning_preset: Some(OFF_REASONING_PRESET_ID.to_string()),
        ..Config::default()
    };
    let replies = [
        "<think>\nfoo\n</think>\n\nreply",
        "<think>\nline1\n\nline2\n</think>\n\nreply",
        "<script>\nconst value = 1;\n</script>",
        "<style>\np { color: red; }\n</style>",
    ];
    let messages = [
        (Role::Assistant, replies[0]),
        (Role::Assistant, replies[1]),
        (Role::Assistant, replies[2]),
        (Role::Assistant, replies[3]),
        (Role::Assistant, "<b>\nnative HTML\n</b>"),
    ];
    let (view, visual, _) = open_chat_showing(cx, &server, config, &messages);
    visual.run_until_parked();

    for (index, source) in replies.iter().enumerate() {
        let actual = rendered_text(&view, &visual, index).expect("the reply is rendered");
        // GPUI's rendered text uses one newline for each inter-block gap.
        assert_eq!(actual.trim_end_matches('\n'), source.replace("\n\n", "\n"));
    }
    assert_eq!(
        rendered_text(&view, &visual, replies.len())
            .as_deref()
            .map(str::trim_end),
        Some("native HTML")
    );
}

#[gpui::test]
async fn reasoning_streams_into_a_collapsed_section_above_the_reply(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![
            phase(&["plan", " the answer"]),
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
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| {
            chat.reasoning().contains("plan the answer")
        })
    });
    visual.run_until_parked();

    let toggle = rendered(&mut visual, DRAFT_REASONING_TOGGLE_SELECTOR)
        .expect("the reasoning is offered while it streams");
    assert_eq!(
        rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR),
        None,
        "collapsed by default"
    );
    click(&mut visual, DRAFT_REASONING_TOGGLE_SELECTOR);
    assert!(rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR).is_some());
    let reply = rendered(&mut visual, DRAFT_BODY_SELECTOR).expect("the draft text");
    let expanded = rendered(&mut visual, DRAFT_REASONING_BODY_SELECTOR).expect("the reasoning");
    assert!(toggle.origin.y < expanded.origin.y && expanded.origin.y < reply.origin.y);

    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.trim() == "Done.")
    });
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);
    assert!(
        reasoning_open(&view, &visual, 1),
        "it stays open once the reply is stored"
    );

    assert_eq!(
        stored_messages(&id)[1],
        (
            Role::Assistant,
            "<think>\nplan the answer\n</think>\n\nDone.".to_owned()
        )
    );
    let message = chat_value(&view, &visual, |chat, _| chat.messages()[1].clone());
    assert_eq!(message.reasoning.as_deref(), Some("plan the answer"));
    assert_eq!(message.text, "Done.");
}

#[gpui::test]
async fn the_reasoning_of_a_stopped_reply_stays_open(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["plan\n</think>\n\n", "Do"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.trim() == "Do")
    });
    click(&mut visual, DRAFT_REASONING_TOGGLE_SELECTOR);

    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert!(reasoning_open(&view, &visual, 1));
}

#[gpui::test]
async fn single_line_breaks_stay_visible_and_code_blocks_are_left_as_written(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let stored = "first line\nsecond line\n\nnew paragraph\n```\ncode a\ncode b\n```";
    let (view, visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[(Role::User, "one\ntwo"), (Role::Assistant, stored)],
    );
    visual.run_until_parked();

    assert_eq!(
        rendered_text(&view, &visual, 0)
            .as_deref()
            .map(str::trim_end),
        Some("one\ntwo")
    );
    let reply = rendered_text(&view, &visual, 1).expect("the reply is rendered");
    assert!(reply.contains("first line\nsecond line"), "{reply:?}");
    assert!(reply.contains("code a\ncode b"), "{reply:?}");
    assert_eq!(
        shown_texts(&view, &visual)[1],
        stored,
        "Copy and Raw keep the text as written"
    );
}

#[gpui::test]
async fn a_streaming_reply_keeps_its_single_line_breaks(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["one\n", "two\nthree"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);

    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "one\ntwo\nthree");
    visual.run_until_parked();

    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx))
            .as_deref()
            .map(str::trim_end),
        Some("one\ntwo\nthree")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn text_selected_in_a_streaming_reply_stays_selected_past_a_line_break(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![phase(&["one"]), phase(&["\n"]), phase(&["two"])],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "one");
    visual.run_until_parked();
    let body = rendered(&mut visual, DRAFT_BODY_SELECTOR).expect("the draft renders");
    let first_word = body.origin + point(px(4.), px(6.));
    for click_count in [1, 2] {
        click_at(&mut visual, first_word, click_count);
    }

    stream.release();
    wait_for_draft(&view, &mut visual, "one\n");
    visual.run_until_parked();
    stream.release();
    wait_for_draft(&view, &mut visual, "one\ntwo");
    visual.run_until_parked();
    visual.simulate_keystrokes("secondary-c");

    assert_eq!(
        visual
            .read_from_clipboard()
            .and_then(|copied| copied.text())
            .as_deref(),
        Some("one")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

/// Clicks the first characters of the rendered message `index`, where a message that is only a
/// link has its link text.
fn click_start_of_message(visual: &mut VisualTestContext, index: usize) {
    let body = rendered(visual, leak(body_selector(index))).expect("the message renders");
    visual.simulate_click(body.origin + point(px(4.), px(6.)), Modifiers::none());
    visual.run_until_parked();
}

#[gpui::test]
async fn a_click_opens_a_web_link_and_never_a_file_link(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[
            (Role::User, "[local](file:///etc/passwd)"),
            (Role::Assistant, "[script](javascript:alert(1))"),
            (Role::User, "[share](smb://host/share)"),
            (Role::Assistant, "[site](https://example.com/page)"),
        ],
    );
    visual.run_until_parked();
    assert_eq!(visual.opened_url(), None, "nothing opens without a click");

    for refused in 0..3 {
        click_start_of_message(&mut visual, refused);
        assert_eq!(visual.opened_url(), None, "message {refused}");
    }

    click_start_of_message(&mut visual, 3);

    assert_eq!(
        visual.opened_url().as_deref(),
        Some("https://example.com/page")
    );
}

/// Every link is a Tab stop, so the key must open no more than a click does.
#[gpui::test]
async fn the_keyboard_opens_a_web_link_and_never_a_file_link(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat_showing(
        cx,
        &server,
        Config::default(),
        &[
            (Role::User, "Which site?"),
            (
                Role::Assistant,
                "[local](file:///etc/passwd) [site](https://example.com/page)",
            ),
        ],
    );
    focus_message(&mut visual, 1);
    tab(&mut visual, REPLY_ACTION_STOPS + 1);
    activate_focused(&mut visual);
    assert_eq!(visual.opened_url(), None);
    tab(&mut visual, 1);
    activate_focused(&mut visual);

    assert_eq!(
        visual.opened_url().as_deref(),
        Some("https://example.com/page")
    );
}

/// Where the line of paragraph `index` is drawn in message 1, whose text is `count` paragraphs of
/// one line each.
fn paragraph_line(
    visual: &mut VisualTestContext,
    index: usize,
    count: usize,
) -> std::ops::Range<gpui::Pixels> {
    let body = bounds_of(visual, leak(body_selector(1)));
    let gap_and_line = body.size.height / count as f32;
    let top = body.top() + gap_and_line * index as f32;
    top..top + gap_and_line
}

#[gpui::test]
async fn tab_scrolls_a_long_reply_just_so_far_that_its_link_is_in_view(cx: &mut TestAppContext) {
    const COUNT: usize = 120;
    const LINKS: [usize; 4] = [2, 60, 61, 110];
    let _data_dir = isolated_data_dir();
    let paragraphs: Vec<String> = (0..COUNT)
        .map(|index| match LINKS.iter().position(|&link| link == index) {
            // Code beside a link has the toolkit draw the line in pieces.
            Some(2) => "Run `make`, then [see](https://example.com/2)".to_owned(),
            Some(link) => format!("Line with a [link](https://example.com/{link})"),
            None => "Line".to_owned(),
        })
        .collect();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, "Go on"),
            (Role::Assistant, &paragraphs.join("\n\n")),
        ],
    );
    focus_message(&mut visual, 1);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let start = paragraph_line(&mut visual, 0, COUNT);

    tab(&mut visual, REPLY_ACTION_STOPS + 1);
    assert_eq!(
        paragraph_line(&mut visual, 0, COUNT),
        start,
        "a link in view moves nothing"
    );
    for (link, key, at_the_bottom) in [
        (1, "tab", true),
        (2, "tab", true),
        (3, "tab", true),
        (2, "shift-tab", false),
        (1, "shift-tab", false),
        (0, "shift-tab", false),
    ] {
        keys(&mut visual, key);
        let line = paragraph_line(&mut visual, LINKS[link], COUNT);
        let height = line.end - line.start;
        let off = if at_the_bottom {
            list.bottom() - line.end
        } else {
            line.start - list.top()
        };
        assert!(
            off > -height && off < height,
            "{key} to link {link}: {line:?} is not at the near edge of {list:?}"
        );
        activate_focused(&mut visual);
        assert_eq!(
            visual.opened_url(),
            Some(format!("https://example.com/{link}"))
        );
    }
}

/// Opens a chat of one reply that has `blocks` further apart than fits in the list, and focuses it.
fn open_reply_of(cx: &mut TestAppContext, blocks: &[&str]) -> VisualTestContext {
    let apart = format!("\n\n{}", "Line\n\n".repeat(80));
    let messages = [(Role::Assistant, blocks.join(&apart))];
    let messages = messages
        .each_ref()
        .map(|(role, text)| (*role, text.as_str()));
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);
    focus_message(&mut visual, 0);
    visual
}

#[gpui::test]
async fn tab_shows_each_part_of_a_link_with_code_in_its_text(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let link = "[see `x` now](https://example.com/2)";
    let mut visual = open_reply_of(cx, &["[site](https://example.com/1)", link]);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    press_until_focused(&mut visual, "tab", "site");

    for part in ["see ", "x", " now"] {
        keys(&mut visual, "tab");
        assert_eq!(focused_name(&mut visual).as_deref(), Some(part));
        // It is the last line of the message.
        let text = bounds_of(&mut visual, leak(body_selector(0)));
        assert!(
            text.bottom() <= list.bottom(),
            "{part:?}: {text:?} in {list:?}"
        );
    }
}

#[gpui::test]
async fn tab_shows_a_link_after_a_picture_that_is_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let picture = "[![Logo](https://example.invalid/logo.png)](https://example.com/1)";
    let mut visual = open_reply_of(cx, &[picture, "[end](https://example.com/2)"]);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);

    press_until_focused(&mut visual, "tab", "end");

    let text = bounds_of(&mut visual, leak(body_selector(0)));
    assert!(text.bottom() <= list.bottom(), "{text:?} in {list:?}");
}

#[gpui::test]
async fn tab_shows_each_line_of_a_link_with_a_line_break_in_a_message_with_a_footnote(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let link = "[two\nlines](https://example.com/1)";
    let end = "[end](https://example.com/2)[^1]";
    let mut visual = open_reply_of(cx, &[link, end, "[^1]: A."]);
    let start = bounds_of(&mut visual, leak(body_selector(0)));
    press_until_focused(&mut visual, "tab", "two");

    keys(&mut visual, "tab");
    assert_eq!(focused_name(&mut visual).as_deref(), Some("lines"));
    assert_eq!(bounds_of(&mut visual, leak(body_selector(0))), start);

    keys(&mut visual, "tab");
    assert_eq!(focused_name(&mut visual).as_deref(), Some("end"));
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    let moved = start.top() - bounds_of(&mut visual, leak(body_selector(0))).top();
    assert!(
        moved > list.size.height && moved < start.size.height * 0.6,
        "the list moved by {moved:?} of {start:?}"
    );
}

const FOOTNOTES: [&str; 4] = [
    "One[^1].",
    "Two[^2].",
    "Three[^3].",
    "[^1]: A.\n\n[^2]: B.\n\n[^3]: C.",
];

#[gpui::test]
async fn tab_shows_the_mark_of_a_footnote(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut visual = open_reply_of(cx, &FOOTNOTES);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);

    press_until_focused(&mut visual, "tab", "1");
    let mut last = bounds_of(&mut visual, leak(body_selector(0))).top();
    for mark in ["2", "3"] {
        keys(&mut visual, "tab");
        assert_eq!(focused_name(&mut visual).as_deref(), Some(mark));
        let top = bounds_of(&mut visual, leak(body_selector(0))).top();
        assert!(top < last - list.size.height, "{mark} is shown");
        last = top;
    }
}

#[gpui::test]
async fn tab_leaves_the_link_back_of_a_footnote_in_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut visual = open_reply_of(cx, &FOOTNOTES);
    keys(&mut visual, PANE_FOCUS_KEYS[2]);
    wheel(&mut visual, -10_000.);
    let end = bounds_of(&mut visual, leak(body_selector(0)));

    press_until_focused(&mut visual, "shift-tab", "↩");

    assert_eq!(bounds_of(&mut visual, leak(body_selector(0))), end);
}

#[gpui::test]
async fn tab_shows_a_link_or_copy_clear_of_the_line_that_there_is_no_reply(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let line = "Line\n\n";
    let text = format!(
        "{}[link](https://example.com)\n\n```sh\ncode\n```\n\n{}",
        line.repeat(80),
        line.repeat(80)
    );
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[(Role::User, &text)]);
    focus_message(&mut visual, 0);
    let covers = bounds_of(&mut visual, UNANSWERED_SELECTOR);

    press_until_focused(&mut visual, "tab", "Copy sh code");
    let copy = bounds_of(&mut visual, SHOWN_CODE_COPY_SELECTOR);
    assert!(copy.bottom() <= covers.top(), "{copy:?} over {covers:?}");

    // Under the line, and yet in the list.
    keys(&mut visual, "shift-tab");
    wheel(&mut visual, 30.);
    keys(&mut visual, "tab");
    let copy = bounds_of(&mut visual, SHOWN_CODE_COPY_SELECTOR);
    assert!(copy.bottom() <= covers.top(), "{copy:?} over {covers:?}");
}

#[gpui::test]
async fn tab_shows_a_link_clear_of_the_status_of_a_reply_still_being_written(
    cx: &mut TestAppContext,
) {
    const COUNT: usize = 161;
    let runtime = Runtime::new().expect("test runtime starts");
    let line = "Line\n\n".repeat(COUNT / 2);
    let text = format!("{line}[link](https://example.com)\n\n{line}")
        .trim_end()
        .to_owned();
    let stream = ScriptedStream::start(&runtime, vec![phase(&[&text]), phase(&[" The end."])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, &text);
    focus_message(&mut visual, 1);
    let covers = bounds_of(&mut visual, WRITING_STATUS_SELECTOR);

    press_until_focused(&mut visual, "tab", "link");

    let body = bounds_of(&mut visual, DRAFT_BODY_SELECTOR);
    let link = body.top() + body.size.height * ((COUNT / 2 + 1) as f32 / COUNT as f32);
    assert!(link <= covers.top() + px(8.), "{link:?} over {covers:?}");
    assert!(link > covers.top() - px(60.), "{link:?} over {covers:?}");
    stream.release();
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_link_that_a_reply_still_being_written_draws_anew_leaves_the_focus_on_its_message(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let first = format!("{}See [this](https://example.com", "Line\n\n".repeat(80));
    let stream = ScriptedStream::start(
        &runtime,
        vec![phase(&[&first, ")"]), phase(&[" and more.\n\nThe end."])],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &[]);
    type_message(&mut visual, "Go");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, &format!("{first})"));
    press_until_focused(&mut visual, "shift-tab", "this");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_following()));

    stream.release();
    wait_for_draft(
        &view,
        &mut visual,
        &format!("{first}) and more.\n\nThe end."),
    );
    visual.run_until_parked();

    let focused = focused_name(&mut visual);
    assert!(
        (focused.as_ref()).is_some_and(|name| name.starts_with("Assistant message")),
        "{focused:?}"
    );
    assert!(chat_value(&view, &visual, |chat, _| chat.is_following()
        && chat.is_at_bottom()));
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_streaming_reply_is_shown_the_way_it_will_be_once_stored(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(
        &runtime,
        vec![phase(&["plan", " it"]), phase(&["\n</think>\n\n", "Done."])],
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let config = Config {
        api_url: Some(stream.api_url.clone()),
        ..reasoning_config()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (startup, id) = startup_with_roles(&[]);
    store_rules(&[display_rule(
        r"(?s)<think>.*?</think>\s*",
        "",
        RuleTarget::Assistant,
    )]);
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    type_message(&mut visual, "Why?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| {
            chat.reasoning().contains("plan it")
        })
    });
    visual.run_until_parked();
    assert_eq!(
        rendered(&mut visual, DRAFT_REASONING_TOGGLE_SELECTOR),
        None,
        "the rule hides the thinking while it streams"
    );

    stream.release();
    wait_until(&mut visual, |visual| {
        draft(&view, visual).is_some_and(|text| text.trim() == "Done.")
    });
    visual.run_until_parked();
    let streaming = chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx));
    let badge = leak(display_rules_badge_selector(1));
    click_unsettled(&mut visual, badge);
    assert_eq!(raw_text(&view, &visual, 1), None, "nothing is stored yet");
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);

    let settled = chat_value(&view, &visual, |chat, _| chat.messages()[1].clone());
    assert!(rendered(&mut visual, badge).is_some());
    assert_eq!(settled.reasoning, None);
    assert_eq!(settled.text, "Done.");
    assert_eq!(streaming.as_deref().map(str::trim_end), Some("Done."));
    assert_eq!(
        stored_messages(&id)[1].1,
        "<think>\nplan it\n</think>\n\nDone.",
        "the rule never touched what is stored"
    );
}

#[gpui::test]
async fn a_streaming_reply_has_the_names_filled_in_like_a_stored_one(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Hi {{user}}", ", I am {{char}}"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_chosen_roles(&[], Some(ADA_NAME), Some("Charles"));
    adamantine_config::save(&Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    type_message(&mut visual, "Who are you?");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Hi {{user}}, I am {{char}}");
    visual.run_until_parked();

    let streaming = chat_value(&view, &visual, |chat, cx| chat.rendered_draft_text(cx));
    assert_eq!(
        streaming.as_deref().map(str::trim_end),
        Some("Hi Charles, I am Ada Lovelace")
    );
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        shown_texts(&view, &visual).last().map(String::as_str),
        Some("Hi Charles, I am Ada Lovelace")
    );
}

#[gpui::test]
async fn a_message_being_sent_is_shown_with_the_display_rules_applied(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Noted"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_configured_with_rules(
        cx,
        Config::default(),
        &stream.api_url,
        &[],
        &[display_rule("colour", "color", RuleTarget::User)],
    );

    type_message(&mut visual, "My colour is red");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Noted");

    assert_eq!(shown_texts(&view, &visual), ["My color is red"]);
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        stored_messages(&id)[0],
        (Role::User, "My colour is red".to_owned())
    );
}
