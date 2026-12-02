//! Attaching files to the composer from the dialog, and sending them as file snapshots ahead of
//! the user message.

use std::time::Duration;

use adamantine_core::config::Config;
use adamantine_core::files::build_snapshot_body;
use adamantine_core::session::Role;
use adamantine_gui::app_view::{ATTACH_FILES_KEYS, AppView};
use adamantine_gui::chat_view::{
    ATTACH_REFUSAL_SELECTOR, ATTACH_SELECTOR, AttachedFile, RETRY_SELECTOR,
    attachment_chip_selector, author_selector, body_selector,
};
use adamantine_gui::settings_modal::SHOW_THINKING_SELECTOR;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;
use tokio::runtime::Runtime;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::*;

/// What every tokenize request counts besides the words, so a count by the server tokenizer can
/// never be mistaken for the character estimate.
const BASE_TOKENS: usize = 7;

/// Opens a chat on a server whose tokenizer answers, and waits until the chat counts with it.
fn open_counting_chat(
    cx: &mut TestAppContext,
    runtime: &Runtime,
    messages: &[(Role, &str)],
) -> (
    Entity<AppView>,
    VisualTestContext,
    String,
    wiremock::MockServer,
) {
    let server = probed_server(runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    mount_replies(runtime, &server, &["Read it."]);
    cx.executor().allow_parking();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), messages);
    wait_for_strip(&view, &mut visual, |strip| {
        strip == format!("{BASE_TOKENS} / 8,192 tokens")
    });
    (view, visual, id, server)
}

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
        thumbnails(&view, visual) == ["notes.md \u{b7} 11 B \u{b7} 9 tokens"]
    });
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn the_shortcut_and_the_slash_command_open_the_same_dialog(cx: &mut TestAppContext) {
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

    submit(&mut visual, "/attach");
    assert!(visual.did_prompt_for_paths(), "/attach opens the dialog");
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
    submit(&mut visual, "/attach");
    assert!(!visual.did_prompt_for_paths(), "/attach opens no dialog");
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Attachments are turned off.")
    );
    type_message(&mut visual, "/");
    let listed = drawer_commands(&view, &visual);
    assert!(!listed.is_empty(), "the drawer lists the other commands");
    assert!(!listed.contains(&"/attach"), "{listed:?}");
}

/// Makes the server tokenizer take `delay` to count any text holding `marker`, as `tokens`.
fn slow_tokenizer(
    runtime: &Runtime,
    server: &wiremock::MockServer,
    marker: &str,
    tokens: usize,
    delay: Duration,
) {
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .and(body_string_contains(marker))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "tokens": vec![0; tokens] }))
                    .set_delay(delay),
            )
            .with_priority(1)
            .mount(server),
    );
}

#[gpui::test]
async fn a_file_read_after_attachments_are_turned_off_is_refused(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, server) = open_counting_chat(cx, &runtime, &[]);
    slow_tokenizer(&runtime, &server, "slow", 9, Duration::from_millis(1500));
    let (_files, paths) = files_on_disk(&[("slow.md", "slow words")]);
    attach(&mut visual, &paths);
    visual.run_until_parked();
    assert_eq!(
        thumbnails(&view, &visual),
        ["slow.md \u{b7} Reading\u{2026}"]
    );

    let mut config = saved_config();
    config.files.enabled = false;
    adamantine_config::save(&config).expect("config is saved");
    open_settings(&mut visual);
    click(&mut visual, SHOW_THINKING_SELECTOR);
    keys(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, ATTACH_SELECTOR), None);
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

    wait_until(&mut visual, |visual| thumbnails(&view, visual).len() == 1);
    assert_eq!(
        thumbnails(&view, &visual),
        ["notes.md \u{b7} 5 B \u{b7} 8 tokens"]
    );
    let mut shown = refusals(&view, &visual);
    shown.sort();
    assert_eq!(shown, ["blob.bin isn't text or a PDF", "gone.md not found"]);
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
        thumbnails(&view, visual) == ["one.md \u{b7} 6 B \u{b7} 7 tokens"]
    });
    attach(&mut visual, &paths[1..]);
    wait_until(&mut visual, |visual| !refusals(&view, visual).is_empty());

    assert_eq!(
        refusals(&view, &visual),
        ["Attachments would total 11 B; the limit per message is 10 B"]
    );
    assert_eq!(
        thumbnails(&view, &visual),
        ["one.md \u{b7} 6 B \u{b7} 7 tokens"]
    );
}

#[gpui::test]
async fn the_cap_keeps_the_files_attached_first_whichever_is_read_first(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    slow_tokenizer(&runtime, &server, "slow", 7, Duration::from_millis(1000));
    cx.executor().allow_parking();
    let mut config = Config::default();
    config.files.per_message_bytes = 10;
    let (view, mut visual, _) = open_chat_configured(cx, config, &mock_backend_url(&server), &[]);
    wait_for_strip_reading(&view, &mut visual, "7 / 8,192 tokens");
    let (_files, paths) = files_on_disk(&[("first.md", "slow12"), ("second.md", "78901")]);

    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        !refusals(&view, visual).is_empty()
            && thumbnails(&view, visual)
                .iter()
                .all(|label| label.ends_with("tokens"))
    });

    assert_eq!(
        thumbnails(&view, &visual),
        ["first.md \u{b7} 6 B \u{b7} 7 tokens"],
        "the file attached first is kept though it was read last"
    );
    assert_eq!(
        refusals(&view, &visual),
        ["Attachments would total 11 B; the limit per message is 10 B"]
    );
}

fn send_unavailable(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, cx| {
        chat.send_unavailable_reason(cx)
            .map(|reason| reason.to_string())
    })
}

#[gpui::test]
async fn send_waits_for_a_file_being_read_whose_tokens_the_estimate_then_adds(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, server) = open_counting_chat(cx, &runtime, &[]);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .and(body_string_contains("slow"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "tokens": vec![0; 40] }))
                    .set_delay(Duration::from_millis(1500)),
            )
            .with_priority(1)
            .mount(&server),
    );
    let (_files, paths) = files_on_disk(&[("slow.md", "slow zebra")]);
    type_message(&mut visual, "Have a look");
    wait_for_strip_reading(&view, &mut visual, "7 / 8,192 tokens");

    attach(&mut visual, &paths);
    visual.run_until_parked();

    assert_eq!(
        thumbnails(&view, &visual),
        ["slow.md \u{b7} Reading\u{2026}"]
    );
    assert_eq!(
        send_unavailable(&view, &visual).as_deref(),
        Some("Wait for the attached files to be read.")
    );
    press_enter(&mut visual);
    assert_eq!(
        composer_text(&view, &visual),
        "Have a look",
        "nothing is sent"
    );
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual) == ["slow.md \u{b7} 10 B \u{b7} 40 tokens"]
    });
    assert_eq!(send_unavailable(&view, &visual), None);
    wait_for_strip_reading(&view, &mut visual, "47 / 8,192 tokens");
}

fn thumbnail_focused(view: &Entity<AppView>, visual: &mut VisualTestContext, index: usize) -> bool {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| chat.read(cx).thumbnail_focused(index, window))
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

    assert_eq!(
        thumbnails(&view, &visual),
        ["two.md \u{b7} 1 B \u{b7} 7 tokens"]
    );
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
                vec!["notes.md \u{b7} 10 B".to_owned()]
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
    assert!(chip.top() < author.bottom(), "{chip:?} {author:?}");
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
                vec!["a.md \u{b7} 4 B".to_owned()]
            ),
            (Role::Assistant, "Noted.".to_owned(), Vec::new()),
            (
                Role::System,
                String::new(),
                vec!["a.md \u{b7} 4 B".to_owned(), "b.md \u{b7} 2 B".to_owned()]
            ),
        ]
    );
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.row_label(2, cx)).as_deref(),
        Some("File")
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
    assert_eq!(
        thumbnails(&view, &visual),
        ["notes.md \u{b7} 10 B \u{b7} 7 tokens"]
    );
    assert_eq!(stored_messages(&id), Vec::new());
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
    new_chat_with(&view, &mut visual, ADA_SLUG);
    let id = open_id(&view, &visual).expect("the new chat is open");
    let greeting = stored_messages(&id);
    let (_files, paths) = files_on_disk(&[("notes.md", "NOTES TEXT")]);
    attach(&mut visual, &paths);
    wait_until(&mut visual, |visual| {
        thumbnails(&view, visual)
            .iter()
            .any(|label| label.ends_with("tokens"))
    });
    corrupt_stored_card(ADA_SLUG);

    type_message(&mut visual, "Summarise it");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    assert_eq!(
        stored_messages(&id),
        greeting,
        "a send whose prompt cannot be built stores neither the file nor the text"
    );
    assert_eq!(composer_text(&view, &visual), "Summarise it");
    assert_eq!(
        thumbnails(&view, &visual),
        ["notes.md \u{b7} 10 B \u{b7} 7 tokens"]
    );
}

#[gpui::test]
async fn removing_a_file_being_read_decides_the_file_read_after_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, server) = open_counting_chat(cx, &runtime, &[]);
    slow_tokenizer(&runtime, &server, "slow", 9, Duration::from_secs(30));
    let (_files, paths) = files_on_disk(&[("slow.md", "slow words"), ("fast.md", "fast")]);
    type_message(&mut visual, "Have a look");
    attach(&mut visual, &paths);
    wait_until(&mut visual, |_| {
        runtime
            .block_on(server.received_requests())
            .expect("requests are recorded")
            .iter()
            .any(|request| String::from_utf8_lossy(&request.body).contains("fast"))
    });
    // Lets the read of fast.md end, so it waits behind slow.md.
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(50));
        visual.run_until_parked();
    }
    assert_eq!(
        thumbnails(&view, &visual),
        [
            "slow.md \u{b7} Reading\u{2026}",
            "fast.md \u{b7} Reading\u{2026}"
        ]
    );

    focus_composer(&mut visual);
    press(&mut visual, "tab");
    assert!(thumbnail_focused(&view, &mut visual, 0));
    press(&mut visual, "delete");

    assert_eq!(
        thumbnails(&view, &visual),
        ["fast.md \u{b7} 4 B \u{b7} 7 tokens"]
    );
    assert_eq!(send_unavailable(&view, &visual), None);
}
