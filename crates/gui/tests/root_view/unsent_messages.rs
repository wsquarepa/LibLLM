//! A message typed and not sent: it waits in its own session, and closing the window asks first.

use adamantine_gui::app_view::FEEDBACK_REPORT_SELECTOR;
use adamantine_gui::chat_view::ATTACH_SELECTOR;
use adamantine_gui::sidebar::NEW_CHAT_SELECTOR;
use gpui::TestAppContext;
use tokio::runtime::Runtime;

use crate::message_edits::two_chats;
use crate::support::*;

#[gpui::test]
async fn an_unsent_message_and_its_files_wait_in_the_session_they_were_made_in(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = two_chats();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    click_row(&mut visual, &ids[0]);
    type_message(&mut visual, "For the first");
    attach(&mut visual, &paths);
    visual.run_until_parked();

    click_row(&mut visual, &ids[1]);
    settle_stored_work(&mut visual);

    assert_eq!(composer_text(&view, &visual), "");
    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());

    type_message(&mut visual, "For the second");
    click_row(&mut visual, &ids[0]);

    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(0))
    });
    assert_eq!(composer_text(&view, &visual), "For the first");
    assert!(thumbnails(&view, &visual)[0].starts_with("notes.md"));

    click_row(&mut visual, &ids[1]);

    assert_eq!(composer_text(&view, &visual), "For the second");
    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());
}

#[gpui::test]
async fn files_are_attached_in_the_session_their_dialog_was_opened_in(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = two_chats();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    click_row(&mut visual, &ids[0]);
    click(&mut visual, ATTACH_SELECTOR);

    click_row(&mut visual, &ids[1]);
    visual.simulate_path_prompt_response(move |_| Some(paths));
    settle_stored_work(&mut visual);

    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());
    click_row(&mut visual, &ids[0]);
    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(0))
    });
    assert!(thumbnails(&view, &visual)[0].starts_with("notes.md"));
}

#[gpui::test]
async fn closing_the_window_over_an_unsent_message_in_any_session_is_refused_once(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for elsewhere in [false, true] {
        let _data_dir = isolated_data_dir();
        let (startup, ids) = two_chats();
        let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        click_row(&mut visual, &ids[0]);
        type_message(&mut visual, "Not sent");
        if elsewhere {
            click_row(&mut visual, &ids[1]);
        }
        let sidebar = view.read_with(&visual, |view, _| view.sidebar().clone());
        sidebar.update_in(&mut visual, |sidebar, window, cx| {
            sidebar.begin_rename(&ids[0], window, cx);
        });
        visual.simulate_input("Renamed");
        press(&mut visual, "enter");

        assert!(!visual.simulate_close());
        wait_until(&mut visual, |visual| {
            cx.update(|cx| cx.windows().is_empty())
                || rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
        });

        assert_eq!(cx.update(|cx| cx.windows().len()), 1, "{elsewhere}");
        assert_report_text(
            &feedback,
            "A message is not sent",
            &[
                "\u{201c}Renamed\u{201d}",
                "Closing the window again discards it.",
            ],
        );
        assert!(!visual.simulate_close(), "the window waits for the backup");
        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    }
}

#[gpui::test]
async fn a_close_refused_for_two_unsent_messages_goes_on_from_either_session(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = two_chats();
    let (_view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
    for id in &ids {
        click_row(&mut visual, id);
        type_message(&mut visual, "Not sent");
    }
    assert!(!visual.simulate_close());
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
    });
    press(&mut visual, "escape");

    click_row(&mut visual, &ids[0]);

    assert!(!visual.simulate_close(), "the window waits for the backup");
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
async fn the_unsent_message_of_a_deleted_session_goes_with_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for elsewhere in [false, true] {
        let _data_dir = isolated_data_dir();
        let (startup, ids) = two_chats();
        let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        click_row(&mut visual, &ids[0]);
        type_message(&mut visual, "Not sent");
        if elsewhere {
            click_row(&mut visual, &ids[1]);
        }

        ask_to_delete(&view, &mut visual, &ids[0]);
        click(
            &mut visual,
            adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR,
        );

        assert_eq!(open_id(&view, &visual).as_ref(), Some(&ids[1]));
        assert_eq!(composer_text(&view, &visual), "");
        assert_eq!(toast_count(&mut visual), 0, "{elsewhere}");
        assert!(!visual.simulate_close(), "the window waits for the backup");
        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    }
}

#[gpui::test]
async fn a_draft_of_the_start_screen_waits_there_with_its_files(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, BASE_TOKENS);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = two_chats();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    let (_files, paths) = files_on_disk(&[("notes.md", "zebra")]);
    press_new_chat_button(&mut visual);
    type_message(&mut visual, "For a new session");
    click(&mut visual, ATTACH_SELECTOR);

    click_row(&mut visual, &ids[0]);
    visual.simulate_path_prompt_response(move |_| Some(paths));
    settle_stored_work(&mut visual);

    assert_eq!(composer_text(&view, &visual), "");
    assert_eq!(thumbnails(&view, &visual), Vec::<String>::new());

    type_message(&mut visual, "For the first");
    click_row(&mut visual, &ids[1]);
    submit(&mut visual, "/clear");

    wait_until(&mut visual, |visual| {
        chat_value(&view, visual, |chat, _| chat.thumbnail_read(0))
    });
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(composer_text(&view, &visual), "For a new session");
    assert!(thumbnails(&view, &visual)[0].starts_with("notes.md"));

    click_row(&mut visual, &ids[0]);
    assert_eq!(composer_text(&view, &visual), "For the first");
    press_new_chat_button(&mut visual);
    assert_eq!(composer_text(&view, &visual), "For a new session");
}

/// How long the storing of the session has gone when + is pressed is up to the scheduler, so it is
/// pressed after each number of steps that the opening may take.
#[gpui::test]
async fn new_session_pressed_while_the_first_send_opens_its_session_does_not_stop_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    for steps in 0..6 {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), plaintext_startup());
        type_message(&mut visual, "Hello");
        visual.update(|window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("enter").expect("the key parses"), cx);
        });
        while stored_sessions().is_empty() {
            if !visual.executor().tick() {
                std::thread::sleep(WAIT_STEP);
            }
        }
        for _ in 0..steps {
            std::thread::sleep(WAIT_STEP);
            visual.executor().tick();
        }

        click_without_running_tasks(&mut visual, NEW_CHAT_SELECTOR);
        settle_stored_work(&mut visual);
        wait_until(&mut visual, |_| {
            let id = stored_sessions()[0].id.clone();
            stored_messages(&id).len() == 2
        });

        assert_eq!(stored_sessions().len(), 1, "{steps}");
        assert_eq!(composer_text(&view, &visual), "", "{steps}");
    }
}

#[gpui::test]
async fn closing_the_window_names_the_start_screen_that_holds_an_unsent_message(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, ids) = two_chats();
    let (_view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
    press_new_chat_button(&mut visual);
    type_message(&mut visual, "Not sent");
    click_row(&mut visual, &ids[0]);

    assert!(!visual.simulate_close());
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
    });

    assert_report_text(
        &feedback,
        "A message is not sent",
        &["It was left on the start screen. To keep it, send it there."],
    );
}
