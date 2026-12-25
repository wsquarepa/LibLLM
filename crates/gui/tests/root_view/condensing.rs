//! Condensing a long conversation: the trigger after a reply, a send that condenses first or
//! waits, cancelling, failure with its banner, the unit boundary, the rolling summary, and how
//! the Summary row and the messages above it are shown.

use std::time::Duration;

use adamantine_app::sessions_store;
use adamantine_core::config::Config;
use adamantine_core::files::{FileSummary, build_snapshot_body};
use adamantine_core::session::{Message, Role};
use adamantine_gui::app_view::{
    AppView, FEEDBACK_REPORT_SELECTOR, FeedbackText, LOAN_PROGRESS_SELECTOR,
};
use adamantine_gui::chat_view::{
    ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR, CONDENSE_DETAILS_SELECTOR, CONDENSE_RETRY_SELECTOR,
    DOCKED_BANNER_SELECTOR, EDIT_CANCEL_SELECTOR, EDIT_SAVE_SELECTOR, EDIT_SAVE_WAITS,
    NOT_SENT_DIVIDER_SELECTOR, SAVE_UNSAVED_SELECTOR, STOP_SELECTOR, author_selector,
    body_selector, copy_selector, edit_selector, message_selector, raw_toggle_selector,
    summary_failure_selector, summary_regenerate_selector, summary_toggle_selector,
};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::settings_modal::restore_selector;
use adamantine_storage::db::{Database, SessionChanges, Under};
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use serde_json::json;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use wiremock::matchers::{body_partial_json, body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::background_work::{run_while_held, safety_copy, show_data_security};
use crate::support::*;

const CONDENSING_STATUS: &str = "Condensing the session\u{2026}";
const NOTES_SUMMARY: &str = "The notes list three errands.";

/// The prompts of the file summary requests the server received, oldest first.
fn file_prompts(runtime: &Runtime, server: &MockServer) -> Vec<String> {
    prompts(runtime, server, false)
        .into_iter()
        .filter(|prompt| prompt.starts_with(FILE_REQUEST_START))
        .collect()
}

/// Whether `request` asks for a chat reply.
fn asks_for_a_reply(request: &str) -> bool {
    request.contains(r#""stream":true"#)
}

fn asks_for_a_file_summary(request: &str) -> bool {
    request.contains(FILE_REQUEST_START)
}

fn status(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| {
        chat.drawn_writing_status().map(str::to_owned)
    })
}

fn condense_failure(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, _| {
        chat.condense_failure().map(str::to_owned)
    })
}

#[gpui::test]
async fn a_reply_that_crosses_the_trigger_is_condensed_and_shown_as_a_summary_row(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, &long("story").repeat(3));
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );

    send(&mut visual, "Tell me a story");
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());
    wait_until(&mut visual, |visual| {
        shown_messages(&view, visual).len() == 5
    });

    assert_eq!(
        stored_summaries(&id),
        [(SUMMARY.to_owned(), Some(1), vec![2])]
    );
    let prompt = &prompts(&runtime, &server, false)[0];
    assert!(prompt.contains("User: Hello\nAssistant: Hi\n"), "{prompt}");
    assert!(!prompt.contains("Tell me a story"), "{prompt}");
    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.unsent_count()),
        2,
        "the messages above the summary are not sent"
    );
    focus_message(&mut visual, 1);
    assert_line_stands_between(&mut visual, 1, 2);
}

/// The line that says the messages above it are not sent stands between the rows `above` and
/// `summary`.
fn assert_line_stands_between(visual: &mut VisualTestContext, above: usize, summary: usize) {
    let line = bounds_of(visual, NOT_SENT_DIVIDER_SELECTOR);
    let above = bounds_of(visual, leak(message_selector(above)));
    let summary = bounds_of(visual, leak(message_selector(summary)));
    assert!(
        above.bottom() <= line.top() && line.bottom() <= summary.top(),
        "{above:?} {line:?} {summary:?}"
    );
}

/// Runs one task at a time until a Summary is shown, and checks after each that the last row reads
/// `reply`, which stands in for every frame a user could see.
fn assert_drawn_until_condensed(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    reply: &str,
) {
    for _ in 0..WAIT_STEPS {
        let (drawn, condensed) = chat_value(view, visual, |chat, cx| {
            let last = chat.messages().len() - 1;
            let drawn = chat
                .rendered_draft_text(cx)
                .or_else(|| chat.rendered_text(last, cx));
            (drawn, chat.unsent_count() > 0)
        });
        let drawn = drawn.expect("the row is drawn");
        assert_eq!(drawn.trim_end(), reply, "condensed: {condensed}");
        if !visual.executor().tick() {
            if condensed {
                return;
            }
            std::thread::sleep(WAIT_STEP);
        }
    }
    panic!("no summary was shown within {WAIT_STEPS} steps");
}

#[gpui::test]
async fn the_rows_under_a_new_summary_keep_their_focus_and_text(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    // Longer than the markdown view parses before the next frame.
    let reply = "word ".repeat(1000).trim_end().to_owned();
    let long = long("story");
    let over_the_trigger = [
        (Role::User, long.as_str()),
        (Role::Assistant, &long),
        (Role::User, &long),
        (Role::Assistant, &long),
    ];
    for (condensed_first, stored) in [
        (false, &over_the_trigger[..2]),
        (true, &over_the_trigger[..]),
    ] {
        let held = HeldSummaries::start(&runtime);
        let stream = ScriptedStream::start(&runtime, vec![phase(&[&reply])]);
        let _data_dir = isolated_data_dir();
        let (view, mut visual, _) =
            open_chat_configured(cx, condensing_at(&held), &stream.api_url, stored);
        type_message(&mut visual, "Hello");
        press_enter(&mut visual);
        if condensed_first {
            held.release();
        }
        wait_for_draft(&view, &mut visual, &reply);
        focus_message(&mut visual, stored.len() + 1);
        stream.release();
        if !condensed_first {
            wait_until(&mut visual, |_| !held.prompts().is_empty());
            held.release();
        }

        assert_drawn_until_condensed(&view, &mut visual, &reply);

        let chat = view.read_with(&visual, |view, _| view.chat().clone());
        let focused = visual.update(|window, cx| {
            let chat = chat.read(cx);
            chat.message_focused(chat.messages().len() - 1, window)
        });
        assert!(focused, "condensed first: {condensed_first}");
    }
}

#[gpui::test]
async fn a_summary_put_in_as_the_list_changes_size_scrolls_it_nowhere(cx: &mut TestAppContext) {
    let WaitingSend {
        runtime: _runtime,
        held,
        view,
        mut visual,
        _data_dir,
        ..
    } = WaitingSend::condensing(cx);
    wait_for_idle_chat(&view, &mut visual);
    visual.simulate_resize(size(px(700.), px(500.)));
    focus_message(&mut visual, 1);
    let first = bounds_of(&mut visual, leak(message_selector(0))).top();
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    // The line that says so takes its height from the list, in the frame that first draws the
    // Summary.
    let _server_lost = visual.update(|_, cx| {
        cx.observe(&chat, |chat, cx| {
            if chat.read(cx).unsent_count() > 0 && chat.read(cx).unavailable().is_none() {
                chat.update(cx, |chat, cx| chat.disconnect("No server".to_owned(), cx));
            }
        })
    });

    held.release();
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.unavailable().is_some())
    });

    let now_first = bounds_of(&mut visual, leak(message_selector(0))).top();
    assert_eq!(now_first, first);
}

#[gpui::test]
async fn a_summary_put_in_above_does_not_move_the_reader(cx: &mut TestAppContext) {
    let WaitingSend {
        runtime: _runtime,
        held,
        view,
        mut visual,
        _data_dir,
        ..
    } = WaitingSend::condensing(cx);
    wait_for_idle_chat(&view, &mut visual);
    resize(&mut visual, (700., 400.));
    wheel(&mut visual, 150.);
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_following()));
    let rows = |visual: &mut VisualTestContext, from: usize| {
        let count = chat_value(&view, visual, |chat, _| chat.messages().len());
        (from..count)
            .map(|row| rendered(visual, leak(message_selector(row))))
            .collect::<Vec<_>>()
    };
    let before = rows(&mut visual, 2);
    assert!(before.iter().any(Option::is_some));
    assert_eq!(rows(&mut visual, 0)[..2], [None, None], "out of view");

    held.release();
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.unsent_count() > 0)
    });
    draw_again(&mut visual);

    assert_eq!(rows(&mut visual, 3), before);
}

#[gpui::test]
async fn a_message_changed_before_a_summary_is_put_in_above_it_stays_in_place(
    cx: &mut TestAppContext,
) {
    let WaitingSend {
        runtime: _runtime,
        held,
        view,
        mut visual,
        _data_dir,
        ..
    } = WaitingSend::condensing(cx);
    wait_for_idle_chat(&view, &mut visual);
    visual.simulate_resize(size(px(700.), px(500.)));
    let asked = 2;
    let place = |visual: &mut VisualTestContext, index| {
        bounds_of(visual, leak(author_selector(index))).top()
    };
    focus_message(&mut visual, asked);
    click(&mut visual, leak(raw_toggle_selector(asked)));
    draw_again(&mut visual);
    let before = place(&mut visual, asked);

    held.release();
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.unsent_count() > 0)
    });
    draw_again(&mut visual);

    assert_eq!(shown_texts(&view, &visual)[asked + 1], "Tell me a story");
    assert_eq!(place(&mut visual, asked + 1), before);
}

#[gpui::test]
async fn a_send_during_condensing_waits_and_carries_the_new_summary(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, &long("story").repeat(3));
    let held = HeldSummaries::start(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing_at(&held),
        &mock_backend_url(&server),
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );
    send(&mut visual, "Tell me a story");
    wait_until(&mut visual, |_| {
        stored_messages(&id).len() == 4 && held.prompts().len() == 1
    });

    send(&mut visual, "Another");
    wait_until(&mut visual, |visual| {
        status(&view, visual).as_deref() == Some(CONDENSING_STATUS)
    });

    assert_eq!(
        prompts(&runtime, &server, true).len(),
        1,
        "the send waits for condensing"
    );
    held.release();
    wait_until(&mut visual, |_| prompts(&runtime, &server, true).len() == 2);
    let sent = &prompts(&runtime, &server, true)[1];
    assert!(sent.contains(SUMMARY), "{sent}");
    assert!(!sent.contains("Hello"), "{sent}");
    assert_eq!(stored_summaries(&id)[0].0, SUMMARY);
}

#[gpui::test]
async fn a_send_that_waited_for_condensing_counts_its_own_message_before_it_goes_out(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(&runtime, &server, summary_reply(), None);
    // The branch crosses the trigger only with the message sent next, until it is condensed.
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(|request: &wiremock::Request| {
                let body: serde_json::Value = request.body_json().expect("the request is JSON");
                let content = body["content"].as_str().expect("the content is text");
                let crosses = content.contains("Another") && !content.contains(SUMMARY);
                let tokens = content.len() / 4 + if crosses { 600 } else { 0 };
                ResponseTemplate::new(200).set_body_json(json!({ "tokens": vec![0; tokens] }))
            })
            .mount(&server),
    );
    // Holding the count of the branch as the reply left it keeps the condensing after the reply
    // planning until the next send waits for it.
    let held = HeldReplies::start(&runtime, &server, |request| {
        request.starts_with("POST /tokenize ")
            && request.contains("Fine.")
            && !request.contains("Another")
    });
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (one, two) = (long("one"), long("two"));
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &held.api_url,
        &[(Role::User, &one), (Role::Assistant, &two)],
    );
    wait_for_backend_probe(&view, &mut visual);
    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        stored_messages(&id).len() == 4 && status(&view, visual).is_none()
    });

    send(&mut visual, "Another");
    wait_until(&mut visual, |visual| status(&view, visual).is_some());
    assert_eq!(
        prompts(&runtime, &server, true).len(),
        1,
        "the send waits for the condensing after the reply"
    );
    held.release();
    wait_until(&mut visual, |_| prompts(&runtime, &server, true).len() == 2);

    assert_eq!(
        prompts(&runtime, &server, false).len(),
        1,
        "the send condensed once the condensing it waited for had ended"
    );
    let sent = &prompts(&runtime, &server, true)[1];
    assert!(sent.contains(SUMMARY), "{sent}");
    assert!(!sent.contains("one one"), "{sent}");
}

/// Sends while condensing after a reply waits on its summary, cancels the wait with `cancel`,
/// and checks that the send went out without a summary.
fn cancelling_a_waiting_send_sends_without_a_summary(
    cx: &mut TestAppContext,
    cancel: impl FnOnce(&mut VisualTestContext),
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, &long("story").repeat(3));
    let held = HeldSummaries::start(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing_at(&held),
        &mock_backend_url(&server),
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );
    send(&mut visual, "Tell me a story");
    wait_until(&mut visual, |_| held.prompts().len() == 1);
    send(&mut visual, "Another");
    wait_until(&mut visual, |visual| {
        status(&view, visual).as_deref() == Some(CONDENSING_STATUS)
    });

    cancel(&mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 6);

    assert!(stored_summaries(&id).is_empty(), "no summary is stored");
    let sent = &prompts(&runtime, &server, true)[1];
    assert!(sent.contains("Hello"), "{sent}");
    assert_eq!(condense_failure(&view, &visual), None);
}

#[gpui::test]
async fn stop_while_a_send_waits_cancels_condensing_and_sends(cx: &mut TestAppContext) {
    cancelling_a_waiting_send_sends_without_a_summary(cx, |visual| {
        click(visual, STOP_SELECTOR);
    });
}

#[gpui::test]
async fn escape_while_a_send_waits_cancels_condensing_and_sends(cx: &mut TestAppContext) {
    cancelling_a_waiting_send_sends_without_a_summary(cx, |visual| keys(visual, "escape"));
}

/// A chat whose second message waits for the condensing after the first reply, held on its
/// summary.
struct WaitingSend {
    runtime: Runtime,
    server: MockServer,
    held: HeldSummaries,
    view: Entity<AppView>,
    visual: VisualTestContext,
    id: String,
    _data_dir: TempDir,
}

impl WaitingSend {
    /// Waits with the message "Another".
    fn start(cx: &mut TestAppContext) -> Self {
        let mut waiting = Self::condensing(cx);
        send(&mut waiting.visual, "Another");
        wait_until(&mut waiting.visual, |visual| {
            status(&waiting.view, visual).as_deref() == Some(CONDENSING_STATUS)
        });
        waiting
    }

    /// The chat before the second message, while the summary is asked for.
    fn condensing(cx: &mut TestAppContext) -> Self {
        let runtime = Runtime::new().expect("test runtime starts");
        let server = streaming_backend(&runtime, &long("story").repeat(3));
        let held = HeldSummaries::start(&runtime);
        cx.executor().allow_parking();
        let data_dir = isolated_data_dir();
        let (view, mut visual, id) = open_chat_configured(
            cx,
            condensing_at(&held),
            &mock_backend_url(&server),
            &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
        );
        send(&mut visual, "Tell me a story");
        wait_until(&mut visual, |_| held.prompts().len() == 1);
        Self {
            runtime,
            server,
            held,
            view,
            visual,
            id,
            _data_dir: data_dir,
        }
    }

    /// Opens another session, a fork of this one at its first message.
    fn open_another_session(&mut self) {
        focus_message(&mut self.visual, 0);
        keys(&mut self.visual, "f");
        wait_until(&mut self.visual, |visual| {
            open_id(&self.view, visual).is_some_and(|open| open != self.id)
        });
    }

    /// The message ends the stored branch, and no reply to it was asked for.
    fn assert_stored_and_not_answered(&self) {
        let session = stored_session(&self.id);
        let last = session.tree.branch_path().last().copied();
        assert_eq!(
            last.map(|message| message.content.as_str()),
            Some("Another")
        );
        assert_eq!(
            prompts(&self.runtime, &self.server, true).len(),
            1,
            "no reply is asked for"
        );
    }
}

#[gpui::test]
async fn closing_the_window_while_a_send_waits_stores_its_message(cx: &mut TestAppContext) {
    let mut waiting = WaitingSend::start(cx);

    assert!(
        !waiting.visual.simulate_close(),
        "the window waits for the backup"
    );
    wait_until(&mut waiting.visual, |_| {
        cx.update(|cx| cx.windows().is_empty())
    });

    waiting.assert_stored_and_not_answered();
}

/// Takes a backup point and asks to restore it, up to the button that confirms.
fn ask_for_a_restore(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    show_data_security(visual);
    show_listed_points(view, visual, 1);
    click_unsettled(visual, leak(restore_selector(&point)));
}

#[gpui::test]
async fn a_restore_stops_condensing_which_stores_nothing_in_the_restored_database(
    cx: &mut TestAppContext,
) {
    let mut chat = WaitingSend::condensing(cx);
    let feedback = capture_feedback(cx);
    wait_for_idle_chat(&chat.view, &mut chat.visual);

    ask_for_a_restore(&chat.view, &mut chat.visual);
    click_unsettled(&mut chat.visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&chat.view, &mut chat.visual);
    chat.held.release();
    run_while_held(&mut chat.visual);

    assert!(stored_summaries(&chat.id).is_empty());
    assert_eq!(condense_failure(&chat.view, &chat.visual), None);
    assert!(
        !feedback
            .borrow()
            .iter()
            .any(|shown| matches!(shown, FeedbackText::Report { .. }))
    );

    keys(&mut chat.visual, "escape");
    send(&mut chat.visual, "Another");
    wait_until(&mut chat.visual, |_| !stored_summaries(&chat.id).is_empty());
}

#[gpui::test]
async fn a_restore_waits_for_the_summary_being_stored(cx: &mut TestAppContext) {
    let mut chat = WaitingSend::condensing(cx);
    wait_for_idle_chat(&chat.view, &mut chat.visual);
    ask_for_a_restore(&chat.view, &mut chat.visual);
    let (release, holder) = hold_write_lock();
    chat.held.release();
    // The summary arrives meanwhile, and then waits for the write lock.
    std::thread::sleep(Duration::from_millis(200));
    let database = adamantine_config::data_dir().join("data.db");
    let before = std::fs::read(&database).expect("the database reads");

    click_unsettled(&mut chat.visual, CONFIRM_ACCEPT_SELECTOR);
    run_while_held(&mut chat.visual);
    let waited = rendered(&mut chat.visual, LOAN_PROGRESS_SELECTOR).is_some();
    let unchanged = std::fs::read(&database).expect("the database reads") == before;
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_for_restore(&chat.view, &mut chat.visual);

    assert!(waited, "the restore ended while the summary was stored");
    assert!(unchanged, "the database was replaced under the writer");
    assert!(stored_summaries(&chat.id).is_empty());
    let replaced = sessions_store::open_session(&safety_copy(), &chat.id).expect("it opens");
    let is_summary = |message: &&Message| message.role == Role::Summary;
    assert_eq!(
        replaced
            .tree
            .branch_path()
            .into_iter()
            .filter(is_summary)
            .count(),
        1,
        "the summary was stored before the database was replaced"
    );
}

#[gpui::test]
async fn closing_the_window_during_condensing_does_not_wait_for_the_model(cx: &mut TestAppContext) {
    let mut chat = WaitingSend::condensing(cx);
    wait_for_idle_chat(&chat.view, &mut chat.visual);

    assert!(
        !chat.visual.simulate_close(),
        "the window waits for the backup"
    );
    wait_until(&mut chat.visual, |_| {
        cx.update(|cx| cx.windows().is_empty())
    });

    assert!(stored_summaries(&chat.id).is_empty());
}

#[gpui::test]
async fn closing_the_window_just_after_condensing_ends_stores_the_waiting_message(
    cx: &mut TestAppContext,
) {
    let mut waiting = WaitingSend::start(cx);
    waiting.held.release();
    // Without running a task, so that the close comes while the view has not heard yet that
    // condensing ended.
    while stored_summaries(&waiting.id).is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));

    assert!(
        !waiting.visual.simulate_close(),
        "the window waits for the backup"
    );
    wait_until(&mut waiting.visual, |_| {
        cx.update(|cx| cx.windows().is_empty())
    });

    waiting.assert_stored_and_not_answered();
}

#[gpui::test]
async fn a_stop_while_it_is_counted_whether_condensing_is_due_ends_the_waiting_send(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "tokens": [0] })))
            .mount(&server),
    );
    let counts = HeldReplies::start(&runtime, &server, |request| {
        request.starts_with("POST /tokenize ") && request.contains("Fine.")
    });
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two")];
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &counts.api_url,
        &[(Role::User, &texts[0]), (Role::Assistant, &texts[1])],
    );
    wait_for_backend_probe(&view, &mut visual);
    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        stored_messages(&id).len() == 4 && status(&view, visual).is_none()
    });
    send(&mut visual, "Another");
    wait_until(&mut visual, |visual| {
        status(&view, visual).is_some_and(|line| line != CONDENSING_STATUS)
    });

    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);
    counts.release();

    let stored = stored_messages(&id);
    assert_eq!(stored.last(), Some(&(Role::User, "Another".to_owned())));
    assert_eq!(prompts(&runtime, &server, true).len(), 1);
}

#[gpui::test]
async fn a_stop_while_the_finished_summary_is_stored_lets_the_send_go_on(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    let held = HeldSummaries::start(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing_at(&held),
        &mock_backend_url(&server),
        &[
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );
    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        held.prompts().len() == 1 && status(&view, visual).as_deref() == Some(CONDENSING_STATUS)
    });

    let (release, holder) = hold_write_lock();
    held.release();
    // The summary arrives meanwhile, and then waits for the write lock.
    std::thread::sleep(Duration::from_millis(200));
    keys(&mut visual, "escape");
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(stored_summaries(&id).len(), 1);
    let stored = stored_messages(&id);
    assert_eq!(stored.last(), Some(&(Role::Assistant, "Fine.".to_owned())));
}

#[gpui::test]
async fn opening_another_session_while_a_send_waits_stores_its_message(cx: &mut TestAppContext) {
    let mut waiting = WaitingSend::start(cx);

    waiting.open_another_session();
    wait_until(&mut waiting.visual, |_| {
        stored_messages(&waiting.id).len() == 5
    });

    waiting.assert_stored_and_not_answered();
}

#[gpui::test]
async fn a_quit_from_the_platform_while_a_send_waits_stores_its_message(cx: &mut TestAppContext) {
    let waiting = WaitingSend::start(cx);

    cx.quit();

    waiting.assert_stored_and_not_answered();
}

#[gpui::test]
async fn a_reply_edited_during_condensing_waits_in_its_editor_and_condensing_goes_on(
    cx: &mut TestAppContext,
) {
    let mut waiting = WaitingSend::condensing(cx);
    wait_for_idle_chat(&waiting.view, &mut waiting.visual);
    let editor = |waiting: &WaitingSend| {
        chat_value(&waiting.view, &waiting.visual, |chat, cx| {
            chat.editor_text(cx)
        })
    };

    focus_message(&mut waiting.visual, 1);
    keys(&mut waiting.visual, "e");
    waiting.visual.simulate_input(" there");
    press_enter(&mut waiting.visual);

    assert_eq!(
        chat_note(&waiting.view, &waiting.visual).as_deref(),
        Some(EDIT_SAVE_WAITS)
    );
    assert_eq!(editor(&waiting).as_deref(), Some("Hi there"));
    waiting.held.release();
    wait_until(&mut waiting.visual, |visual| {
        let shown = shown_messages(&waiting.view, visual);
        shown.iter().any(|(role, _)| *role == Role::Summary)
    });
    settle_stored_work(&mut waiting.visual);
    assert_eq!(editor(&waiting).as_deref(), Some("Hi there"));

    press_enter(&mut waiting.visual);
    settle_stored_work(&mut waiting.visual);

    assert_eq!(editor(&waiting), None);
    assert!(stored_messages(&waiting.id).contains(&(Role::Assistant, "Hi there".to_owned())));
}

#[gpui::test]
async fn a_request_made_while_a_send_waits_takes_its_place(cx: &mut TestAppContext) {
    let mut waiting = WaitingSend::start(cx);

    focus_message(&mut waiting.visual, 1);
    keys(&mut waiting.visual, "r");
    waiting.held.release();
    wait_until(&mut waiting.visual, |_| {
        !prompts(&waiting.runtime, &waiting.server, true)
            .split_at(1)
            .1
            .is_empty()
    });
    wait_for_idle_chat(&waiting.view, &mut waiting.visual);

    let asked = prompts(&waiting.runtime, &waiting.server, true);
    assert_eq!(asked.len(), 2, "the waiting send asks for no reply");
    assert!(!asked[1].contains("Another"), "{}", asked[1]);
    assert!(stored_messages(&waiting.id).contains(&(Role::User, "Another".to_owned())));
}

#[gpui::test]
async fn escape_just_after_condensing_ends_stops_the_waiting_send(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, &long("story").repeat(3));
    let held = HeldSummaries::start(&runtime);
    let reply = HeldReplies::start(&runtime, &server, |request| {
        asks_for_a_reply(request) && request.contains("Another")
    });
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing_at(&held),
        &reply.api_url,
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );
    send(&mut visual, "Tell me a story");
    wait_until(&mut visual, |_| held.prompts().len() == 1);
    send(&mut visual, "Another");
    wait_until(&mut visual, |visual| {
        status(&view, visual).as_deref() == Some(CONDENSING_STATUS)
    });

    held.release();
    // One task at a time, so Escape lands as soon as the view has heard that condensing ended. A
    // click would not: the test context runs every task between its mouse down and mouse up.
    while chat_value(&view, &visual, |chat, cx| chat.writing_status(cx)).as_deref()
        == Some(CONDENSING_STATUS)
    {
        if !visual.executor().tick() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);

    let replies = stored_messages(&id)
        .into_iter()
        .filter(|(role, _)| *role == Role::Assistant)
        .count();
    assert_eq!(replies, 2, "the stopped send stores no reply");
    assert_eq!(stored_summaries(&id).len(), 1);
}

#[gpui::test]
async fn the_condensing_retry_says_why_it_waits(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    summaries(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("summarizer down"),
        None,
    );
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .and(body_partial_json(json!({ "stream": true })))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(600)))
            .mount(&server),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (first, second) = (long("one"), long("two"));
    let (third, fourth) = (long("three"), long("four"));
    let (view, mut visual, _) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::User, &first),
            (Role::Assistant, &second),
            (Role::User, &third),
            (Role::Assistant, &fourth),
        ],
    );

    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        condense_failure(&view, visual).is_some()
    });

    let waits = "Wait for the reply, or press Esc to stop it.";
    let retry = ("Retry".to_owned(), waits.to_owned());
    let buttons = spoken(&mut visual, "Button");
    assert!(buttons.contains(&retry), "{buttons:?}");
    keys(&mut visual, "escape");
    wait_for_idle_chat(&view, &mut visual);

    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    chat.update(&mut visual, |chat, cx| {
        chat.disconnect("The settings are not readable.".to_owned(), cx);
    });
    let failure = condense_failure(&view, &visual);
    assert!(failure.is_some());
    let retry = (
        "Retry".to_owned(),
        "The settings are not readable.".to_owned(),
    );
    let buttons = spoken(&mut visual, "Button");
    assert!(buttons.contains(&retry), "{buttons:?}");
    click(&mut visual, CONDENSE_RETRY_SELECTOR);
    assert_eq!(condense_failure(&view, &visual), failure);
}

#[gpui::test]
async fn a_failed_condensing_lets_the_send_through_and_offers_retry_and_details(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("summarizer down"),
        Some(2),
    );
    summaries(&runtime, &server, summary_reply(), None);
    let feedback = capture_feedback(cx);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (first, second) = (long("one"), long("two"));
    let (third, fourth) = (long("three"), long("four"));
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::User, &first),
            (Role::Assistant, &second),
            (Role::User, &third),
            (Role::Assistant, &fourth),
        ],
    );

    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| {
        prompts(&runtime, &server, false).len() == 2
    });
    wait_until(&mut visual, |visual| {
        condense_failure(&view, visual).is_some()
    });

    assert_eq!(stored_messages(&id).len(), 6, "the send went through");
    assert!(stored_summaries(&id).is_empty());
    let banner = rendered(&mut visual, DOCKED_BANNER_SELECTOR);
    assert!(banner.is_some(), "the docked banner shows");
    let failure = condense_failure(&view, &visual).expect("a failure is shown");
    assert_eq!(failure, "The server failed: summarizer down.");
    click(&mut visual, CONDENSE_DETAILS_SELECTOR);
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    let status = format!(
        "The server failed: summarizer down.\nHTTP status 500 from {}/completions",
        mock_backend_url(&server)
    );
    assert_report_text(&feedback, "The session could not be condensed", &[&status]);
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    click(&mut visual, CONDENSE_RETRY_SELECTOR);
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());
    wait_until(&mut visual, |visual| {
        condense_failure(&view, visual).is_none()
    });
    assert_eq!(rendered(&mut visual, CONDENSE_RETRY_SELECTOR), None);
}

#[gpui::test]
async fn a_prompt_that_cannot_be_counted_after_a_reply_shows_no_condensing_failure(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let reply = long("story");
    let server = streaming_backend(&runtime, &reply);
    summaries(&runtime, &server, summary_reply(), None);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(|request: &wiremock::Request| {
                let body: serde_json::Value = request.body_json().expect("the request is JSON");
                let content = body["content"].as_str().expect("the content is text");
                if content.contains("story story") {
                    ResponseTemplate::new(500).set_body_string("tokenizer down")
                } else {
                    ResponseTemplate::new(200)
                        .set_body_json(json!({ "tokens": vec![0; content.len() / 4] }))
                }
            })
            .mount(&server),
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );
    wait_for_backend_probe(&view, &mut visual);

    send(&mut visual, "Tell me a story");
    wait_until(&mut visual, |visual| {
        stored_messages(&id).len() == 4 && status(&view, visual).is_none()
    });
    // A send waits for the condensing that the reply started, so once it has gone out that
    // condensing has ended.
    send(&mut visual, "Another");
    wait_until(&mut visual, |_| prompts(&runtime, &server, true).len() == 2);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(condense_failure(&view, &visual), None);
    assert!(
        prompts(&runtime, &server, false).is_empty(),
        "no summary was asked for"
    );
}

#[gpui::test]
async fn an_unsaved_reply_waits_for_a_retried_condensing_before_it_is_saved(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("summarizer down"),
        None,
    );
    let held = HeldSummaries::start(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    db.execute_batch(
        "CREATE TRIGGER refuse_replies BEFORE INSERT ON messages WHEN NEW.role = 'assistant'
         BEGIN SELECT RAISE(ABORT, 'injected reply failure'); END;",
    )
    .expect("the trigger is created");
    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        condense_failure(&view, visual).is_some()
            && chat_value(&view, visual, |chat, _| chat.is_draft_unsaved())
    });
    db.execute_batch("DROP TRIGGER refuse_replies;")
        .expect("the trigger is dropped");
    let mut config = condensing_at(&held);
    config.api_url = Some(mock_backend_url(&server));
    adamantine_config::save(&config).expect("config is saved");

    click(&mut visual, CONDENSE_RETRY_SELECTOR);
    wait_until(&mut visual, |_| held.prompts().len() == 1);
    click(&mut visual, SAVE_UNSAVED_SELECTOR);
    held.release();
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());

    assert!(
        chat_value(&view, &visual, |chat, _| chat.is_draft_unsaved()),
        "Save does nothing while condensing runs"
    );
    assert_eq!(stored_messages(&id).len(), 6, "only the summary was stored");
    // Save is disabled until the view has heard that condensing ended, and then shows the summary.
    wait_until(&mut visual, |visual| {
        shown_messages(&view, visual).len() == 6
    });
    click(&mut visual, SAVE_UNSAVED_SELECTOR);
    wait_until(&mut visual, |visual| {
        !chat_value(&view, visual, |chat, _| chat.is_draft_unsaved())
    });
    assert_eq!(
        stored_messages(&id).last(),
        Some(&(Role::Assistant, "Fine.".to_owned()))
    );
}

#[gpui::test]
async fn while_a_reply_streams_condensing_cannot_be_retried_and_stop_stops_the_reply(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    let held = HeldReplies::start(&runtime, &server, asks_for_a_reply);
    summaries(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("summarizer down"),
        Some(1),
    );
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &held.api_url,
        &[
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );
    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        condense_failure(&view, visual).is_some() && prompts(&runtime, &server, true).len() == 1
    });

    click(&mut visual, CONDENSE_RETRY_SELECTOR);
    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        prompts(&runtime, &server, false).len(),
        1,
        "Retry asks for no summary while the reply streams"
    );
    assert!(stored_summaries(&id).is_empty());
    assert_eq!(
        stored_messages(&id).len(),
        5,
        "only the sent message is stored"
    );
}

#[gpui::test]
async fn retrying_a_reply_over_the_trigger_condenses_the_branch_above_it_first(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let mut config = condensing();
    config.summarization.keep_last = 1;
    let (view, mut visual, id) = open_chat_configured(
        cx,
        config,
        &mock_backend_url(&server),
        &[
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );

    submit(&mut visual, "/retry");
    wait_until(&mut visual, |_| stored_messages(&id).len() == 6);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_summaries(&id),
        [(SUMMARY.to_owned(), Some(0), vec![1])],
        "the summary stands in for the oldest message of the branch the retry answers"
    );
    let summarized = &prompts(&runtime, &server, false)[0];
    assert!(!summarized.contains("four"), "{summarized}");
    let sent = &prompts(&runtime, &server, true)[0];
    assert!(
        sent.contains(SUMMARY),
        "the retry carries the summary: {sent}"
    );
    assert!(!sent.contains("one one"), "{sent}");
}

#[gpui::test]
async fn continuing_a_reply_over_the_trigger_condenses_first(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );

    submit(&mut visual, "/continue");
    wait_until(&mut visual, |_| prompts(&runtime, &server, true).len() == 1);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_summaries(&id),
        [(SUMMARY.to_owned(), Some(1), vec![2])],
        "the summary stands in for the oldest unit of the branch the reply continues"
    );
    let summarized = &prompts(&runtime, &server, false)[0];
    assert!(summarized.contains("one one"), "{summarized}");
    assert!(!summarized.contains("three three"), "{summarized}");
    let sent = &prompts(&runtime, &server, true)[0];
    assert!(
        sent.contains(SUMMARY),
        "the continuation carries the summary: {sent}"
    );
    assert!(!sent.contains("one one"), "{sent}");
    assert!(sent.contains("four four"), "{sent}");
}

#[gpui::test]
async fn a_send_over_the_trigger_condenses_first_without_splitting_a_message_from_its_files(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (first, second, fifth) = (long("one"), long("two"), long("five"));
    let snapshot = build_snapshot_body("notes.txt", "NOTES TEXT");
    let (_view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::User, &first),
            (Role::Assistant, &second),
            (Role::System, &snapshot),
            (Role::User, "About the file"),
            (Role::Assistant, &fifth),
        ],
    );

    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| stored_messages(&id).len() == 8);

    assert_eq!(
        stored_summaries(&id),
        [(SUMMARY.to_owned(), Some(1), vec![2])],
        "the summary sits above the file snapshot of the kept user message"
    );
    let sent = &prompts(&runtime, &server, true)[0];
    assert!(
        sent.contains(SUMMARY),
        "the send carries the summary: {sent}"
    );
    assert!(
        sent.contains("NOTES TEXT"),
        "the kept file is sent whole: {sent}"
    );
}

#[gpui::test]
async fn a_send_whose_files_alone_cross_the_trigger_condenses_first(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 0);
    stream_replies(&runtime, &server, "Fine.");
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::User, "Hello"),
            (Role::Assistant, "Hi"),
            (Role::User, "How are you"),
            (Role::Assistant, "Well"),
        ],
    );
    wait_for_strip_reading(&view, &mut visual, "0 / 2,048 tokens");
    // The tokenizer counts only the file's words, 700 of a 614-token trigger.
    let words = format!("{COUNTED_WORD} ").repeat(700);
    let (_files, paths) = files_on_disk(&[("zebras.txt", &words)]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("700 tokens"))
    });

    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| {
        !prompts(&runtime, &server, true).is_empty()
    });

    let sent = &prompts(&runtime, &server, true)[0];
    assert!(
        sent.contains(SUMMARY),
        "the send is condensed first because of its file: {sent}"
    );
    assert!(!sent.contains("Hello"), "{sent}");
}

#[gpui::test]
async fn a_refused_send_puts_its_files_back_first_and_under_the_cap(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 0);
    stream_replies(&runtime, &server, "Fine.");
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let words = format!("{COUNTED_WORD} ").repeat(700);
    let mut config = Config::default();
    config.files.per_message_bytes = words.len() + 5;
    let (view, mut visual, _) = open_chat_configured(cx, config, &mock_backend_url(&server), &[]);
    wait_for_backend_probe(&view, &mut visual);
    let (_files, paths) = files_on_disk(&[("zebras.txt", &words), ("notes.md", "NOTES TEXT")]);
    attach(&mut visual, &paths[..1]);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("700 tokens"))
    });
    let (release, holder) = hold_write_lock_then(refusing_message("Go on"));
    send(&mut visual, "Go on");
    attach(&mut visual, &paths[1..]);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("tokens"))
    });
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");

    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    let names: Vec<String> = thumbnails(&view, &visual)
        .iter()
        .map(|label| label.split(", ").next().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(
        names,
        ["zebras.txt"],
        "the sent file goes back first and the file attached meanwhile no longer fits"
    );
    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.attach_refusals()),
        [format!(
            "Attachments would total {} B; the limit per message is {} B",
            words.len() + 10,
            words.len() + 5
        )]
    );
}

#[gpui::test]
async fn a_second_condensing_sends_the_previous_summary(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (_view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::User, "An ancient question"),
            (Role::Summary, "Earlier, they met."),
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );

    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| stored_summaries(&id).len() == 2);

    let prompt = &prompts(&runtime, &server, false)[0];
    assert!(
        prompt.contains("Previous summary: Earlier, they met.\nUser: one"),
        "{prompt}"
    );
    assert!(!prompt.contains("ancient"), "{prompt}");
}

#[gpui::test]
async fn with_condensing_off_nothing_is_condensed(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, &long("story").repeat(3));
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let mut config = condensing();
    config.summarization.enabled = false;
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (view, mut visual, id) = open_chat_configured(
        cx,
        config,
        &mock_backend_url(&server),
        &[
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );

    send(&mut visual, "Go on");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(stored_messages(&id).len(), 6);
    assert!(stored_summaries(&id).is_empty());
    assert!(prompts(&runtime, &server, false).is_empty());
    let sent = &prompts(&runtime, &server, true)[0];
    assert!(sent.contains("one one"), "nothing is condensed: {sent}");
}

#[gpui::test]
async fn the_line_over_what_is_not_sent_stands_above_the_last_summary_only(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, "One"),
            (Role::Assistant, "Two"),
            (Role::Summary, "They counted."),
            (Role::User, "Three"),
            (Role::Assistant, "Four"),
            (Role::Summary, "They counted on."),
            (Role::User, "Five"),
        ],
    );

    assert_line_stands_between(&mut visual, 4, 5);
}

#[gpui::test]
async fn the_summary_row_is_announced_collapsed_and_expandable(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let summary = "They met at the harbour. ".repeat(400);
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, "Old question"),
            (Role::Assistant, "Old answer"),
            (Role::Summary, &summary),
            (Role::User, "New question"),
            (Role::System, "Be terse."),
        ],
    );
    draw_next_frame(&mut visual);
    let label = |visual: &VisualTestContext, index| {
        view.read_with(visual, |view, cx| view.chat().read(cx).row_label(index, cx))
    };

    assert_eq!(label(&visual, 2).as_deref(), Some("Summary"));
    assert_eq!(label(&visual, 4).as_deref(), Some("System message"));
    assert_eq!(label(&visual, 3).as_deref(), Some("User message by You"));
    assert_eq!(chat_value(&view, &visual, |chat, _| chat.unsent_count()), 2);
    let collapsed = rendered(&mut visual, leak(body_selector(2))).expect("the summary renders");

    click(&mut visual, leak(summary_toggle_selector(2)));
    draw_again(&mut visual);

    assert!(chat_value(&view, &visual, |chat, _| chat.is_summary_expanded(2)));

    let expanded = rendered(&mut visual, leak(body_selector(2))).expect("the summary renders");
    assert!(
        expanded.size.height > collapsed.size.height * 2.,
        "collapsed {collapsed:?}, expanded {expanded:?}"
    );
}

#[gpui::test]
async fn a_summary_that_fits_in_two_lines_offers_no_toggle(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, "Old question"),
            (Role::Summary, "They met."),
            (Role::User, "New question"),
            (Role::Summary, &"They met at the harbour. ".repeat(400)),
            (Role::User, "Newer question"),
        ],
    );

    draw_next_frame(&mut visual);

    assert!(!chat_value(&view, &visual, |chat, _| chat.is_summary_cut(1)));
    assert_eq!(
        rendered(&mut visual, leak(summary_toggle_selector(1))),
        None
    );
    assert!(chat_value(&view, &visual, |chat, _| chat.is_summary_cut(3)));
    assert!(rendered(&mut visual, leak(summary_toggle_selector(3))).is_some());
}

#[gpui::test]
async fn cancelling_a_summary_edit_leaves_the_summary_unchanged(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::User, "Old question"),
            (Role::Summary, SUMMARY),
            (Role::User, "New question"),
        ],
    );

    click(&mut visual, leak(edit_selector(1)));
    visual.simulate_input(" Discard this.");
    assert!(chat_value(&view, &visual, |chat, cx| {
        chat.editor_text(cx)
            .is_some_and(|text| text.ends_with("Discard this."))
    }));
    click(&mut visual, EDIT_CANCEL_SELECTOR);

    assert_eq!(shown_texts(&view, &visual)[1], SUMMARY);
    assert_eq!(
        stored_summaries(&id),
        [(SUMMARY.to_owned(), Some(0), vec![2])]
    );
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_editing()));
}

#[gpui::test]
async fn editing_a_summary_in_place_sends_the_edited_text_on_the_next_turn(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[
            (Role::User, "Old question"),
            (Role::Summary, SUMMARY),
            (Role::Assistant, "Kept reply"),
        ],
    );
    let before = stored_session(&id);

    click(&mut visual, leak(copy_selector(1)));
    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(SUMMARY));
    focus_message(&mut visual, 1);
    visual.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);
    let copied = visual.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(SUMMARY));
    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 2);
    visual.simulate_input(" Corrected.");
    click(&mut visual, EDIT_SAVE_SELECTOR);
    let edited = format!("{SUMMARY} Corrected.");
    wait_until(&mut visual, |visual| {
        shown_texts(&view, visual)[1] == edited
    });

    let after = stored_session(&id);
    assert_eq!(after.tree.node_count(), before.tree.node_count());
    assert_eq!(after.tree.head(), before.tree.head());
    assert_eq!(
        after.tree.preferred_child_map(),
        before.tree.preferred_child_map()
    );
    assert_eq!(stored_summaries(&id), [(edited.clone(), Some(0), vec![2])]);

    send(&mut visual, "Go on");
    wait_for_idle_chat(&view, &mut visual);
    let sent = &prompts(&runtime, &server, true)[0];
    assert!(sent.contains(&edited), "{sent}");
    assert!(!sent.contains("Old question"), "{sent}");
}

#[gpui::test]
async fn regenerating_a_summary_reuses_its_range_and_a_waiting_send_sees_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    let held = HeldSummaries::start(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let mut config = condensing_at(&held);
    config.summarization.enabled = false;
    let (view, mut visual, id) = open_chat_configured(
        cx,
        config,
        &mock_backend_url(&server),
        &[
            (Role::User, "Ancient question"),
            (Role::Summary, "Previous text"),
            (Role::User, "Covered question"),
            (Role::Assistant, "Covered answer"),
            (Role::Summary, "Old summary text"),
            (Role::User, "Kept question"),
        ],
    );

    focus_message(&mut visual, 4);
    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 3);
    wait_until(&mut visual, |_| held.prompts().len() == 1);
    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        status(&view, visual).as_deref() == Some(CONDENSING_STATUS)
    });
    assert!(prompts(&runtime, &server, true).is_empty());

    held.release();
    wait_until(&mut visual, |_| prompts(&runtime, &server, true).len() == 1);
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(
        stored_summaries(&id),
        [
            ("Previous text".to_owned(), Some(0), vec![2]),
            (SUMMARY.to_owned(), Some(3), vec![5]),
        ]
    );
    let summary = stored_session(&id);
    assert_eq!(&summary.tree.node(4).unwrap().message.content, SUMMARY);
    let requests = held.prompts();
    assert_eq!(requests.len(), 1);
    let regenerated = &requests[0];
    assert!(
        regenerated.contains(
            "Previous summary: Previous text\nUser: Covered question\nAssistant: Covered answer"
        ),
        "{regenerated}"
    );
    for excluded in [
        "Ancient question",
        "Old summary text",
        "Kept question",
        "Go on",
    ] {
        assert!(!regenerated.contains(excluded), "{regenerated}");
    }
    let sent = &prompts(&runtime, &server, true)[0];
    assert!(sent.contains(SUMMARY), "{sent}");
    assert!(!sent.contains("Old summary text"), "{sent}");
    assert_eq!(shown_texts(&view, &visual)[4], SUMMARY);
}

#[gpui::test]
async fn a_failed_summary_regeneration_keeps_the_text_and_reports_on_its_row(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("summarizer down"),
        None,
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[
            (Role::User, "Covered question"),
            (Role::Summary, SUMMARY),
            (Role::User, "Kept question"),
        ],
    );

    click(&mut visual, leak(summary_regenerate_selector(1)));
    let failure = leak(summary_failure_selector(1));
    wait_until(&mut visual, |visual| rendered(visual, failure).is_some());

    assert_eq!(shown_texts(&view, &visual)[1], SUMMARY);
    assert_eq!(
        stored_summaries(&id),
        [(SUMMARY.to_owned(), Some(0), vec![2])]
    );
    assert_eq!(rendered(&mut visual, DOCKED_BANNER_SELECTOR), None);
    assert!(condense_failure(&view, &visual).is_none());
}

#[gpui::test]
async fn a_failed_summary_regeneration_moves_no_message_and_its_details_stay_in_reach(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("summarizer down"),
        None,
    );
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for (width, height) in [(1200., 800.), NARROWEST] {
        let _data_dir = isolated_data_dir();
        let (_view, mut visual, _) = open_chat(
            cx,
            &mock_backend_url(&server),
            &[
                (Role::User, "Covered question"),
                (Role::Summary, SUMMARY),
                (Role::User, "Kept question"),
            ],
        );
        visual.simulate_resize(size(px(width), px(height)));
        focus_message(&mut visual, 1);
        let places = |visual: &mut VisualTestContext| {
            [0, 1, 2].map(|index| rendered(visual, leak(message_selector(index))))
        };
        let before = places(&mut visual);
        let row = before[1].expect("the summary is in view");

        click(&mut visual, leak(summary_regenerate_selector(1)));
        let failure = summary_failure_selector(1);
        wait_until(&mut visual, |visual| {
            rendered(visual, leak(failure.clone())).is_some()
        });

        assert_eq!(places(&mut visual), before, "at {width}x{height}");
        let line = bounds_of(&mut visual, leak(failure.clone()));
        let summary = bounds_of(&mut visual, leak(body_selector(1)));
        assert!(summary.bottom() <= line.top() && line.bottom() <= row.bottom());
        assert_eq!(line.size.width, summary.size.width);
        let alerts = spoken(&mut visual, "Alert");
        assert_eq!(
            alerts,
            [(
                "Not regenerated. The server failed: summarizer down.".to_owned(),
                String::new()
            )]
        );
        click(&mut visual, leak(format!("{failure}-details")));
        assert_report_text(
            &feedback,
            "The summary could not be regenerated",
            &["The server failed: summarizer down.\nHTTP status 500 from "],
        );
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
    }
}

#[gpui::test]
async fn regenerate_says_that_it_waits_for_the_condensing_under_way(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(&runtime, &server, summary_reply(), None);
    let held = HeldReplies::start(&runtime, &server, |request| {
        request.contains("/completions")
    });
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        &held.api_url,
        &[
            (Role::User, "Covered question"),
            (Role::Summary, SUMMARY),
            (Role::User, "Kept question"),
        ],
    );
    let regenerate = leak(summary_regenerate_selector(1));

    click(&mut visual, regenerate);
    hover(&mut visual, leak(message_selector(1)));
    hover(&mut visual, regenerate);
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();

    assert!(rendered(&mut visual, "Wait for condensing to finish.").is_some());
    held.release();
}

#[gpui::test]
async fn editing_a_summary_whose_regeneration_failed_clears_the_failure(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(
        &runtime,
        &server,
        ResponseTemplate::new(500).set_body_string("summarizer down"),
        None,
    );
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[
            (Role::User, "Covered question"),
            (Role::Summary, SUMMARY),
            (Role::User, "Kept question"),
        ],
    );
    click(&mut visual, leak(summary_regenerate_selector(1)));
    let failure = leak(summary_failure_selector(1));
    wait_until(&mut visual, |visual| rendered(visual, failure).is_some());

    click(&mut visual, leak(edit_selector(1)));
    visual.simulate_input(" Corrected.");
    click(&mut visual, EDIT_SAVE_SELECTOR);
    let edited = format!("{SUMMARY} Corrected.");
    wait_until(&mut visual, |visual| {
        shown_texts(&view, visual)[1] == edited
    });

    draw_again(&mut visual);
    assert_eq!(rendered(&mut visual, failure), None);
}

#[gpui::test]
async fn enter_in_a_summary_editor_while_a_reply_streams_says_why_it_is_not_saved(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &stream.api_url,
        &[
            (Role::User, "Covered question"),
            (Role::Summary, SUMMARY),
            (Role::User, "Kept question"),
        ],
    );
    send(&mut visual, "Go on");
    wait_for_draft(&view, &mut visual, "Half a");

    click(&mut visual, leak(edit_selector(1)));
    visual.simulate_input(" Corrected.");
    keys(&mut visual, "enter");

    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.note().map(str::to_owned)),
        Some(EDIT_SAVE_WAITS.to_owned())
    );
    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing()));
    assert_eq!(stored_summaries(&id)[0].0, SUMMARY);
}

#[gpui::test]
async fn the_condensing_request_carries_each_files_summary_in_place_of_its_file_snapshot(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    file_summaries(&runtime, &server, file_summary_reply(NOTES_SUMMARY), None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let snapshot = build_snapshot_body("notes.txt", "NOTES TEXT");
    let (_view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::System, &snapshot),
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );

    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());

    let files = file_prompts(&runtime, &server);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].contains("NOTES TEXT"), "{}", files[0]);
    let prompt = &conversation_prompts(&runtime, &server)[0];
    assert!(
        prompt.contains(&format!(
            "The user attached a file \"notes.txt\". Summary of its contents:\n{NOTES_SUMMARY}"
        )),
        "{prompt}"
    );
    assert!(!prompt.contains("NOTES TEXT"), "{prompt}");
}

/// The file summary prompts the server received that hold `text`.
fn file_prompts_for(runtime: &Runtime, server: &MockServer, text: &str) -> usize {
    file_prompts(runtime, server)
        .iter()
        .filter(|prompt| prompt.contains(text))
        .count()
}

fn unavailable(name: &str) -> String {
    format!("The user attached a file \"{name}\"; summary unavailable.")
}

#[gpui::test]
async fn no_file_summary_is_asked_for_before_condensing_needs_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    file_summaries(&runtime, &server, file_summary_reply(NOTES_SUMMARY), None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let snapshot = build_snapshot_body("notes.txt", "NOTES TEXT");
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[(Role::System, &snapshot), (Role::User, "About the file")],
    );

    send(&mut visual, "And?");
    wait_until(&mut visual, |_| stored_messages(&id).len() == 4);
    wait_for_idle_chat(&view, &mut visual);

    assert!(prompts(&runtime, &server, false).is_empty());
    assert_eq!(stored_file_summary(&id, "NOTES TEXT"), None);
}

#[gpui::test]
async fn a_failed_or_empty_file_summary_is_condensed_as_unavailable_and_keeps_its_reason(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .and(body_string_contains("ALPHA TEXT"))
            .respond_with(ResponseTemplate::new(500).set_body_string("model crashed"))
            .with_priority(1)
            .mount(&server),
    );
    file_summaries(&runtime, &server, file_summary_reply(" \n "), None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (alpha, beta) = (
        build_snapshot_body("alpha.txt", "ALPHA TEXT"),
        build_snapshot_body("beta.txt", "BETA TEXT"),
    );
    let (_view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::System, &alpha),
            (Role::System, &beta),
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );

    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());

    assert_eq!(
        file_prompts_for(&runtime, &server, "ALPHA TEXT"),
        3,
        "a failed request is retried twice"
    );
    let prompt = &conversation_prompts(&runtime, &server)[0];
    assert!(prompt.contains(&unavailable("alpha.txt")), "{prompt}");
    assert!(prompt.contains(&unavailable("beta.txt")), "{prompt}");
    let Some(FileSummary::Failed(reason)) = stored_file_summary(&id, "ALPHA TEXT") else {
        panic!("the reason is stored");
    };
    assert!(
        reason.contains("500") && reason.contains("model crashed"),
        "{reason}"
    );
    assert_eq!(
        stored_file_summary(&id, "BETA TEXT"),
        Some(FileSummary::Failed(
            "The summary came back empty".to_owned()
        ))
    );
}

#[gpui::test]
async fn a_file_too_large_to_summarize_is_failed_without_a_request(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    file_summaries(&runtime, &server, file_summary_reply(NOTES_SUMMARY), None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    // About 1640 estimated tokens: within the 2048-token context limit, so it is attached, but
    // over the 1504 a summary request leaves it beside its 512-token reply and 32-token pad.
    let bulk = "bulk ".repeat(1080);
    let snapshot = build_snapshot_body("bulk.txt", &bulk);
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (_view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::System, &snapshot),
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );

    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());

    assert!(file_prompts(&runtime, &server).is_empty());
    assert_eq!(
        stored_file_summary(&id, &bulk),
        Some(FileSummary::Failed("Too large to summarize".to_owned()))
    );
    let prompt = &conversation_prompts(&runtime, &server)[0];
    assert!(prompt.contains(&unavailable("bulk.txt")), "{prompt}");
}

/// Closes the window and drops the view, which releases the data directory's writer lock.
fn close_window(view: Entity<AppView>, mut visual: VisualTestContext, cx: &mut TestAppContext) {
    visual.update(|window, _| window.remove_window());
    visual.run_until_parked();
    drop(visual);
    drop(view);
    cx.update(|_| ());
}

/// Appends `messages` to the branch of session `id` below its head.
fn append_stored(id: &str, messages: &[(Role, &str)]) {
    let mut db = stored_database();
    for (role, text) in messages {
        let message = Message::new(*role, (*text).to_owned());
        db.append_message(id, Under::Head, &[], &message, &SessionChanges::default())
            .expect("the message is stored");
    }
}

#[gpui::test]
async fn identical_file_content_is_summarized_once_per_session_across_a_restart(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    file_summaries(&runtime, &server, file_summary_reply(NOTES_SUMMARY), None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (notes, copy) = (
        build_snapshot_body("notes.txt", "NOTES TEXT"),
        build_snapshot_body("copy.txt", "NOTES TEXT"),
    );
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::System, &notes),
            (Role::User, "Read this"),
            (Role::Assistant, "Done"),
            (Role::System, &copy),
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );
    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| stored_messages(&id).len() == 11);
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(file_prompts(&runtime, &server).len(), 1);
    let first = &conversation_prompts(&runtime, &server)[0];
    assert_eq!(first.matches(NOTES_SUMMARY).count(), 2, "{first}");
    close_window(view, visual, cx);
    append_stored(
        &id,
        &[
            (Role::System, &notes),
            (Role::User, &long("five")),
            (Role::Assistant, &long("six")),
            (Role::User, &long("seven")),
            (Role::Assistant, &long("eight")),
        ],
    );

    let (view, mut visual) = relaunch(cx);
    assert_eq!(open_id(&view, &visual), Some(id.clone()));
    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| stored_summaries(&id).len() == 2);

    assert_eq!(
        file_prompts(&runtime, &server).len(),
        1,
        "the stored summary is used"
    );
    let second = &conversation_prompts(&runtime, &server)[1];
    assert!(second.contains(NOTES_SUMMARY), "{second}");
}

#[gpui::test]
async fn cancelling_condensing_stores_no_file_summary_and_the_next_makes_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    let held = HeldReplies::start(&runtime, &server, |request| {
        asks_for_a_reply(request) || asks_for_a_file_summary(request)
    });
    file_summaries(&runtime, &server, file_summary_reply(NOTES_SUMMARY), None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let snapshot = build_snapshot_body("notes.txt", "NOTES TEXT");
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &held.api_url,
        &[
            (Role::System, &snapshot),
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );
    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        status(&view, visual).as_deref() == Some(CONDENSING_STATUS)
            && !file_prompts(&runtime, &server).is_empty()
    });

    click(&mut visual, STOP_SELECTOR);
    wait_until(&mut visual, |_| prompts(&runtime, &server, true).len() == 1);

    assert_eq!(
        stored_file_summary(&id, "NOTES TEXT"),
        None,
        "the cancelled summary leaves nothing"
    );
    assert!(stored_summaries(&id).is_empty());
    held.release();
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());
    assert_eq!(
        file_prompts(&runtime, &server).len(),
        2,
        "it is asked for again"
    );
    assert_eq!(
        stored_file_summary(&id, "NOTES TEXT"),
        Some(done(NOTES_SUMMARY))
    );
}

#[gpui::test]
async fn a_fork_carries_the_file_summaries_so_it_asks_for_none_again(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    file_summaries(&runtime, &server, file_summary_reply(NOTES_SUMMARY), None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let mut config = condensing();
    config.summarization.keep_last = 1;
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let snapshot = build_snapshot_body("notes.txt", "NOTES TEXT");
    let (view, mut visual, id) = open_chat_configured(
        cx,
        config,
        &mock_backend_url(&server),
        &[
            (Role::System, &snapshot),
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );
    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| stored_messages(&id).len() == 8);
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(file_prompts(&runtime, &server).len(), 1);

    let two = shown_messages(&view, &visual)
        .iter()
        .position(|(_, text)| *text == texts[1])
        .expect("the second message is shown");
    focus_message(&mut visual, two);
    keys(&mut visual, "f");
    wait_until(&mut visual, |visual| {
        open_id(&view, visual).is_some_and(|open| open != id)
    });
    let fork = open_id(&view, &visual).expect("the fork is open");
    submit(&mut visual, &long("more"));
    wait_until(&mut visual, |_| !stored_summaries(&fork).is_empty());

    assert_eq!(
        file_prompts(&runtime, &server).len(),
        1,
        "the fork asks for no file summary"
    );
    let prompt = conversation_prompts(&runtime, &server)
        .pop()
        .expect("the fork condensed");
    assert!(prompt.contains(NOTES_SUMMARY), "{prompt}");
}

/// Opens, with condensing off so nothing condenses on its own, a chat whose Summary stands in for
/// a message with the file snapshot of notes.txt above it. Returns the row of the Summary too.
fn open_summary_over_a_file(
    cx: &mut TestAppContext,
    api_url: &str,
) -> (Entity<AppView>, VisualTestContext, String, usize) {
    let mut config = condensing();
    config.summarization.enabled = false;
    let snapshot = build_snapshot_body("notes.txt", "NOTES TEXT");
    let (view, visual, id) = open_chat_configured(
        cx,
        config,
        api_url,
        &[
            (Role::System, &snapshot),
            (Role::User, "Covered question"),
            (Role::Assistant, "Covered answer"),
            (Role::Summary, "Old summary text"),
            (Role::User, "Kept question"),
        ],
    );
    let row = shown_messages(&view, &visual)
        .iter()
        .position(|(role, _)| *role == Role::Summary)
        .expect("the summary is shown");
    (view, visual, id, row)
}

#[gpui::test]
async fn regenerating_a_summary_carries_the_file_summary_of_a_snapshot_in_its_range(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    file_summaries(&runtime, &server, file_summary_reply(NOTES_SUMMARY), None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, id, row) = open_summary_over_a_file(cx, &mock_backend_url(&server));

    click(&mut visual, leak(summary_regenerate_selector(row)));
    wait_until(&mut visual, |_| {
        stored_summaries(&id)
            .first()
            .map(|summary| summary.0.as_str())
            == Some(SUMMARY)
    });

    assert_eq!(file_prompts(&runtime, &server).len(), 1);
    let prompt = &conversation_prompts(&runtime, &server)[0];
    assert!(prompt.contains(NOTES_SUMMARY), "{prompt}");
    assert!(!prompt.contains("NOTES TEXT"), "{prompt}");
    assert_eq!(
        stored_file_summary(&id, "NOTES TEXT"),
        Some(done(NOTES_SUMMARY))
    );
}

#[gpui::test]
async fn cancelling_a_regeneration_stores_no_file_summary_and_the_next_makes_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    let held = HeldReplies::start(&runtime, &server, asks_for_a_file_summary);
    file_summaries(&runtime, &server, file_summary_reply(NOTES_SUMMARY), None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, row) = open_summary_over_a_file(cx, &held.api_url);
    click(&mut visual, leak(summary_regenerate_selector(row)));
    wait_until(&mut visual, |_| !file_prompts(&runtime, &server).is_empty());
    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        status(&view, visual).as_deref() == Some(CONDENSING_STATUS)
    });

    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_file_summary(&id, "NOTES TEXT"),
        None,
        "the cancelled summary leaves nothing"
    );
    assert_eq!(
        stored_summaries(&id)[0].0,
        "Old summary text",
        "the summary is unchanged"
    );
    held.release();
    click(&mut visual, leak(summary_regenerate_selector(row)));
    wait_until(&mut visual, |_| stored_summaries(&id)[0].0 == SUMMARY);
    assert_eq!(
        file_prompts(&runtime, &server).len(),
        2,
        "it is asked for again"
    );
    assert_eq!(
        stored_file_summary(&id, "NOTES TEXT"),
        Some(done(NOTES_SUMMARY))
    );
}

#[gpui::test]
async fn a_failed_regenerate_keeps_the_stored_summary_and_condensing_still_uses_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    let crashed = ResponseTemplate::new(500).set_body_string("model crashed");
    file_summaries(&runtime, &server, crashed, None);
    summaries(&runtime, &server, summary_reply(), None);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let snapshot = build_snapshot_body("notes.md", STORED_TEXT);
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::System, &snapshot),
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );
    seed_file_summary(&id, &done(FIRST_SUMMARY));
    open_stored_viewer(&view, &mut visual);
    wait_for_summary(&view, &mut visual, FIRST_SUMMARY);

    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);
    wait_until(&mut visual, |visual| {
        summary_failure(&view, visual).is_some()
    });

    let failure = summary_failure(&view, &visual).expect("the failure is shown");
    assert!(
        failure.starts_with("Summary failed: ") && failure.contains("model crashed"),
        "{failure}"
    );
    assert_eq!(
        summary_shown(&view, &visual),
        (Some(FIRST_SUMMARY.to_owned()), Some(REGENERATE)),
        "the summary stays shown and Regenerate stays offered"
    );
    assert_eq!(
        stored_file_summary(&id, STORED_TEXT),
        Some(done(FIRST_SUMMARY))
    );

    press(&mut visual, "escape");
    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());

    let prompt = &conversation_prompts(&runtime, &server)[0];
    assert!(
        prompt.contains(&format!(
            "The user attached a file \"notes.md\". Summary of its contents:\n{FIRST_SUMMARY}"
        )),
        "{prompt}"
    );
    assert_eq!(
        file_prompts(&runtime, &server).len(),
        3,
        "only the failed attempt asked for a file summary"
    );
}
