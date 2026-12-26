//! Attaching files to the composer from the dialog, and sending them as file snapshots ahead of
//! the user message.

use std::path::PathBuf;
use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::settings::{NumberSetting, PromptKind};
use adamantine_core::config::{Config, SummarizationConfig};
use adamantine_core::files::{build_snapshot_body, content_hash_hex};
use adamantine_core::session::{Message, Role, Session, generate_session_id};
use adamantine_gui::app_view::{ATTACH_FILES_KEYS, AppView, FEEDBACK_DETAILS_SELECTOR};
use adamantine_gui::chat_view::{
    ATTACH_REFUSAL_SELECTOR, ATTACH_SELECTOR, ATTACHMENT_VIEWER_COPY_SELECTOR,
    ATTACHMENT_VIEWER_NAME_SELECTOR, ATTACHMENT_VIEWER_SELECTOR,
    ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR, ATTACHMENT_VIEWER_SUMMARY_SELECTOR,
    ATTACHMENT_VIEWER_TEXT_SELECTOR, AttachedFile, COMPOSER_CARD_SELECTOR, DROP_TO_ATTACH_SELECTOR,
    MESSAGE_LIST_SELECTOR, PASTE_AS_TEXT_SELECTOR, PASTE_ATTACH_SELECTOR, RETRY_SELECTOR,
    SEND_SELECTOR, STOP_SELECTOR, attachment_chip_selector, author_selector, body_selector,
    thumbnail_selector, timestamp_selector,
};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::copy_feedback::COPIED_SELECTOR;
use adamantine_gui::import_view::{
    ATTACH_DROP_OVERLAY_SELECTOR, IMPORT_DROP_OVERLAY_SELECTOR, RowState,
};
use adamantine_gui::keyboard::PANE_FOCUS_KEYS;
use adamantine_gui::launch::{self, Target};
use adamantine_gui::settings_modal::{
    SHOW_THINKING_SELECTOR, Section, number_selector, prompt_selector, restore_selector,
};
use adamantine_gui::sidebar::row_selector;
use gpui::{
    ClipboardEntry, ClipboardItem, Entity, ExternalPaths, Keystroke, Modifiers, Point,
    TestAppContext, VisualTestContext, point, px,
};
use serde_json::json;
use tokio::runtime::Runtime;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::support::*;

#[gpui::test]
async fn the_attach_button_opens_the_multi_select_dialog_and_a_chosen_file_becomes_a_thumbnail(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra")]);

    click(&mut visual, ATTACH_SELECTOR);

    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    visual.simulate_path_prompt_response(|options| {
        assert!(options.files && options.multiple && !options.directories);
        Some(paths.clone())
    });
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual) == ["notes.md, 11 B, 9 tokens"]
    });
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn the_shortcut_opens_the_dialog(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    focus_composer(&mut visual);
    press(&mut visual, ATTACH_FILES_KEYS);
    assert!(
        visual.did_prompt_for_paths(),
        "the shortcut opens the dialog"
    );
    visual.simulate_path_prompt_response(|options| {
        assert!(options.files && options.multiple && !options.directories);
        None
    });
}

#[gpui::test]
async fn the_shortcut_does_nothing_while_a_modal_is_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    open_settings(&mut visual);
    assert!(dialog_open(&mut visual));

    press(&mut visual, ATTACH_FILES_KEYS);

    assert!(!visual.did_prompt_for_paths());
}

#[gpui::test]
async fn with_attachments_turned_off_no_way_of_attaching_is_offered(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.files.enabled = false;
    let (view, mut visual, _) = open_chat_configured(cx, config, "http://127.0.0.1:9/v1", &[]);

    assert_eq!(rendered(&mut visual, ATTACH_SELECTOR), None);
    focus_composer(&mut visual);
    press(&mut visual, ATTACH_FILES_KEYS);
    assert!(!visual.did_prompt_for_paths(), "the shortcut does nothing");
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Attachments are turned off.")
    );
}

/// [`HeldReplies`] over the counts of any text holding "slow".
fn hold_slow_counts(runtime: &Runtime, server: &MockServer) -> HeldReplies {
    HeldReplies::start(runtime, server, |request| {
        request.starts_with("POST /tokenize ") && request.contains("slow")
    })
}

/// A tokenizer's answer that waits until the sender is dropped.
struct HeldAnswer {
    answer: ResponseTemplate,
    released: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Respond for HeldAnswer {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        // Nothing is ever sent: the wait ends once the sender is gone, so a failing test does not
        // leave the server's thread waiting.
        let _dropped = self
            .released
            .lock()
            .expect("the release channel is not poisoned")
            .recv();
        self.answer.clone()
    }
}

/// Makes the server tokenizer answer any text holding `marker` with `answer` once the returned
/// sender is dropped. Until then the server answers no other request either.
fn hold_tokenizer(
    runtime: &Runtime,
    server: &MockServer,
    marker: &str,
    answer: ResponseTemplate,
) -> std::sync::mpsc::Sender<()> {
    let (release, released) = std::sync::mpsc::channel();
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .and(body_string_contains(marker))
            .respond_with(HeldAnswer {
                answer,
                released: std::sync::Mutex::new(released),
            })
            .with_priority(1)
            .mount(server),
    );
    release
}

#[gpui::test]
async fn a_file_read_after_attachments_are_turned_off_is_refused(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, server) = open_counting_chat(cx, &runtime, &[]);
    let counted = ResponseTemplate::new(200).set_body_json(json!({ "tokens": vec![0; 9] }));
    let held_count = hold_tokenizer(&runtime, &server, "slow", counted);
    let (_files, paths) = files_on_disk(&[("slow.md", "slow words")]);
    let mut config = saved_config();
    config.files.enabled = false;
    adamantine_config::save(&config).expect("config is saved");
    click(&mut visual, ATTACH_SELECTOR);
    // Settings opens before the dialog answers, so that only the click that takes up the saved
    // settings falls within the time a held count may take.
    open_settings(&mut visual);
    visual.simulate_path_prompt_response(|_| Some(paths));
    visual.run_until_parked();
    assert_eq!(thumbnails(&view, &visual), ["slow.md, Reading\u{2026}"]);

    click(&mut visual, SHOW_THINKING_SELECTOR);
    keys(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, ATTACH_SELECTOR), None);
    drop(held_count);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());
    assert_eq!(refusals(&view, &visual), ["Attachments are turned off."]);
}

fn refusals(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    chat_value(view, visual, |chat, _| chat.attach_refusals())
}

#[gpui::test]
async fn a_refused_file_never_becomes_a_thumbnail_and_the_draft_is_untouched(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (dir, mut paths) = files_on_disk(&[("notes.md", "zebra"), ("blob.bin", "\u{0}")]);
    std::fs::write(&paths[1], [0xff, 0xfe, 0x00]).expect("binary file is written");
    paths.push(dir.path().join("gone.md"));
    type_message(&mut visual, "Look at @these");

    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| refusals(&view, visual).len() == 2);

    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("tokens"))
    });
    assert_eq!(thumbnails(&view, &visual), ["notes.md, 5 B, 8 tokens"]);
    let mut shown = refusals(&view, &visual);
    shown.sort();
    assert_eq!(
        shown,
        ["blob.bin is not text or a PDF", "gone.md not found"]
    );
    assert!(rendered(&mut visual, ATTACH_REFUSAL_SELECTOR).is_some());
    assert_eq!(composer_text(&view, &visual), "Look at @these");
}

#[gpui::test]
async fn a_file_that_takes_the_message_over_its_cap_is_refused_as_it_is_added(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    cx.executor().allow_parking();
    let mut config = Config::default();
    config.files.per_message_bytes = 10;
    let (view, mut visual, _) = open_chat_configured(cx, config, &mock_backend_url(&server), &[]);
    wait_for_strip_reading(&view, &mut visual, "7 / 8,192 tokens");
    let (_files, paths) = files_on_disk(&[("one.md", "123456"), ("two.md", "78901")]);

    attach(&mut visual, &paths[..1]);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual) == ["one.md, 6 B, 7 tokens"]
    });
    attach(&mut visual, &paths[1..]);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    assert_eq!(
        refusals(&view, &visual),
        ["Attachments would total 11 B; the limit per message is 10 B"]
    );
    assert_eq!(thumbnails(&view, &visual), ["one.md, 6 B, 7 tokens"]);
}

#[gpui::test]
async fn the_cap_keeps_the_files_attached_first_whichever_is_read_first(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    let held = hold_slow_counts(&runtime, &server);
    cx.executor().allow_parking();
    let mut config = Config::default();
    config.files.per_message_bytes = 10;
    let (view, mut visual, _) = open_chat_configured(cx, config, &held.api_url, &[]);
    wait_for_strip_reading(&view, &mut visual, "7 / 8,192 tokens");
    let (_files, paths) = files_on_disk(&[("first.md", "slow12"), ("second.md", "78901")]);

    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(1))
    });
    held.release();
    wait_until(&mut visual, |visual| {
        !refusals(&view, visual).is_empty()
            && thumbnails(&view, visual)
                .iter()
                .all(|label| label.ends_with("tokens"))
    });

    assert_eq!(
        thumbnails(&view, &visual),
        ["first.md, 6 B, 7 tokens"],
        "the file attached first is kept though it was read last"
    );
    assert_eq!(
        refusals(&view, &visual),
        ["Attachments would total 11 B; the limit per message is 10 B"]
    );
}

#[gpui::test]
async fn send_waits_for_a_file_being_read_which_the_count_then_holds(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, server) = open_counting_chat(cx, &runtime, &[]);
    let counted = ResponseTemplate::new(200).set_body_json(json!({ "tokens": vec![0; 40] }));
    let (_files, paths) = files_on_disk(&[("slow.md", "slow zebra")]);
    type_message(&mut visual, "Have a look");
    wait_for_strip_reading(&view, &mut visual, "7 / 8,192 tokens");
    let held_count = hold_tokenizer(&runtime, &server, "slow", counted);

    attach(&mut visual, &paths);
    visual.run_until_parked();

    assert_eq!(thumbnails(&view, &visual), ["slow.md, Reading\u{2026}"]);
    assert_refused(
        &view,
        &mut visual,
        "Wait for the attached files to be read.",
    );
    drop(held_count);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual) == ["slow.md, 10 B, 40 tokens"]
    });
    assert_eq!(send_unavailable(&view, &visual), None);
    // The server counts 40 tokens in whatever holds the file's text, the whole prompt here.
    wait_for_strip_reading(&view, &mut visual, "40 / 8,192 tokens");
}

#[gpui::test]
async fn thumbnails_follow_the_draft_in_tab_order_and_delete_or_backspace_removes_one(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("one.md", "1"), ("two.md", "2"), ("three.md", "3")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .all(|label| label.ends_with("tokens"))
            && thumbnails(&view, visual).len() == 3
    });

    focus_composer(&mut visual);
    press(&mut visual, "tab");
    assert!(
        thumbnail_focused(&view, &mut visual, 0),
        "Tab leaves the draft for the first file"
    );
    press(&mut visual, "delete");
    assert_eq!(thumbnails(&view, &visual).len(), 2);
    assert!(
        thumbnails(&view, &visual)[0].starts_with("two.md"),
        "{:?}",
        thumbnails(&view, &visual)
    );
    assert!(
        thumbnail_focused(&view, &mut visual, 0),
        "the next file takes the focus"
    );
    press(&mut visual, "tab");
    assert!(thumbnail_focused(&view, &mut visual, 1));
    press(&mut visual, "backspace");

    assert_eq!(thumbnails(&view, &visual), ["two.md, 1 B, 7 tokens"]);
    assert!(
        thumbnail_focused(&view, &mut visual, 0),
        "the file before takes the focus"
    );
}

#[gpui::test]
async fn a_send_stores_the_files_in_order_ahead_of_the_text_as_typed_without_reading_them_again(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "NOTES TEXT"), ("plan.txt", "PLAN TEXT")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        let shown = thumbnails(&view, visual);
        shown.len() == 2 && shown.iter().all(|label| label.ends_with("tokens"))
    });
    for path in &paths {
        std::fs::remove_file(path).expect("the file is deleted");
    }

    send_message(&view, &mut visual, "Compare @notes.md with the plan");

    assert_eq!(
        stored_messages(&id),
        [
            (Role::System, build_snapshot_body("notes.md", "NOTES TEXT")),
            (Role::System, build_snapshot_body("plan.txt", "PLAN TEXT")),
            (Role::User, "Compare @notes.md with the plan".to_owned()),
            (Role::Assistant, "Read it.".to_owned()),
        ]
    );
    let prompt = &completion_prompts(&runtime, &server)[0];
    let notes = prompt.find("NOTES TEXT").expect("the first file is sent");
    let plan = prompt.find("PLAN TEXT").expect("the second file is sent");
    let text = prompt.find("with the plan").expect("the message is sent");
    assert!(notes < plan && plan < text, "{prompt}");
    assert!(
        thumbnails(&view, &visual).is_empty(),
        "the thumbnails went with the message"
    );
}

#[gpui::test]
async fn a_macro_sends_and_clears_the_pending_attachment(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) = open_counting_chat(cx, &runtime, &[]);
    store_macro("review", "Review {{1}}.");
    let (_files, paths) = files_on_disk(&[("notes.md", "ORIGINAL NOTES")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(0))
    });
    std::fs::remove_file(&paths[0]).expect("the file is deleted after attachment");

    submit(&mut visual, "/macro review notes");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_messages(&id),
        [
            (
                Role::System,
                build_snapshot_body("notes.md", "ORIGINAL NOTES")
            ),
            (Role::User, "Review notes.".to_owned()),
            (Role::Assistant, "Read it.".to_owned()),
        ]
    );
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    let prompt = &prompts[0];
    let notes = prompt.find("ORIGINAL NOTES").expect("the file is sent");
    let text = prompt.find("Review notes.").expect("the expansion is sent");
    assert!(notes < text, "{prompt}");
    assert!(
        thumbnails(&view, &visual).is_empty(),
        "sending the expansion takes the pending attachment"
    );
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn an_unknown_macro_keeps_the_pending_attachment_and_invocation(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(0))
    });
    let pending = thumbnails(&view, &visual);
    assert_eq!(pending.len(), 1);

    let invocation = "/macro absent  hello";
    submit(&mut visual, invocation);

    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Unknown macro \"absent\".")
    );
    assert_eq!(composer_text(&view, &visual), invocation);
    assert_eq!(thumbnails(&view, &visual), pending);
    assert!(stored_messages(&id).is_empty());
    assert!(completion_prompts(&runtime, &server).is_empty());
}

#[gpui::test]
async fn an_at_path_in_a_macro_expansion_stays_plain_text(cx: &mut TestAppContext) {
    const FILE_TEXT: &str = "UNATTACHED NOTES";
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) = open_counting_chat(cx, &runtime, &[]);
    store_macro("reference", "Read @{{}}");
    let (_files, paths) = files_on_disk(&[("notes.md", FILE_TEXT)]);
    let path = paths[0].display();
    let expansion = format!("Read @{path}");

    submit(&mut visual, &format!("/macro reference {path}"));
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, expansion.clone()),
            (Role::Assistant, "Read it.".to_owned()),
        ]
    );
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    let prompt = &prompts[0];
    assert!(prompt.contains(&expansion), "{prompt}");
    assert!(!prompt.contains(FILE_TEXT), "{prompt}");
    assert!(
        thumbnails(&view, &visual).is_empty(),
        "an @-path in the expansion attaches nothing"
    );
    assert_eq!(composer_text(&view, &visual), "");
}

/// Each row on screen: its role, its text and the labels of its chips.
fn rows(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<(Role, String, Vec<String>)> {
    chat_value(view, visual, |chat, _| {
        chat.messages()
            .iter()
            .map(|message| {
                let chips = message
                    .attachments
                    .iter()
                    .map(AttachedFile::label)
                    .collect();
                (message.role, message.text.clone(), chips)
            })
            .collect()
    })
}

#[gpui::test]
async fn a_sent_message_shows_its_files_as_header_chips_and_no_file_snapshot_rows(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "NOTES TEXT")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("tokens"))
    });

    send_message(&view, &mut visual, "What do you make of it?");

    assert_eq!(
        rows(&view, &visual),
        [
            (
                Role::User,
                "What do you make of it?".to_owned(),
                vec!["notes.md, 10 B".to_owned()]
            ),
            (Role::Assistant, "Read it.".to_owned(), Vec::new()),
        ]
    );
    let chip =
        rendered(&mut visual, leak(attachment_chip_selector(0, 0))).expect("the chip renders");
    let author = rendered(&mut visual, leak(author_selector(0))).expect("the header renders");
    let body = rendered(&mut visual, leak(body_selector(0))).expect("the text renders");
    assert!(
        chip.bottom() <= body.top(),
        "the chip is in the header: {chip:?} {body:?}"
    );
    assert!(
        (chip.center().y - author.center().y).abs() <= px(2.),
        "the chip is on the name's line: {chip:?} {author:?}"
    );
    let time = rendered(&mut visual, leak(timestamp_selector(0))).expect("the time renders");
    assert!(
        time.left() - chip.right() < px(12.),
        "the chip is beside the time: {chip:?} {time:?}"
    );
}

#[gpui::test]
async fn a_file_snapshot_run_with_no_user_message_after_it_is_a_file_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (first, second) = (
        build_snapshot_body("a.md", "AAAA"),
        build_snapshot_body("b.md", "BB"),
    );
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[
            (Role::System, &first),
            (Role::User, "About a"),
            (Role::Assistant, "Noted."),
            (Role::System, &first),
            (Role::System, &second),
        ],
    );

    assert_eq!(
        rows(&view, &visual),
        [
            (
                Role::User,
                "About a".to_owned(),
                vec!["a.md, 4 B".to_owned()]
            ),
            (Role::Assistant, "Noted.".to_owned(), Vec::new()),
            (
                Role::System,
                String::new(),
                vec!["a.md, 4 B".to_owned(), "b.md, 2 B".to_owned()]
            ),
        ]
    );
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.row_label(2, cx)).as_deref(),
        Some("Attachments")
    );
    assert!(rendered(&mut visual, leak(attachment_chip_selector(2, 1))).is_some());
}

#[gpui::test]
async fn retry_after_the_file_is_deleted_sends_the_same_content(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) = open_counting_chat(cx, &runtime, &[]);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server),
    );
    let (_files, paths) = files_on_disk(&[("notes.md", "NOTES TEXT")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("tokens"))
    });
    send_message(&view, &mut visual, "Summarise it");
    assert!(
        chat_error(&view, &visual).is_some(),
        "the first reply fails"
    );
    std::fs::remove_file(&paths[0]).expect("the file is deleted");

    click(&mut visual, RETRY_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 2);
    assert_eq!(
        prompts[1], prompts[0],
        "the retry sends what the first try sent"
    );
    assert!(prompts[1].contains("NOTES TEXT"), "{}", prompts[1]);
    assert_eq!(
        stored_messages(&id),
        [
            (Role::System, build_snapshot_body("notes.md", "NOTES TEXT")),
            (Role::User, "Summarise it".to_owned()),
            (Role::Assistant, "Read it.".to_owned()),
        ]
    );
}

#[gpui::test]
async fn a_send_that_is_refused_puts_the_text_and_the_files_back(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "NOTES TEXT")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("tokens"))
    });
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");

    type_message(&mut visual, "Summarise it");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    assert_eq!(composer_text(&view, &visual), "Summarise it");
    assert_eq!(thumbnails(&view, &visual), ["notes.md, 10 B, 7 tokens"]);
    assert_eq!(stored_messages(&id), Vec::new());
}

#[gpui::test]
async fn a_message_refused_after_another_was_begun_is_in_a_report_with_its_files(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "NOTES TEXT")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("tokens"))
    });
    let (release, holder) = hold_write_lock_then(refusing_message("Summarise it"));
    type_message(&mut visual, "Summarise it");
    press_enter(&mut visual);
    paste_into_composer(&mut visual, "Another thought");

    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    assert_eq!(composer_text(&view, &visual), "Another thought");
    assert_eq!(thumbnails(&view, &visual).len(), 1);
    // A toast takes its clicks once it has finished appearing.
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &feedback,
        "A message was not sent",
        &["injected message failure", "Summarise it", "notes.md"],
    );
}

#[gpui::test]
async fn a_send_refused_while_its_prompt_is_built_stores_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    mount_replies(&runtime, &server, &["Read it."]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    save_chat_config(&server, None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    new_chat_with(&view, &mut visual, ADA_NAME);
    let id = open_id(&view, &visual).expect("the new chat is open");
    let greeting = stored_messages(&id);
    wait_for_backend_probe(&view, &mut visual);
    let (_files, paths) = files_on_disk(&[("notes.md", "NOTES TEXT")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("tokens"))
    });
    corrupt_stored_card(ADA_NAME);

    type_message(&mut visual, "Summarise it");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    assert_eq!(
        stored_messages(&id),
        greeting,
        "a send whose prompt cannot be built stores neither the file nor the text"
    );
    assert_eq!(composer_text(&view, &visual), "Summarise it");
    assert_eq!(thumbnails(&view, &visual), ["notes.md, 10 B, 7 tokens"]);
}

#[gpui::test]
async fn removing_a_file_being_read_decides_the_file_read_after_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    let held = hold_slow_counts(&runtime, &server);
    cx.executor().allow_parking();
    let (view, mut visual, _) = open_chat(cx, &held.api_url, &[]);
    wait_for_strip_reading(&view, &mut visual, "7 / 8,192 tokens");
    let (_files, paths) = files_on_disk(&[("slow.md", "slow words"), ("fast.md", "fast")]);
    type_message(&mut visual, "Have a look");
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(1))
    });
    assert!(!chat_value(&view, &visual, |chat, _| chat.thumbnail_read(0)));
    assert_eq!(
        thumbnails(&view, &visual),
        ["slow.md, Reading\u{2026}", "fast.md, Reading\u{2026}"]
    );

    focus_composer(&mut visual);
    press(&mut visual, "tab");
    assert!(thumbnail_focused(&view, &mut visual, 0));
    press(&mut visual, "delete");

    assert_eq!(thumbnails(&view, &visual), ["fast.md, 4 B, 7 tokens"]);
    assert_eq!(send_unavailable(&view, &visual), None);
}

fn chip_focused(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    row: usize,
    chip: usize,
) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).chip_focused(row, chip, window))
}

/// Opens a chat on a server that counts words, whose rows are the user message "About notes"
/// with the file `notes.md` stored as `text` ahead of it, once the chat counts with that server.
fn open_chat_with_stored_file(
    cx: &mut TestAppContext,
    runtime: &Runtime,
    text: &str,
) -> (Entity<AppView>, VisualTestContext, wiremock::MockServer) {
    let server = probed_server(runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    mount_replies(runtime, &server, &["Read it."]);
    cx.executor().allow_parking();
    let snapshot = build_snapshot_body("notes.md", text);
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[(Role::System, &snapshot), (Role::User, "About notes")],
    );
    let expected = format!(
        "{} / 8,192 tokens",
        BASE_TOKENS + text.matches(COUNTED_WORD).count()
    );
    wait_for_strip(&view, &mut visual, |strip| strip == expected);
    (view, visual, server)
}

#[gpui::test]
async fn enter_on_a_focused_thumbnail_opens_the_viewer_and_escape_returns_the_focus(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "# zebra\n**zebra**")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .all(|label| label.ends_with("tokens"))
            && !thumbnails(&view, visual).is_empty()
    });

    focus_composer(&mut visual);
    press(&mut visual, "tab");
    assert!(thumbnail_focused(&view, &mut visual, 0));
    activate_focused(&mut visual);

    let shown = viewed(&view, &visual).expect("Enter opens the viewer");
    assert_eq!(shown.name, "notes.md");
    assert_eq!(shown.details, "17 B, 9 tokens");
    assert_eq!(
        shown.text, "# zebra\n**zebra**",
        "the text is shown as extracted, not rendered"
    );
    press(&mut visual, "escape");
    assert!(!dialog_open(&mut visual), "Escape closes the viewer");
    assert!(
        thumbnail_focused(&view, &mut visual, 0),
        "the focus returns to the thumbnail"
    );
}

#[gpui::test]
async fn a_click_on_a_thumbnail_opens_the_viewer(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .all(|label| label.ends_with("tokens"))
            && !thumbnails(&view, visual).is_empty()
    });

    click(&mut visual, leak(thumbnail_selector(0)));

    assert_eq!(
        viewed(&view, &visual).map(|viewed| viewed.name).as_deref(),
        Some("notes.md")
    );
}

#[gpui::test]
async fn a_long_file_name_in_the_viewers_title_stays_clear_of_the_close_button(
    cx: &mut TestAppContext,
) {
    /// The close button's inset from the dialog's right edge, and its width.
    const CLOSE_BUTTON_REACH: gpui::Pixels = gpui::px(8. + 24.);
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let name = format!("{}.md", "zebra ".repeat(30));
    let (_files, paths) = files_on_disk(&[(&name, "zebra")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(0))
    });

    click(&mut visual, leak(thumbnail_selector(0)));

    let title = bounds_of(&mut visual, ATTACHMENT_VIEWER_NAME_SELECTOR);
    let dialog = bounds_of(&mut visual, "dialog-0");
    assert!(
        title.right() <= dialog.right() - CLOSE_BUTTON_REACH,
        "{title:?} {dialog:?}"
    );
}

#[gpui::test]
async fn a_stored_chip_opens_the_viewer_with_a_token_count_and_gives_the_focus_back(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _server) = open_chat_with_stored_file(cx, &runtime, "zebra zebra");

    focus_message(&mut visual, 0);
    press(&mut visual, "tab");
    assert!(
        chip_focused(&view, &mut visual, 0, 0),
        "Tab reaches the chip"
    );
    activate_focused(&mut visual);

    wait_until(&mut visual, |visual| {
        viewed(&view, visual).is_some_and(|viewed| viewed.details.ends_with("tokens"))
    });
    let shown = viewed(&view, &visual).expect("the viewer is open");
    assert_eq!(shown.name, "notes.md");
    assert_eq!(shown.details, "11 B, 9 tokens");
    assert_eq!(shown.text, "zebra zebra");
    press(&mut visual, "escape");
    assert!(
        chip_focused(&view, &mut visual, 0, 0),
        "the focus returns to the chip"
    );

    click(&mut visual, leak(attachment_chip_selector(0, 0)));
    assert!(viewed(&view, &visual).is_some(), "a click opens it too");
}

#[gpui::test]
async fn the_message_menu_lists_its_files_under_attachments_and_each_opens_the_viewer(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _server) = open_chat_with_stored_file(cx, &runtime, "zebra zebra");

    focus_message(&mut visual, 0);
    press(&mut visual, "shift-f10");
    // A user message's entries are Copy, Edit, Fork, Raw and Export as, then its files.
    choose_from_menu(&mut visual, 6);

    assert_eq!(
        viewed(&view, &visual).map(|viewed| viewed.name).as_deref(),
        Some("notes.md")
    );
    press(&mut visual, "escape");
    assert!(!dialog_open(&mut visual), "Escape closes the viewer");
    assert!(
        message_focused(&view, &mut visual, 0),
        "the focus is back on the message"
    );
}

fn message_focused(view: &Entity<AppView>, visual: &mut VisualTestContext, row: usize) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).message_focused(row, window))
}

#[gpui::test]
async fn typing_or_pasting_into_the_viewer_leaves_its_text_unchanged(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _server) = open_chat_with_stored_file(cx, &runtime, "zebra zebra");
    open_stored_viewer(&view, &mut visual);

    type_text(&mut visual, "typed");
    visual.write_to_clipboard(ClipboardItem::new_string("pasted".to_owned()));
    press(&mut visual, PASTE_KEYS);
    press(&mut visual, "backspace");

    assert_eq!(
        viewed(&view, &visual).map(|viewed| viewed.text).as_deref(),
        Some("zebra zebra")
    );
}

#[gpui::test]
async fn a_stored_chip_reads_counting_tokens_until_the_count_fails_and_then_why(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, server) = open_chat_with_stored_file(cx, &runtime, STORED_TEXT);
    let failed = ResponseTemplate::new(500).set_body_string("tokenizer down");
    let held_failure = hold_tokenizer(&runtime, &server, STORED_TEXT, failed);

    open_stored_viewer(&view, &mut visual);

    assert_eq!(
        viewed(&view, &visual)
            .map(|viewed| viewed.details)
            .as_deref(),
        Some("11 B, Counting tokens\u{2026}")
    );
    drop(held_failure);
    wait_until(&mut visual, |visual| {
        viewed(&view, visual).is_some_and(|viewed| viewed.details.contains("Tokens not counted"))
    });
    let details = viewed(&view, &visual).expect("the viewer is open").details;
    assert!(
        details.starts_with("11 B, Tokens not counted: ") && details.contains("500"),
        "{details}"
    );
}

#[gpui::test]
async fn copy_puts_the_whole_extracted_text_on_the_clipboard(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let text = "zebra line\n".repeat(40);
    let (view, mut visual, _server) = open_chat_with_stored_file(cx, &runtime, &text);

    click(&mut visual, leak(attachment_chip_selector(0, 0)));
    let copy = bounds_of(&mut visual, ATTACHMENT_VIEWER_COPY_SELECTOR);
    click(&mut visual, ATTACHMENT_VIEWER_COPY_SELECTOR);
    assert!(
        rendered(&mut visual, COPIED_SELECTOR).is_some(),
        "Copy shows its check"
    );
    assert_eq!(
        bounds_of(&mut visual, ATTACHMENT_VIEWER_COPY_SELECTOR),
        copy
    );

    assert_eq!(
        visual.read_from_clipboard().and_then(|item| item.text()),
        Some(text)
    );
    assert!(
        viewed(&view, &visual).is_some(),
        "Copy leaves the viewer open"
    );
}

#[gpui::test]
async fn a_four_mebibyte_attachment_lays_out_only_the_rows_in_view(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let line = "the quick brown fox jumps over the lazy dog\n";
    let text = line.repeat(4 * 1024 * 1024 / line.len());
    let snapshot = build_snapshot_body("notes.md", &text);
    let (view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::System, &snapshot), (Role::User, "About notes")],
    );

    click(&mut visual, leak(attachment_chip_selector(0, 0)));
    visual.run_until_parked();

    let rows = viewed(&view, &visual)
        .and_then(|viewed| viewed.shown_rows)
        .expect("the viewer has laid out rows");
    assert!(rows.start == 0 && rows.len() < 200, "{rows:?}");
    press(&mut visual, "pagedown pagedown pagedown");
    draw_again(&mut visual);
    let after = viewed(&view, &visual)
        .and_then(|viewed| viewed.shown_rows)
        .expect("the viewer has laid out rows");
    assert!(after.start > 0 && after.len() < 200, "{after:?}");
}

#[gpui::test]
async fn the_remove_button_of_a_thumbnail_removes_it_without_opening_the_viewer(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .all(|label| label.ends_with("tokens"))
            && !thumbnails(&view, visual).is_empty()
    });

    let thumbnail =
        rendered(&mut visual, leak(thumbnail_selector(0))).expect("the thumbnail renders");
    visual.simulate_click(
        point(thumbnail.right() - px(14.), thumbnail.center().y),
        Modifiers::none(),
    );
    visual.run_until_parked();

    assert!(thumbnails(&view, &visual).is_empty(), "the file is removed");
    assert!(viewed(&view, &visual).is_none(), "the viewer stays shut");
}

fn file_summary_requests(runtime: &Runtime, server: &MockServer) -> usize {
    runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .filter(|request| String::from_utf8_lossy(&request.body).contains(FILE_REQUEST_START))
        .count()
}

/// The default config with its summary requests sent to `held`.
fn summarizing_at(held: &HeldSummaries) -> Config {
    let mut config = Config::default();
    config.summarization.api_url = Some(held.api_url.clone());
    config
}

/// Opens a chat holding `notes.md` as [`STORED_TEXT`] and a user message, under `config`.
fn open_chat_over_stored_file(
    cx: &mut TestAppContext,
    runtime: &Runtime,
    config: Config,
) -> (Entity<AppView>, VisualTestContext, String, MockServer) {
    let server = probed_server(runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    mount_replies(runtime, &server, &["Read it."]);
    cx.executor().allow_parking();
    let snapshot = build_snapshot_body("notes.md", STORED_TEXT);
    let (view, mut visual, id) = open_chat_configured(
        cx,
        config,
        &mock_backend_url(&server),
        &[(Role::System, &snapshot), (Role::User, "About notes")],
    );
    wait_for_backend_probe(&view, &mut visual);
    (view, visual, id, server)
}

/// Opens a chat holding `notes.md` as [`STORED_TEXT`] above messages that the next one sent
/// condenses, with its summary requests sent to `held` and its replies asked of `server`.
fn open_long_chat_over_stored_file(
    cx: &mut TestAppContext,
    held: &HeldSummaries,
    server: &MockServer,
) -> (Entity<AppView>, VisualTestContext, String) {
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let snapshot = build_snapshot_body("notes.md", STORED_TEXT);
    open_chat_configured(
        cx,
        condensing_at(held),
        &mock_backend_url(server),
        &[
            (Role::System, &snapshot),
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    )
}

#[gpui::test]
async fn an_unsummarized_stored_file_offers_summarize_now_and_shows_the_summary_when_it_arrives(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let held = HeldSummaries::start(&runtime);
    let (view, mut visual, id, _server) =
        open_chat_over_stored_file(cx, &runtime, summarizing_at(&held));
    open_stored_viewer(&view, &mut visual);
    wait_for_summarize_offer(&view, &mut visual);
    assert!(
        held.prompts().is_empty(),
        "opening the viewer asks for nothing"
    );

    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);

    assert_eq!(
        summary_shown(&view, &visual),
        (Some(SUMMARIZING.to_owned()), None),
        "the action is gone while the summary is made"
    );
    held.release();
    wait_for_summary(&view, &mut visual, SUMMARY);
    assert_eq!(summary_shown(&view, &visual).1, Some(REGENERATE));
    assert_eq!(held.prompts().len(), 1);
    assert_eq!(stored_file_summary(&id, STORED_TEXT), Some(done(SUMMARY)));
}

#[gpui::test]
async fn the_viewers_summary_comes_under_the_text_and_moves_nothing(cx: &mut TestAppContext) {
    the_viewers_summary_comes_under_the_text_and_moves_nothing_at(cx, WIDE);
}

#[gpui::test]
async fn the_viewers_summary_comes_under_the_text_and_moves_nothing_in_the_narrowest_window(
    cx: &mut TestAppContext,
) {
    the_viewers_summary_comes_under_the_text_and_moves_nothing_at(cx, NARROWEST);
}

fn the_viewers_summary_comes_under_the_text_and_moves_nothing_at(
    cx: &mut TestAppContext,
    window: (f32, f32),
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let held = HeldSummaries::start(&runtime);
    let (view, mut visual, _, _server) =
        open_chat_over_stored_file(cx, &runtime, summarizing_at(&held));
    resize(&mut visual, window);
    open_stored_viewer(&view, &mut visual);
    let placed = |visual: &mut VisualTestContext| {
        [
            ATTACHMENT_VIEWER_TEXT_SELECTOR,
            ATTACHMENT_VIEWER_COPY_SELECTOR,
        ]
        .map(|selector| bounds_of(visual, selector))
    };
    let [text, copy] = placed(&mut visual);

    wait_for_summarize_offer(&view, &mut visual);
    draw_again(&mut visual);
    assert_eq!(placed(&mut visual), [text, copy]);
    let summarize = bounds_of(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);
    assert_eq!(summarize.center().y, copy.center().y, "in the footer row");
    assert!(summarize.right() <= copy.left(), "{summarize:?} {copy:?}");
    assert!(copy.bottom() <= px(window.1), "{copy:?}");

    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);
    held.release();
    wait_for_summary(&view, &mut visual, SUMMARY);
    draw_again(&mut visual);

    assert_eq!(placed(&mut visual), [text, copy]);
    let summary = bounds_of(&mut visual, ATTACHMENT_VIEWER_SUMMARY_SELECTOR);
    assert!(
        summary.top() >= text.bottom() && summary.bottom() <= copy.top(),
        "{text:?} {summary:?} {copy:?}"
    );
}

#[gpui::test]
async fn regenerate_replaces_the_stored_summary_with_a_new_one(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let held = HeldSummaries::start(&runtime);
    let (view, mut visual, id, _server) =
        open_chat_over_stored_file(cx, &runtime, summarizing_at(&held));
    seed_file_summary(&id, &done(FIRST_SUMMARY));
    open_stored_viewer(&view, &mut visual);
    wait_for_summary(&view, &mut visual, FIRST_SUMMARY);
    assert_eq!(summary_shown(&view, &visual).1, Some(REGENERATE));

    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);

    assert_eq!(
        summary_shown(&view, &visual),
        (Some(FIRST_SUMMARY.to_owned()), None),
        "the summary stays shown, with no action, while it is regenerated"
    );
    assert!(
        viewed(&view, &visual).is_some_and(|viewed| viewed.regenerating),
        "the viewer says it regenerates"
    );
    held.release();
    wait_for_summary(&view, &mut visual, SUMMARY);
    assert_eq!(summary_shown(&view, &visual).1, Some(REGENERATE));
    assert!(viewed(&view, &visual).is_some_and(|viewed| !viewed.regenerating));
    assert_eq!(held.prompts().len(), 1);
}

#[gpui::test]
async fn a_restored_database_asks_for_its_own_summary_while_one_for_the_old_is_under_way(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let held = HeldSummaries::start(&runtime);
    let (view, mut visual, id, _server) =
        open_chat_over_stored_file(cx, &runtime, summarizing_at(&held));
    take_points(1);
    let point = indexed_points_newest_first().remove(0);
    let summarize = |visual: &mut VisualTestContext| {
        open_stored_viewer(&view, visual);
        wait_for_summarize_offer(&view, visual);
        click(visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);
    };
    summarize(&mut visual);
    wait_until(&mut visual, |_| held.prompts().len() == 1);
    keys(&mut visual, "escape");
    open_settings_at(&mut visual, Section::DataSecurity);
    show_listed_points(&view, &mut visual, 1);
    click(&mut visual, leak(restore_selector(&point)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);
    keys(&mut visual, "escape");

    summarize(&mut visual);

    wait_until(&mut visual, |_| held.prompts().len() == 2);
    held.release();
    wait_for_summary(&view, &mut visual, SUMMARY);
    assert_eq!(stored_file_summary(&id, STORED_TEXT), Some(done(SUMMARY)));
}

#[gpui::test]
async fn a_failed_summary_shows_its_reason_and_summarize_now_tries_again(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id, server) =
        open_chat_over_stored_file(cx, &runtime, Config::default());
    let crashed = ResponseTemplate::new(500).set_body_string("model crashed");
    file_summaries(&runtime, &server, crashed, Some(3));
    file_summaries(&runtime, &server, file_summary_reply(FIRST_SUMMARY), None);
    open_stored_viewer(&view, &mut visual);
    wait_for_summarize_offer(&view, &mut visual);

    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);

    wait_until(&mut visual, |visual| {
        summary_shown(&view, visual)
            .0
            .is_some_and(|text| text.starts_with("Summary failed: "))
    });
    let (shown, action) = summary_shown(&view, &visual);
    let shown = shown.expect("the failure is shown");
    assert!(
        shown.starts_with(
            "Summary failed: The server failed: model crashed.\nHTTP status 500 from http"
        ),
        "{shown}"
    );
    assert_eq!(action, Some(SUMMARIZE_NOW));
    assert_eq!(
        file_summary_requests(&runtime, &server),
        3,
        "a failed request is retried twice"
    );

    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);

    wait_for_summary(&view, &mut visual, FIRST_SUMMARY);
}

#[gpui::test]
async fn the_viewer_follows_a_summary_condensing_makes(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    let held = HeldSummaries::start(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_long_chat_over_stored_file(cx, &held, &server);
    send(&mut visual, "Go on");
    wait_until(&mut visual, |_| held.prompts().len() == 1);

    open_stored_viewer(&view, &mut visual);

    wait_for_summary(&view, &mut visual, SUMMARIZING);
    assert_eq!(
        summary_shown(&view, &visual).1,
        None,
        "a summary under way elsewhere is not asked for twice"
    );
    held.release();
    wait_for_summary(&view, &mut visual, SUMMARY);
    assert_eq!(summary_shown(&view, &visual).1, Some(REGENERATE));
}

#[gpui::test]
async fn with_condensing_off_the_viewer_has_no_summary_section(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let off = Config {
        summarization: SummarizationConfig {
            enabled: false,
            ..SummarizationConfig::default()
        },
        ..Config::default()
    };
    let (view, mut visual, _id, _server) = open_chat_over_stored_file(cx, &runtime, off);

    open_stored_viewer(&view, &mut visual);
    wait_until(&mut visual, |visual| {
        viewed(&view, visual).is_some_and(|viewed| viewed.details.ends_with("tokens"))
    });

    assert_eq!(summary_shown(&view, &visual), (None, None));
    assert!(rendered(&mut visual, ATTACHMENT_VIEWER_SUMMARY_SELECTOR).is_none());
}

/// Whether the viewer on screen keeps nothing under the text.
fn viewer_ends_at_its_text(visual: &mut VisualTestContext) -> bool {
    let viewer = bounds_of(visual, ATTACHMENT_VIEWER_SELECTOR);
    viewer.bottom() == bounds_of(visual, ATTACHMENT_VIEWER_TEXT_SELECTOR).bottom()
}

#[gpui::test]
async fn the_viewer_keeps_no_summary_room_for_a_draft_with_no_session(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    cx.executor().allow_parking();
    let config = Config {
        api_url: Some(mock_backend_url(&server)),
        ..Config::default()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, config, plaintext_startup());
    wait_for_backend_probe(&view, &mut visual);
    let (_files, paths) = files_on_disk(&[("notes.md", STORED_TEXT)]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("tokens"))
    });

    click(&mut visual, leak(thumbnail_selector(0)));
    draw_again(&mut visual);

    assert!(viewer_ends_at_its_text(&mut visual));
}

#[gpui::test]
async fn the_viewer_keeps_no_summary_room_without_a_connection(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let mut session = Session::default();
    let snapshot = build_snapshot_body("notes.md", STORED_TEXT);
    let file = session
        .tree
        .push(None, Message::new(Role::System, snapshot));
    session.tree.push(
        Some(file),
        Message::new(Role::User, "About notes".to_owned()),
    );
    let id = generate_session_id();
    db.insert_session(&id, &session, None)
        .expect("session is stored");
    drop(db);
    let startup = launch::acquire(&Target::explicit(&dir));
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, leak(row_selector(&id)));
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| !chat.messages().is_empty())
    });
    draw_again(&mut visual);

    open_stored_viewer(&view, &mut visual);
    draw_again(&mut visual);

    assert!(viewer_ends_at_its_text(&mut visual));
}

#[gpui::test]
async fn a_pending_thumbnail_without_a_summary_has_no_summary_section(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", STORED_TEXT)]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .all(|label| label.ends_with("tokens"))
            && !thumbnails(&view, visual).is_empty()
    });

    click(&mut visual, leak(thumbnail_selector(0)));
    wait_until(&mut visual, |visual| {
        viewed(&view, visual).is_some_and(|viewed| viewed.details.ends_with("tokens"))
    });

    assert_eq!(summary_shown(&view, &visual), (None, None));
    assert!(rendered(&mut visual, ATTACHMENT_VIEWER_SUMMARY_SELECTOR).is_none());
    assert_eq!(file_summary_requests(&runtime, &server), 0);
}

#[gpui::test]
async fn a_summary_an_earlier_build_never_finished_is_offered_again(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) =
        open_chat_over_stored_file(cx, &runtime, Config::default());
    file_summaries(&runtime, &server, file_summary_reply(FIRST_SUMMARY), None);
    stored_database()
        .execute_batch(&format!(
            "INSERT INTO file_summaries
             SELECT id, '{}', 'notes.md', '', 'pending', updated_at, updated_at
             FROM sessions WHERE id = '{id}'",
            content_hash_hex(STORED_TEXT.as_bytes())
        ))
        .expect("the row is stored");

    open_stored_viewer(&view, &mut visual);

    wait_for_summarize_offer(&view, &mut visual);
    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);
    wait_for_summary(&view, &mut visual, FIRST_SUMMARY);
    assert_eq!(file_summary_requests(&runtime, &server), 1);
}

fn composer_center(visual: &mut VisualTestContext) -> Point<gpui::Pixels> {
    rendered(visual, COMPOSER_CARD_SELECTOR)
        .expect("the composer is shown")
        .center()
}

fn paste_confirm(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, cx| chat.paste_confirm(cx))
}

fn paste_as_text_focused(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).paste_as_text_focused(window))
}

/// Pastes `text`, a path to an existing file, and waits for the row that asks about it, which
/// is shown once the file is found to exist.
fn paste_path(view: &Entity<AppView>, visual: &mut VisualTestContext, text: &str) {
    paste_into_composer(visual, text);
    wait_until(visual, |visual| paste_confirm(view, visual).is_some());
}

/// Gives the lookups of pasted paths, which run off the UI thread, time to end and be answered.
fn let_lookups_end(visual: &mut VisualTestContext) {
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(20));
        visual.run_until_parked();
    }
}

/// Presses `keystroke` in the focused element and runs nothing after it, so that the next key
/// comes before any lookup of a pasted path can end.
fn dispatch_key(visual: &mut VisualTestContext, keystroke: &'static str) {
    let keystroke = Keystroke::parse(keystroke).expect("the keystroke parses");
    visual.update(|window, cx| {
        window.dispatch_keystroke(keystroke, cx);
    });
}

fn paste_files(visual: &mut VisualTestContext, paths: &[PathBuf]) {
    focus_composer(visual);
    visual.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
            paths.iter().cloned().collect(),
        ))],
    });
    visual.simulate_keystrokes(PASTE_KEYS);
    visual.run_until_parked();
}

#[gpui::test]
async fn files_dragged_over_the_composer_tint_it_and_a_drop_attaches_them(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra")]);
    let composer = composer_center(&mut visual);
    assert_eq!(rendered(&mut visual, DROP_TO_ATTACH_SELECTOR), None);

    drag_files_over(&mut visual, composer, &paths);
    let words = rendered(&mut visual, DROP_TO_ATTACH_SELECTOR)
        .expect("the composer reads Drop files to attach");
    assert!(
        fill_of(&mut visual, words).is_some_and(|fill| !fill.is_transparent()),
        "the words cover what is attached already"
    );
    drag_files_over(&mut visual, gpui::point(gpui::px(2.), gpui::px(2.)), &paths);
    assert_eq!(rendered(&mut visual, DROP_TO_ATTACH_SELECTOR), None);

    drop_files(&mut visual, composer, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual) == ["notes.md, 11 B, 9 tokens"]
    });
    assert_eq!(rendered(&mut visual, DROP_TO_ATTACH_SELECTOR), None);
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
}

#[gpui::test]
async fn files_no_importer_reads_attach_wherever_they_are_dropped_and_any_other_drop_imports(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[(Role::User, "Hello")]);
    allow_library_reads(&visual);
    let (_files, paths) = files_on_disk(&[("ledger.csv", "zebra"), ("grace.json", DROPPED_CARD)]);
    let messages = rendered(&mut visual, MESSAGE_LIST_SELECTOR)
        .expect("the messages are shown")
        .center();
    let overlays = |visual: &mut VisualTestContext| {
        [ATTACH_DROP_OVERLAY_SELECTOR, IMPORT_DROP_OVERLAY_SELECTOR]
            .map(|selector| rendered(visual, selector).is_some())
    };

    drag_files_over(&mut visual, messages, &paths[..1]);
    assert_eq!(overlays(&mut visual), [true, false], "a table alone");
    drop_files(&mut visual, messages, &paths[..1]);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual) == ["ledger.csv, 5 B, 8 tokens"]
    });
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    assert_eq!(overlays(&mut visual), [false, false], "nothing is dragged");

    drag_files_over(&mut visual, messages, &paths);
    assert_eq!(overlays(&mut visual), [false, true], "a table and a card");
    drop_files(&mut visual, messages, &paths);
    let rows = import_rows(&view, &mut visual);
    assert!(
        matches!(&rows[0].state, RowState::Unreadable(reason)
            if reason.starts_with("Unsupported file extension")),
        "the table is listed with the reason it cannot be stored: {:?}",
        rows[0].state
    );
    assert_eq!(rows[1].name, "Grace Hopper");
    assert_eq!(thumbnails(&view, &visual).len(), 1, "nothing more attaches");
}

#[gpui::test]
async fn a_dropped_file_that_is_refused_says_so_inline(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (dir, _) = files_on_disk(&[]);
    type_message(&mut visual, "Look at this");
    let composer = composer_center(&mut visual);

    drop_files(&mut visual, composer, &[dir.path().join("gone.md")]);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    assert_eq!(refusals(&view, &visual), ["gone.md not found"]);
    assert!(rendered(&mut visual, ATTACH_REFUSAL_SELECTOR).is_some());
    assert_eq!(composer_text(&view, &visual), "Look at this");
}

#[gpui::test]
async fn with_attachments_turned_off_a_drop_and_a_paste_never_attach(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.files.enabled = false;
    let (view, mut visual, _) = open_chat_configured(cx, config, "http://127.0.0.1:9/v1", &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    let composer = composer_center(&mut visual);

    drag_files_over(&mut visual, composer, &paths);
    assert_eq!(rendered(&mut visual, DROP_TO_ATTACH_SELECTOR), None);
    drop_files(&mut visual, composer, &paths);
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Attachments are turned off.")
    );
    assert!(
        view.read_with(&visual, |view, _| view.library().is_none()),
        "a drop on the composer never opens the Library"
    );
    paste_files(&mut visual, &paths);
    select_all_and_clear(&mut visual);
    let text = paths[0].display().to_string();
    paste_into_composer(&mut visual, &text);

    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());
    assert_eq!(paste_confirm(&view, &visual), None);
    assert_eq!(
        composer_text(&view, &visual),
        text,
        "a pasted path is plain text"
    );
}

#[gpui::test]
async fn pasted_files_attach_directly_and_leave_the_draft_alone(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra"), ("plan.txt", "plan")]);
    type_message(&mut visual, "Look");

    paste_files(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        let shown = thumbnails(&view, visual);
        shown.len() == 2 && shown.iter().all(|label| label.ends_with("tokens"))
    });

    assert_eq!(paste_confirm(&view, &visual), None);
    assert_eq!(composer_text(&view, &visual), "Look");
}

#[gpui::test]
async fn a_pasted_path_is_pasted_then_asked_about_with_paste_as_text_focused_and_enter_keeps_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra")]);
    let text = paths[0].display().to_string();

    paste_path(&view, &mut visual, &text);

    assert_eq!(
        paste_confirm(&view, &visual).as_deref(),
        Some("Attach notes.md (11 B)?")
    );
    assert!(paste_as_text_focused(&view, &mut visual));
    assert_eq!(
        composer_text(&view, &visual),
        text,
        "the text is pasted at once"
    );
    activate_focused(&mut visual);

    assert_eq!(composer_text(&view, &visual), text);
    assert_eq!(paste_confirm(&view, &visual), None);
    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn escape_on_the_confirm_keeps_the_text_and_attaches_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    let text = paths[0].display().to_string();

    paste_path(&view, &mut visual, &text);
    press(&mut visual, "escape");

    assert_eq!(composer_text(&view, &visual), text);
    assert_eq!(paste_confirm(&view, &visual), None);
    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn attach_on_the_confirm_takes_exactly_the_pasted_text_out_and_attaches_the_file(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra")]);
    let pasted = format!("\"{}\"", paths[0].display());
    type_message(&mut visual, "See ");

    paste_path(&view, &mut visual, &pasted);
    assert_eq!(composer_text(&view, &visual), format!("See {pasted}"));
    click(&mut visual, PASTE_ATTACH_SELECTOR);

    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual) == ["notes.md, 11 B, 9 tokens"]
    });
    assert_eq!(composer_text(&view, &visual), "See ");
    assert_eq!(paste_confirm(&view, &visual), None);
}

#[gpui::test]
async fn the_paste_as_text_button_keeps_the_text_where_it_was_pasted(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    let text = paths[0].display().to_string();
    type_message(&mut visual, "See ");

    paste_path(&view, &mut visual, &text);
    click(&mut visual, PASTE_AS_TEXT_SELECTOR);

    assert_eq!(composer_text(&view, &visual), format!("See {text}"));
    assert_eq!(paste_confirm(&view, &visual), None);
}

#[gpui::test]
async fn quoted_paths_file_uris_and_surrounding_whitespace_are_offered_for_attaching(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("my notes.md", "zebra")]);
    let plain = paths[0].display().to_string();
    let uri = format!("file://{}", plain.replace(' ', "%20"));

    for pasted in [
        format!("\"{plain}\""),
        format!("'{plain}'"),
        format!("  {plain}\n"),
        uri,
    ] {
        paste_path(&view, &mut visual, &pasted);
        assert_eq!(
            paste_confirm(&view, &visual).as_deref(),
            Some("Attach my notes.md (5 B)?"),
            "{pasted:?}"
        );
        press(&mut visual, "escape");
        assert_eq!(composer_text(&view, &visual), pasted);
        select_all_and_clear(&mut visual);
    }
}

#[gpui::test]
async fn any_other_paste_is_plain_text_with_no_prompt(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (dir, paths) = files_on_disk(&[("a.md", "a"), ("b.md", "b")]);
    let (first, second) = (paths[0].display(), paths[1].display());
    let cases = [
        "just some prose".to_owned(),
        dir.path().join("gone.md").display().to_string(),
        dir.path().display().to_string(),
        format!("{first}\n{second}"),
        format!("see {first}"),
        "a.md".to_owned(),
        format!("\"{first}"),
    ];

    for pasted in cases {
        paste_into_composer(&mut visual, &pasted);
        assert_eq!(composer_text(&view, &visual), pasted, "pasted at once");
        let_lookups_end(&mut visual);
        assert_eq!(paste_confirm(&view, &visual), None, "{pasted:?}");
        assert_eq!(composer_text(&view, &visual), pasted);
        select_all_and_clear(&mut visual);
    }
    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());
}

#[gpui::test]
async fn a_pasted_path_replaces_the_selection_as_a_paste_does(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    let text = paths[0].display().to_string();
    type_message(&mut visual, "replace me");
    press(&mut visual, SELECT_ALL_KEYS);

    // Clicking the field to focus it would drop the selection, so the key alone pastes.
    visual.write_to_clipboard(ClipboardItem::new_string(text.clone()));
    visual.simulate_keystrokes(PASTE_KEYS);
    assert_eq!(composer_text(&view, &visual), text);
    wait_until(&mut visual, |visual| paste_confirm(&view, visual).is_some());
    activate_focused(&mut visual);

    assert_eq!(composer_text(&view, &visual), text);
}

#[gpui::test]
async fn a_second_paste_closes_the_open_question_and_keeps_both_texts(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("one.md", "1"), ("two.md", "22")]);
    let (first, second) = (
        paths[0].display().to_string(),
        paths[1].display().to_string(),
    );

    paste_path(&view, &mut visual, &first);
    focus_composer(&mut visual);
    paste_into_composer(&mut visual, &second);
    wait_until(&mut visual, |visual| {
        paste_confirm(&view, visual).as_deref() == Some("Attach two.md (2 B)?")
    });

    assert_eq!(composer_text(&view, &visual), format!("{first}{second}"));
    assert!(paste_as_text_focused(&view, &mut visual));
    click(&mut visual, PASTE_ATTACH_SELECTOR);
    assert_eq!(
        composer_text(&view, &visual),
        first,
        "only the second paste is taken out"
    );
}

#[gpui::test]
async fn enter_right_after_pasting_a_path_sends_the_pasted_text(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    let text = paths[0].display().to_string();
    type_message(&mut visual, "Read ");
    visual.write_to_clipboard(ClipboardItem::new_string(text.clone()));

    dispatch_key(&mut visual, PASTE_KEYS);
    // Runs the work the key starts only after it is handled.
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    let_lookups_end(&mut visual);

    assert!(
        stored_messages(&id).contains(&(Role::User, format!("Read {text}"))),
        "{:?}",
        stored_messages(&id)
    );
    assert_eq!(paste_confirm(&view, &visual), None, "the lookup is dropped");
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn typing_before_the_lookup_ends_drops_the_question_and_keeps_the_text_in_order(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    let text = paths[0].display().to_string();
    focus_composer(&mut visual);
    visual.write_to_clipboard(ClipboardItem::new_string(text.clone()));

    dispatch_key(&mut visual, PASTE_KEYS);
    dispatch_key(&mut visual, "!");
    let_lookups_end(&mut visual);

    assert_eq!(paste_confirm(&view, &visual), None);
    assert_eq!(composer_text(&view, &visual), format!("{text}!"));
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn a_lookup_that_ends_after_the_focus_left_the_composer_asks_nothing(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    let text = paths[0].display().to_string();
    focus_composer(&mut visual);
    visual.write_to_clipboard(ClipboardItem::new_string(text.clone()));

    dispatch_key(&mut visual, PASTE_KEYS);
    dispatch_key(&mut visual, PANE_FOCUS_KEYS[1]);
    let_lookups_end(&mut visual);

    assert_eq!(paste_confirm(&view, &visual), None);
    assert!(!paste_as_text_focused(&view, &mut visual));
    assert_eq!(composer_text(&view, &visual), text);
}

#[gpui::test]
async fn switching_sessions_closes_the_question(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("First", 1), ("Second", 1)]);
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
    click_row(&mut visual, &ids[0]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    paste_path(&view, &mut visual, &paths[0].display().to_string());

    click_row(&mut visual, &ids[1]);

    assert_eq!(
        view.read_with(&visual, |view, _| view.open_session_id().map(str::to_owned)),
        Some(ids[1].clone())
    );
    assert_eq!(paste_confirm(&view, &visual), None);
    assert!(!paste_as_text_focused(&view, &mut visual));
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn a_viewer_that_cannot_read_the_settings_says_so_and_offers_no_summary_action(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id, server) =
        open_chat_over_stored_file(cx, &runtime, Config::default());
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");

    open_stored_viewer(&view, &mut visual);
    wait_until(&mut visual, |visual| {
        summary_shown(&view, visual)
            .0
            .is_some_and(|text| text.starts_with("The summary could not be read: "))
    });

    let (shown, action) = summary_shown(&view, &visual);
    assert!(
        shown.as_deref().is_some_and(|text| text.contains("config")),
        "the reason names what could not be read: {shown:?}"
    );
    assert_eq!(
        action, None,
        "nothing is offered while the state is unknown"
    );
    assert_eq!(file_summary_requests(&runtime, &server), 0);
}

#[gpui::test]
async fn summarize_now_after_condensing_was_turned_off_asks_for_nothing_and_drops_the_section(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id, server) =
        open_chat_over_stored_file(cx, &runtime, Config::default());
    file_summaries(&runtime, &server, file_summary_reply(FIRST_SUMMARY), None);
    open_stored_viewer(&view, &mut visual);
    wait_for_summarize_offer(&view, &mut visual);
    let mut config = saved_config();
    config.summarization.enabled = false;
    adamantine_config::save(&config).expect("config is saved");

    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);

    wait_until(&mut visual, |visual| {
        summary_shown(&view, visual) == (None, None)
    });
    assert!(rendered(&mut visual, ATTACHMENT_VIEWER_SUMMARY_SELECTOR).is_none());
    assert_eq!(file_summary_requests(&runtime, &server), 0);
}

#[gpui::test]
async fn a_pending_thumbnail_shows_the_sessions_summary_of_the_same_text_and_offers_no_action(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, server) =
        open_chat_over_stored_file(cx, &runtime, Config::default());
    seed_file_summary(&id, &done(FIRST_SUMMARY));
    let (_files, paths) = files_on_disk(&[("again.md", STORED_TEXT)]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .all(|label| label.ends_with("tokens"))
            && !thumbnails(&view, visual).is_empty()
    });

    click(&mut visual, leak(thumbnail_selector(0)));
    wait_for_summary(&view, &mut visual, FIRST_SUMMARY);

    assert_eq!(summary_shown(&view, &visual).1, None);
    assert_eq!(file_summary_requests(&runtime, &server), 0);
}

#[gpui::test]
async fn a_pasted_path_whose_file_is_refused_at_attach_says_so_and_attaches_nothing(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("blob.bin", "\u{0}")]);
    std::fs::write(&paths[0], [0xff, 0xfe, 0x00]).expect("binary file is written");
    let text = paths[0].display().to_string();

    paste_path(&view, &mut visual, &text);
    click(&mut visual, PASTE_ATTACH_SELECTOR);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    assert_eq!(refusals(&view, &visual), ["blob.bin is not text or a PDF"]);
    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());
    assert_eq!(paste_confirm(&view, &visual), None);
}

#[gpui::test]
async fn a_drop_of_several_files_keeps_them_under_the_cap_in_the_order_dropped(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    let held = hold_slow_counts(&runtime, &server);
    cx.executor().allow_parking();
    let mut config = Config::default();
    config.files.per_message_bytes = 10;
    let (view, mut visual, _) = open_chat_configured(cx, config, &held.api_url, &[]);
    wait_for_strip_reading(&view, &mut visual, "7 / 8,192 tokens");
    let (_files, paths) = files_on_disk(&[("first.md", "slow12"), ("second.md", "78901")]);
    let composer = composer_center(&mut visual);

    drop_files(&mut visual, composer, &paths);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(1))
    });
    held.release();
    wait_until(&mut visual, |visual| {
        !refusals(&view, visual).is_empty()
            && thumbnails(&view, visual)
                .iter()
                .all(|label| label.ends_with("tokens"))
    });

    assert_eq!(
        thumbnails(&view, &visual),
        ["first.md, 6 B, 7 tokens"],
        "the file dropped first is kept though it was read last"
    );
    assert_eq!(
        refusals(&view, &visual),
        ["Attachments would total 11 B; the limit per message is 10 B"]
    );
}

#[gpui::test]
async fn attaching_without_a_connection_refuses_each_file_as_uncountable(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra")]);
    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    chat.update(&mut visual, |chat, cx| {
        chat.disconnect("the server went away".to_owned(), cx);
    });

    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    assert_eq!(
        refusals(&view, &visual),
        ["notes.md was not attached: the app is not connected to a server"]
    );
    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());
}

#[gpui::test]
async fn a_file_dialog_that_fails_says_so_in_the_attachment_area(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    type_message(&mut visual, "Draft");

    click(&mut visual, ATTACH_SELECTOR);
    fail_path_prompt(&mut visual);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    let shown = refusals(&view, &visual);
    assert!(
        shown.len() == 1 && shown[0].starts_with("Could not open the file dialog: "),
        "{shown:?}"
    );
    assert_eq!(composer_text(&view, &visual), "Draft");
}

/// Sets the limit `number`, found in Settings by `query`, to `value`, and closes Settings.
fn set_limit(visual: &mut VisualTestContext, query: &str, number: NumberSetting, value: &str) {
    open_settings(visual);
    find_setting(visual, query);
    type_into(visual, number_selector(number), value);
    keys(visual, "escape");
    assert!(!dialog_open(visual), "Settings closes");
}

#[gpui::test]
async fn a_per_file_limit_changed_in_settings_holds_the_next_file_attached(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", &"zebra ".repeat(200))]);

    set_limit(&mut visual, "per-file", NumberSetting::PerFileBytes, "1");
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    assert_eq!(
        refusals(&view, &visual),
        ["notes.md is 1.2 KB; the limit per file is 1.0 KB"]
    );
}

#[gpui::test]
async fn a_per_message_limit_changed_in_settings_holds_the_next_files_attached(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("one.md", "123456"), ("two.md", &"zebra ".repeat(200))]);

    set_limit(
        &mut visual,
        "per-message",
        NumberSetting::PerMessageBytes,
        "1",
    );
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    assert_eq!(
        refusals(&view, &visual),
        ["Attachments would total 1.2 KB; the limit per message is 1.0 KB"]
    );
    assert_eq!(thumbnails(&view, &visual), ["one.md, 6 B, 7 tokens"]);
}

#[gpui::test]
async fn a_context_size_changed_in_settings_holds_the_next_file_attached(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra zebra")]);

    set_limit(&mut visual, "context size", NumberSetting::ContextSize, "8");
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    assert_eq!(
        refusals(&view, &visual),
        ["notes.md is 9 tokens; the context limit is 8"]
    );
}

#[gpui::test]
async fn a_file_summary_prompt_changed_in_settings_is_sent_with_the_next_summary(
    cx: &mut TestAppContext,
) {
    const PROMPT: &str = "Name every zebra.";
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id, server) =
        open_chat_over_stored_file(cx, &runtime, Config::default());
    file_summaries(&runtime, &server, file_summary_reply(FIRST_SUMMARY), None);
    open_settings(&mut visual);
    find_setting(&mut visual, "file summary prompt");
    activate_window(&mut visual);
    click(&mut visual, prompt_selector(PromptKind::File));
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, PROMPT);
    keys(&mut visual, filter_shortcut());
    // The first empties the search.
    keys(&mut visual, "escape escape");
    assert!(!dialog_open(&mut visual), "Settings closes");

    open_stored_viewer(&view, &mut visual);
    wait_for_summarize_offer(&view, &mut visual);
    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);
    wait_for_summary(&view, &mut visual, FIRST_SUMMARY);

    let sent: Vec<String> = runtime
        .block_on(server.received_requests())
        .expect("requests are recorded")
        .iter()
        .filter(|request| request.url.path() == "/v1/completions")
        .map(|request| String::from_utf8_lossy(&request.body).into_owned())
        .filter(|body| body.contains(FILE_REQUEST_START))
        .collect();
    assert!(
        sent.len() == 1 && sent[0].contains(PROMPT),
        "the summary request carries the new prompt: {sent:?}"
    );
}

#[gpui::test]
async fn stopping_a_condensing_leaves_the_summary_the_viewer_asked_for_to_finish(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    let held = HeldSummaries::start(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_long_chat_over_stored_file(cx, &held, &server);
    open_stored_viewer(&view, &mut visual);
    wait_for_summarize_offer(&view, &mut visual);
    click(&mut visual, ATTACHMENT_VIEWER_SUMMARIZE_SELECTOR);
    wait_until(&mut visual, |_| held.prompts().len() == 1);
    press(&mut visual, "escape");

    send(&mut visual, "Go on");
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| {
            chat.drawn_writing_status() == Some("Condensing the session\u{2026}")
        })
    });
    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(stored_file_summary(&id, STORED_TEXT), None);
    held.release();
    wait_until(&mut visual, |_| {
        stored_file_summary(&id, STORED_TEXT) == Some(done(SUMMARY))
    });
    let file_requests = held
        .prompts()
        .iter()
        .filter(|prompt| prompt.starts_with(FILE_REQUEST_START))
        .count();
    assert_eq!(file_requests, 1);
}

#[gpui::test]
async fn a_long_name_is_cut_and_the_token_count_beside_it_never_is(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    resize(&mut visual, NARROWEST);
    let name = format!("{}.md", "very-long-name-".repeat(8));
    let (_files, paths) = files_on_disk(&[(&name, "zebra"), ("a.md", "zebra")]);

    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            == [
                format!("{name}, 5 B, 8 tokens"),
                "a.md, 5 B, 8 tokens".to_owned(),
            ]
    });
    draw_again(&mut visual);

    let chip = bounds_of(&mut visual, "chat-attachment-0");
    let count = bounds_of(&mut visual, "chat-attachment-0-count");
    let short = bounds_of(&mut visual, "chat-attachment-1-count");
    assert_eq!(count.size, short.size);
    assert!(
        count.left() > chip.left() && count.right() <= chip.right(),
        "{count:?} {chip:?}"
    );
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    let (before, after) = (chip.left() - card.left(), card.right() - chip.right());
    assert!(after >= before, "{chip:?} {card:?}");
}

#[gpui::test]
async fn a_refused_files_line_goes_when_its_dismiss_button_is_pressed(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
    let (dir, paths) = files_on_disk(&[("one.bin", ""), ("two.bin", "")]);
    for path in &paths {
        std::fs::write(path, [0xff, 0xfe, 0x00]).expect("binary file is written");
    }
    type_message(&mut visual, "Keep me");
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| refusals(&view, visual).len() == 2);
    draw_again(&mut visual);
    let second = refusals(&view, &visual)[1].clone();
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    let dismissals = spoken(&mut visual, "Button")
        .into_iter()
        .filter(|(name, _)| name == "Dismiss")
        .count();
    assert_eq!(dismissals, 2);

    click(&mut visual, "chat-attach-refusal-dismiss-0");

    assert_eq!(refusals(&view, &visual), [second]);
    let shorter = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    assert!(
        shorter.size.height < card.size.height,
        "{shorter:?} {card:?}"
    );
    assert_eq!(composer_text(&view, &visual), "Keep me");
    drop(dir);
}

#[gpui::test]
async fn many_files_scroll_inside_the_card_which_keeps_send_in_the_window(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    for window in [NARROWEST, WIDE] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual, _, _server) = open_counting_chat(cx, &runtime, &[]);
        resize(&mut visual, window);
        let names: Vec<String> = (0..30).map(|number| format!("file-{number}.md")).collect();
        let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "x")).collect();
        let (_files, mut paths) = files_on_disk(&files);
        let (_binary, binary) = files_on_disk(&[("last.bin", "")]);
        std::fs::write(&binary[0], [0xff, 0xfe, 0x00]).expect("binary file is written");
        paths.extend(binary);

        attach(&mut visual, &paths);
        wait_until(&mut visual, |visual| {
            thumbnails(&view, visual).len() == 30 && refusals(&view, visual).len() == 1
        });
        settle_stored_work(&mut visual);
        draw_again(&mut visual);

        let files = bounds_of(&mut visual, "composer-files");
        assert!(files.size.height <= px(130.), "{window:?} {files:?}");
        let send = bounds_of(&mut visual, SEND_SELECTOR);
        assert!(send.bottom() <= px(window.1), "{window:?} {send:?}");
        let refusal = bounds_of(&mut visual, ATTACH_REFUSAL_SELECTOR);
        assert!(
            refusal.top() >= files.top() && refusal.bottom() <= files.bottom(),
            "{window:?} the new refusal is in view: {refusal:?} {files:?}"
        );

        focus_composer(&mut visual);
        press(&mut visual, "tab");
        draw_again(&mut visual);
        draw_again(&mut visual);
        assert!(thumbnail_focused(&view, &mut visual, 0), "{window:?}");
        let first = bounds_of(&mut visual, "chat-attachment-0");
        assert!(
            first.top() >= files.top() && first.bottom() <= files.bottom(),
            "{window:?} the focused file is in view: {first:?} {files:?}"
        );
    }
}

#[gpui::test]
async fn the_files_room_shows_a_refusal_once_as_it_comes_and_once_as_reading_ends(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, server) = open_counting_chat(cx, &runtime, &[]);
    resize(&mut visual, NARROWEST);
    let counted = ResponseTemplate::new(200).set_body_json(json!({ "tokens": vec![0; 9] }));
    let held_count = hold_tokenizer(&runtime, &server, "slow", counted);
    let (files, mut paths) = files_on_disk(&[("slow.md", "slow words")]);
    paths.extend((0..12).map(|number| files.path().join(format!("gone-{number}.md"))));
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| refusals(&view, visual).len() == 12);
    draw_again(&mut visual);
    let room = bounds_of(&mut visual, "composer-files");
    let last_is_shown = |visual: &mut VisualTestContext| {
        bounds_of(visual, "chat-attach-refusal-dismiss-11").bottom() <= room.bottom()
    };
    assert!(last_is_shown(&mut visual), "a new refusal is in view");

    visual.simulate_event(gpui::ScrollEvent {
        position: room.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(1000.))),
        ..gpui::ScrollEvent::default()
    });
    for _ in 0..2 {
        view.read_with(&visual, |view, _| view.chat().clone())
            .update(&mut visual, |_, cx| cx.notify());
        draw_again(&mut visual);
    }

    assert_eq!(thumbnails(&view, &visual), ["slow.md, Reading\u{2026}"]);
    let first = bounds_of(&mut visual, "chat-attachment-0");
    assert!(first.top() >= room.top(), "the user scrolled up: {first:?}");
    drop(held_count);
    wait_until(&mut visual, |visual| {
        !thumbnails(&view, visual)[0].contains("Reading")
    });
    draw_again(&mut visual);
    assert!(last_is_shown(&mut visual), "reading ended");
}
