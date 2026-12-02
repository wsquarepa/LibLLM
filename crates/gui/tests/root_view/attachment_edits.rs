//! Editing a user message that has attachments: the edit opens in the composer with its files as
//! thumbnails, an edit that keeps them branches under the same file snapshots, one that changes
//! them branches above them, and Branch navigation walks every version of the message.

use adamantine_core::config::Config;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    COMPOSER_EDIT_CANCEL_SELECTOR, COMPOSER_EDIT_SELECTOR, edit_selector, next_selector,
    previous_selector,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::*;

/// Waits until every thumbnail of the composer has its token count, and there are `count`.
fn wait_for_counted_thumbnails(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    count: usize,
) {
    wait_until(visual, |visual| {
        let shown = thumbnails(view, visual);
        shown.len() == count && shown.iter().all(|label| label.ends_with("tokens"))
    });
}

#[gpui::test]
async fn editing_a_message_opens_it_in_the_composer_with_its_files_and_cancel_brings_back_the_draft(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "NOTES TEXT"), ("plan.txt", "PLAN")]);
    attach(&mut visual, &paths[..1]);
    wait_for_counted_thumbnails(&view, &mut visual, 1);
    send_message(&view, &mut visual, "Summarise it");
    type_message(&mut visual, "half a thought");
    attach(&mut visual, &paths[1..]);
    wait_for_counted_thumbnails(&view, &mut visual, 1);
    let draft_files = thumbnails(&view, &visual);

    click(&mut visual, leak(edit_selector(0)));
    wait_for_counted_thumbnails(&view, &mut visual, 1);

    assert_eq!(composer_text(&view, &visual), "Summarise it");
    assert_eq!(
        thumbnails(&view, &visual),
        ["notes.md \u{b7} 10 B \u{b7} 7 tokens"],
        "the message's file, counted from its stored text"
    );
    assert!(rendered(&mut visual, COMPOSER_EDIT_SELECTOR).is_some());
    assert!(
        !chat_value(&view, &visual, |chat, _| chat.is_editing()),
        "nothing is edited in the row"
    );

    keys(&mut visual, "escape");

    assert_eq!(composer_text(&view, &visual), "half a thought");
    assert_eq!(thumbnails(&view, &visual), draft_files);
    assert_eq!(rendered(&mut visual, COMPOSER_EDIT_SELECTOR), None);
    assert_eq!(stored_messages(&id).len(), 3, "cancelling stores nothing");

    click(&mut visual, leak(edit_selector(0)));
    wait_for_counted_thumbnails(&view, &mut visual, 1);
    focus_composer(&mut visual);
    press(&mut visual, "tab");
    assert!(
        thumbnail_focused(&view, &mut visual, 0),
        "Tab from the text reaches the file, not Cancel"
    );
    keys(&mut visual, "escape");

    assert_eq!(composer_text(&view, &visual), "half a thought");
    assert_eq!(thumbnails(&view, &visual), draft_files);
    assert_eq!(rendered(&mut visual, COMPOSER_EDIT_SELECTOR), None);

    click(&mut visual, leak(edit_selector(0)));
    click(&mut visual, COMPOSER_EDIT_CANCEL_SELECTOR);

    assert_eq!(composer_text(&view, &visual), "half a thought");
    assert_eq!(thumbnails(&view, &visual), draft_files);
}

/// Each row on screen: its text and the names of its files.
fn rows(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<(String, Vec<String>)> {
    chat_value(view, visual, |chat, _| {
        chat.messages()
            .iter()
            .map(|message| {
                let files = message
                    .attachments
                    .iter()
                    .map(|file| file.name.clone())
                    .collect();
                (message.text.clone(), files)
            })
            .collect()
    })
}

/// Appends `addition` to the message being edited in the composer and sends it.
fn send_edit(view: &Entity<AppView>, visual: &mut VisualTestContext, addition: &str) {
    focus_composer(visual);
    visual.simulate_input(addition);
    press_enter(visual);
    wait_for_idle_chat(view, visual);
}

#[gpui::test]
async fn an_edit_that_keeps_the_files_branches_under_them_and_sends_their_stored_text(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) = open_counting_chat(cx, &runtime, &[]);
    mount_replies(&runtime, &server, &["Read it again."]);
    let (_files, paths) = files_on_disk(&[("notes.md", "NOTES TEXT")]);
    attach(&mut visual, &paths);
    wait_for_counted_thumbnails(&view, &mut visual, 1);
    send_message(&view, &mut visual, "Summarise it");
    std::fs::write(&paths[0], "CHANGED ON DISK").expect("the file is rewritten");
    type_message(&mut visual, "half a thought");

    click(&mut visual, leak(edit_selector(0)));
    wait_for_counted_thumbnails(&view, &mut visual, 1);
    send_edit(&view, &mut visual, " briefly");

    assert_eq!(
        rows(&view, &visual),
        [
            (
                "Summarise it briefly".to_owned(),
                vec!["notes.md".to_owned()]
            ),
            ("Read it again.".to_owned(), Vec::new()),
        ]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [Some("2/2".to_owned()), None]
    );
    let session = stored_session(&id);
    assert_eq!(
        session.tree.node_count(),
        5,
        "no new file snapshot is stored"
    );
    let edited = session.tree.current_branch_ids()[1];
    assert_eq!(
        session.tree.node(edited).and_then(|node| node.parent),
        Some(0),
        "the edit is a sibling under the file snapshot"
    );
    let prompt = &completion_prompts(&runtime, &server)[1];
    assert!(prompt.contains("NOTES TEXT"), "{prompt}");
    assert!(!prompt.contains("CHANGED ON DISK"), "{prompt}");
    assert_eq!(
        composer_text(&view, &visual),
        "half a thought",
        "the draft is back"
    );
    assert_eq!(rendered(&mut visual, COMPOSER_EDIT_SELECTOR), None);

    click(&mut visual, leak(previous_selector(0)));

    assert_eq!(
        rows(&view, &visual),
        [
            ("Summarise it".to_owned(), vec!["notes.md".to_owned()]),
            ("Read it.".to_owned(), Vec::new()),
        ]
    );
    assert_eq!(
        branch_labels(&view, &visual),
        [Some("1/2".to_owned()), None]
    );
}

#[gpui::test]
async fn an_edit_that_changes_the_files_branches_above_them_and_every_version_is_one_step_apart(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) = open_counting_chat(cx, &runtime, &[]);
    mount_replies(&runtime, &server, &["Read it now.", "Read it again."]);
    let (_files, paths) = files_on_disk(&[
        ("notes.md", "NOTES TEXT"),
        ("plan.txt", "PLAN TEXT"),
        ("extra.md", "EXTRA TEXT"),
    ]);
    attach(&mut visual, &paths[..2]);
    wait_for_counted_thumbnails(&view, &mut visual, 2);
    send_message(&view, &mut visual, "Compare them");
    std::fs::write(&paths[0], "CHANGED NOTES").expect("the file is rewritten");
    click(&mut visual, leak(edit_selector(0)));
    wait_for_counted_thumbnails(&view, &mut visual, 2);
    send_edit(&view, &mut visual, " now");

    click(&mut visual, leak(edit_selector(0)));
    wait_for_counted_thumbnails(&view, &mut visual, 2);
    focus_composer(&mut visual);
    press(&mut visual, "tab");
    press(&mut visual, "tab");
    press(&mut visual, "delete");
    attach(&mut visual, &paths[2..]);
    wait_for_counted_thumbnails(&view, &mut visual, 2);
    send_edit(&view, &mut visual, " again");

    assert_eq!(
        rows(&view, &visual)[0],
        (
            "Compare them now again".to_owned(),
            vec!["notes.md".to_owned(), "extra.md".to_owned()]
        )
    );
    assert_eq!(branch_labels(&view, &visual)[0], Some("3/3".to_owned()));
    let session = stored_session(&id);
    let first_snapshot = session.tree.current_branch_ids()[0];
    assert_ne!(first_snapshot, 0, "a fresh file snapshot run");
    assert_eq!(
        session
            .tree
            .node(first_snapshot)
            .and_then(|node| node.parent),
        None,
        "the run starts where the old one did"
    );
    let prompt = &completion_prompts(&runtime, &server)[2];
    for sent in ["NOTES TEXT", "EXTRA TEXT", "Compare them now again"] {
        assert!(prompt.contains(sent), "{sent}: {prompt}");
    }
    for unsent in ["PLAN TEXT", "CHANGED NOTES"] {
        assert!(!prompt.contains(unsent), "{unsent}: {prompt}");
    }

    let versions = [
        ("Compare them", vec!["notes.md", "plan.txt"], "1/3"),
        ("Compare them now", vec!["notes.md", "plan.txt"], "2/3"),
        (
            "Compare them now again",
            vec!["notes.md", "extra.md"],
            "3/3",
        ),
    ];
    let shown = |view: &Entity<AppView>, visual: &VisualTestContext| {
        let (text, files) = rows(view, visual).swap_remove(0);
        let label = branch_labels(view, visual).swap_remove(0);
        (text, files, label)
    };
    let expected = |index: usize| {
        let (text, files, label) = &versions[index];
        (
            (*text).to_owned(),
            files
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>(),
            Some((*label).to_owned()),
        )
    };
    for index in [1, 0] {
        click(&mut visual, leak(previous_selector(0)));
        assert_eq!(shown(&view, &visual), expected(index));
    }
    for index in [1, 2] {
        click(&mut visual, leak(next_selector(0)));
        assert_eq!(shown(&view, &visual), expected(index));
    }

    click(&mut visual, leak(previous_selector(0)));

    let stored = stored_session(&id);
    let branch: Vec<String> = stored
        .tree
        .branch_path()
        .iter()
        .map(|message| message.content.clone())
        .collect();
    assert_eq!(branch.len(), 4, "{branch:?}");
    assert_eq!(
        branch[2], "Compare them now",
        "the chosen version is the stored path"
    );
    assert_eq!(branch[3], "Read it now.");
}

#[gpui::test]
async fn the_estimate_of_an_edit_counts_the_new_version_in_place_of_the_message(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", COUNTED_WORD)]);
    attach(&mut visual, &paths);
    wait_for_counted_thumbnails(&view, &mut visual, 1);
    let draft = format!("{COUNTED_WORD} {COUNTED_WORD}");
    type_message(&mut visual, &draft);
    // The prompt counts the two words of the draft, and the file its one word.
    let composed = format!("{} / 8,192 tokens", 2 * BASE_TOKENS + 3);
    wait_for_strip_reading(&view, &mut visual, &composed);
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    wait_for_strip(&view, &mut visual, |shown| shown != composed);

    click(&mut visual, leak(edit_selector(0)));
    wait_for_counted_thumbnails(&view, &mut visual, 1);

    wait_for_strip_reading(&view, &mut visual, &composed);
}

/// Opens a chat configured with `config` on a server that replies "Read it again.", whose
/// branch is the file `notes.md` stored as "NOTES TEXT" by an earlier session, with no count,
/// then the user message "Summarise it" and the reply "Read it.".
fn open_chat_with_sent_file(
    cx: &mut TestAppContext,
    runtime: &Runtime,
    config: Config,
) -> (Entity<AppView>, VisualTestContext, String, MockServer) {
    let server = probed_server(runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    mount_replies(runtime, &server, &["Read it again."]);
    cx.executor().allow_parking();
    let snapshot = build_snapshot_body("notes.md", "NOTES TEXT");
    let (view, visual, id) = open_chat_configured(
        cx,
        config,
        &mock_backend_url(&server),
        &[
            (Role::System, &snapshot),
            (Role::User, "Summarise it"),
            (Role::Assistant, "Read it."),
        ],
    );
    (view, visual, id, server)
}

/// Asserts that the edit of the first message, sent with its file kept, is a sibling under the
/// file snapshot and sent the snapshot's stored text.
fn assert_sent_under_the_kept_file(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    id: &str,
    runtime: &Runtime,
    server: &MockServer,
) {
    assert_eq!(
        rows(view, visual)[0],
        (
            "Summarise it briefly".to_owned(),
            vec!["notes.md".to_owned()]
        )
    );
    let session = stored_session(id);
    assert_eq!(
        session.tree.node_count(),
        5,
        "no new file snapshot is stored"
    );
    let edited = session.tree.current_branch_ids()[1];
    assert_eq!(
        session.tree.node(edited).and_then(|node| node.parent),
        Some(0),
        "the edit is a sibling under the file snapshot"
    );
    let prompt = &completion_prompts(runtime, server)[0];
    assert!(prompt.contains("NOTES TEXT"), "{prompt}");
}

/// Waits until no thumbnail of the composer is still being read.
fn wait_for_read_thumbnails(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| {
        thumbnails(view, visual)
            .iter()
            .all(|label| !label.ends_with("Reading\u{2026}"))
    });
}

#[gpui::test]
async fn a_kept_file_the_tokenizer_cannot_count_stays_and_the_edit_branches_under_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) = open_chat_with_sent_file(cx, &runtime, Config::default());
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(500))
            .with_priority(1)
            .mount(&server),
    );

    click(&mut visual, leak(edit_selector(0)));
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual) == [UNCOUNTED_NOTES]
    });
    assert!(
        chat_value(&view, &visual, |chat, _| chat.context_strip()).contains("1 file not counted"),
        "the estimate says the kept file is not in its count"
    );
    send_edit(&view, &mut visual, " briefly");

    assert_sent_under_the_kept_file(&view, &visual, &id, &runtime, &server);
}

/// The thumbnail of the kept `notes.md` while it has no count.
const UNCOUNTED_NOTES: &str = "notes.md \u{b7} 10 B \u{b7} tokens not counted";

#[gpui::test]
async fn with_attachments_turned_off_an_edit_keeps_its_files_and_branches_under_them(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.files.enabled = false;
    let (view, mut visual, id, server) = open_chat_with_sent_file(cx, &runtime, config);

    click(&mut visual, leak(edit_selector(0)));
    wait_for_read_thumbnails(&view, &mut visual);

    assert_eq!(
        thumbnails(&view, &visual),
        ["notes.md \u{b7} 10 B \u{b7} 7 tokens"],
        "a kept file is not attached anew, so turning attachments off never refuses it"
    );
    send_edit(&view, &mut visual, " briefly");

    assert_sent_under_the_kept_file(&view, &visual, &id, &runtime, &server);
}
