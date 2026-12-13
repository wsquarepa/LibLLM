//! A reply that fails: what is kept of it, what the line under the messages says, and where Retry
//! and Continue go from there.

use adamantine_core::config::Config;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    RETRY_SELECTOR, SAVE_UNSAVED_SELECTOR, previous_selector, retry_row_selector,
};
use adamantine_storage::db::Database;
use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::*;

const SERVER_ERROR: &str =
    "data: {\"error\":{\"code\":500,\"message\":\"Model disconnected\"}}\n\n";

/// A backend whose first completion streams `partial` and then `ending`, and whose later ones are
/// `replies`, one each.
fn backend_that_fails_once(
    runtime: &Runtime,
    partial: &str,
    ending: &str,
    replies: &[&str],
) -> MockServer {
    let server = start_mock_backend(runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_line(partial) + ending))
            .up_to_n_times(1)
            .mount(&server),
    );
    mount_replies(runtime, &server, replies);
    server
}

fn shown_failure(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    chat_error(view, visual).expect("the failure is shown")
}

#[gpui::test]
async fn a_reply_that_breaks_off_is_kept_with_the_reason_and_retry_makes_a_sibling_of_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    for (ending, reason) in [
        (
            SERVER_ERROR,
            "The server stopped with an error: Model disconnected.",
        ),
        ("", "was lost before the reply ended"),
    ] {
        let server = backend_that_fails_once(&runtime, "Half a", ending, &["Whole answer"]);
        let _data_dir = isolated_data_dir();
        let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);

        send_message(&view, &mut visual, "Hello");

        let partial = [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "Half a".to_owned()),
        ];
        assert_eq!(stored_messages(&id), partial, "{reason}");
        assert_eq!(shown_messages(&view, &visual), partial);
        let shown = shown_failure(&view, &visual);
        assert!(shown.contains(reason), "{shown}");
        assert!(!shown.contains("Could not reach"), "{shown}");

        click(&mut visual, RETRY_SELECTOR);
        wait_for_idle_chat(&view, &mut visual);

        assert_eq!(shown_texts(&view, &visual), ["Hello", "Whole answer"]);
        assert_eq!(
            branch_labels(&view, &visual),
            [None, Some("2/2".to_owned())]
        );
        assert_eq!(chat_error(&view, &visual), None);
    }
}

#[gpui::test]
async fn a_failed_continue_keeps_both_parts_and_retry_continues_from_them(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, " a time", SERVER_ERROR, &[" there was"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "Tell a story"), (Role::Assistant, "Once upon")],
    );

    submit(&mut visual, "/continue");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "Once upon a time"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        shown_texts(&view, &visual),
        ["Tell a story", "Once upon a time there was"]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("3/3".to_owned())]
    );
}

#[gpui::test]
async fn a_members_reply_that_breaks_off_is_kept_under_their_name_and_retry_asks_them_again(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, "Half a", SERVER_ERROR, &["Whole", "More"]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &mock_backend_url(&server),
        GroupSetup::default(),
        &[],
        None,
    );

    send_message(&view, &mut visual, "Hello both");

    assert_eq!(shown_texts(&view, &visual), ["Hello both", "Half a"]);
    assert_eq!(stored_speakers(&id), [Some(ADA.to_owned())]);
    let shown = shown_failure(&view, &visual);
    assert!(shown.contains("Model disconnected"), "{shown}");

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Hello both", "Whole"]);
    assert_eq!(
        branch_labels(&view, &visual),
        [None, Some("2/2".to_owned())]
    );
    assert_eq!(stored_speakers(&id), [Some(ADA.to_owned())]);

    submit(&mut visual, "/continue");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Hello both", "WholeMore"]);
}

#[gpui::test]
async fn a_partial_reply_that_cannot_be_stored_is_offered_to_save(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, "Half a", SERVER_ERROR, &[]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    db.execute_batch(
        "CREATE TRIGGER refuse_replies BEFORE INSERT ON messages WHEN NEW.role = 'assistant'
         BEGIN SELECT RAISE(ABORT, 'injected reply failure'); END;",
    )
    .expect("the trigger is created");

    send_message(&view, &mut visual, "Hello");

    assert_eq!(draft(&view, &visual).as_deref(), Some("Half a"));
    let shown = shown_failure(&view, &visual);
    for said in ["injected reply failure", "Model disconnected"] {
        assert!(shown.contains(said), "{shown}");
    }
    db.execute_batch("DROP TRIGGER refuse_replies;")
        .expect("the trigger is dropped");
    click(&mut visual, SAVE_UNSAVED_SELECTOR);
    wait_until(&mut visual, |visual| draft(&view, visual).is_none());

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "Half a".to_owned()),
        ]
    );
}

#[gpui::test]
async fn a_stopped_server_is_named_once_in_plain_words(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let unused = runtime
        .block_on(TcpListener::bind("127.0.0.1:0"))
        .expect("port is bound");
    let address = unused.local_addr().expect("local address").to_string();
    drop(unused);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("http://ann:hunter2@{address}/v1"), &[]);

    send_message(&view, &mut visual, "Anyone home?");

    let shown = shown_failure(&view, &visual);
    assert!(shown.starts_with("Could not reach http://"), "{shown}");
    assert_eq!(shown.matches(&address).count(), 1, "{shown}");
    for raw in ["os error", "tcp", "client error", "hunter2"] {
        assert!(!shown.contains(raw), "{raw:?} is in {shown:?}");
    }
}

#[gpui::test]
async fn the_reason_goes_with_the_branch_it_is_about(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_that_fails_once(&runtime, "Half a", SERVER_ERROR, &[]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::User, "Question"), (Role::Assistant, "Old answer")],
    );
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    settle_stored_work(&mut visual);
    shown_failure(&view, &visual);
    assert_eq!(shown_texts(&view, &visual), ["Question", "Half a"]);

    click(&mut visual, leak(previous_selector(1)));
    settle_stored_work(&mut visual);

    assert_eq!(shown_texts(&view, &visual), ["Question", "Old answer"]);
    assert_eq!(chat_error(&view, &visual), None);
}
