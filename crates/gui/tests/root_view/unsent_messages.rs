//! A message typed and not sent: it waits in its own session, and closing the window asks first.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Duration;

use adamantine_core::config::Config;
use adamantine_core::session::Role;
use adamantine_core::system_prompt::ASSISTANT_SYSTEM_PROMPT_ID;
use adamantine_gui::app_view::{AppView, FEEDBACK_DETAILS_SELECTOR, FeedbackText};
use adamantine_gui::chat_view::{
    ATTACH_SELECTOR, COMPOSER_CARD_SELECTOR, COMPOSER_SELECTOR, CONTEXT_STRIP_SELECTOR,
    START_CHARACTER_SELECTOR, message_selector,
};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR};
use adamantine_gui::library::system_prompt_editor::SystemPromptEditorStart;
use adamantine_gui::sidebar::{NEW_CHAT_SELECTOR, SidebarEvent, row_selector};
use adamantine_gui::startup::answer_quit_signal;
use gpui::{
    Entity, Keystroke, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    TestAppContext, VisualTestContext,
};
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
    wait_for_backend_probe(&view, &mut visual);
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
    wait_for_backend_probe(&view, &mut visual);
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
async fn closing_the_window_over_an_unsent_message_asks_until_the_user_discards_it(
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

        for _ in 0..2 {
            assert!(!visual.simulate_close());
            assert!(
                !visual.simulate_close(),
                "asking again asks the same question"
            );
            wait_until(&mut visual, |visual| {
                rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
            });
            assert_eq!(
                last_question(&feedback),
                "The message in \"Renamed\" is not sent. Closing discards it."
            );
            click(&mut visual, CONFIRM_CANCEL_SELECTOR);
            assert!(!dialog_open(&mut visual), "{elsewhere}");
        }
        assert_eq!(cx.update(|cx| cx.windows().len()), 1, "{elsewhere}");

        assert!(!visual.simulate_close());
        click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    }
}

#[gpui::test]
async fn the_closing_question_names_every_place_that_holds_an_unsent_message(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, ids) = two_chats();
    let (_view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
    let names: Vec<String> = stored_sessions()
        .into_iter()
        .map(|session| session.name)
        .collect();
    press_new_chat_button(&mut visual);
    type_message(&mut visual, "Not sent");
    for id in &ids {
        click_row(&mut visual, id);
        type_message(&mut visual, "Not sent");
    }

    assert!(!visual.simulate_close());

    let asked = last_question(&feedback);
    for name in names {
        assert!(asked.contains(&format!("in \"{name}\"")), "{asked}");
    }
    assert!(asked.contains("on the start screen"), "{asked}");
    assert!(
        asked.ends_with("are not sent. Closing discards them."),
        "{asked}"
    );
}

/// Asks for a new name of session `id` with the write lock held, then for the window to close, which
/// waits until the lock returned is released.
pub(crate) fn close_behind_a_held_rename(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    id: &str,
) -> (Sender<()>, JoinHandle<()>) {
    let held = hold_write_lock();
    let sidebar = view.read_with(visual, |view, _| view.sidebar().clone());
    sidebar.update_in(visual, |sidebar, window, cx| {
        sidebar.begin_rename(id, window, cx);
    });
    visual.simulate_input("Renamed");
    press_unsettled(visual, "enter");
    assert!(!visual.simulate_close(), "the window waits for the write");
    held
}

/// Lets a close that is still under way end: its writes, then its backup.
fn let_a_close_end(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    held: (Sender<()>, JoinHandle<()>),
) {
    store_what_waits(held, visual);
    if !visual.windows().is_empty() {
        wait_for_the_closing_backup_to_end(view, visual);
        visual.run_until_parked();
    }
}

#[gpui::test]
async fn a_message_typed_while_the_window_closes_is_asked_about_too(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for asks_again in [false, true] {
        let _data_dir = isolated_data_dir();
        let (startup, ids) = two_chats();
        let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        click_row(&mut visual, &ids[0]);
        feedback.borrow_mut().clear();
        let (release, holder) = close_behind_a_held_rename(&view, &mut visual, &ids[0]);
        click_unsettled(&mut visual, COMPOSER_SELECTOR);
        type_text(&mut visual, "Not sent");
        assert_eq!(last_question(&feedback), "");

        if asks_again {
            assert!(!visual.simulate_close(), "the window would lose a message");
            assert!(!last_question(&feedback).is_empty());
        }
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");
        settle_stored_work(&mut visual);

        wait_until(&mut visual, |_| !last_question(&feedback).is_empty());
        assert_eq!(cx.update(|cx| cx.windows().len()), 1, "{asks_again}");
        click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    }
}

/// Discards the message asked about on closing, and types "!" in the composer while the closing
/// backup runs, so that the window asks again.
fn type_more_after_discarding(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    feedback: &RefCell<Vec<FeedbackText>>,
) {
    assert!(!visual.simulate_close());
    wait_until(visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    feedback.borrow_mut().clear();
    // Not a helper's click, which would let the closing backup end before more is typed.
    let discard = bounds_of(visual, CONFIRM_ACCEPT_SELECTOR).center();
    dispatch_click(visual, discard);
    wait_for_the_closing_backup_to_begin(view, visual);
    let composer = chat_value(view, visual, |chat, cx| chat.composer_focus(cx));
    visual.update(|window, cx| {
        window.focus(&composer, cx);
        window.draw(cx).clear(cx);
        window.dispatch_keystroke(Keystroke::parse("!").expect("the key parses"), cx);
    });
    wait_until(visual, |_| !last_question(feedback).is_empty());
}

#[gpui::test]
async fn cancelling_the_question_asked_after_a_discard_takes_the_discard_back(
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
        let mut left = "Not sent";
        if elsewhere {
            click_row(&mut visual, &ids[1]);
            left = "";
        }
        type_more_after_discarding(&view, &mut visual, &feedback);
        assert_eq!(cx.update(|cx| cx.windows().len()), 1);
        assert_eq!(composer_text(&view, &visual), format!("{left}!"));

        click(&mut visual, CONFIRM_CANCEL_SELECTOR);
        focus_composer(&mut visual);
        press(&mut visual, "end backspace");
        assert_eq!(composer_text(&view, &visual), left);
        feedback.borrow_mut().clear();
        visual.simulate_close();
        wait_for_the_closing_backup_to_end(&view, &mut visual);

        assert!(
            last_question(&feedback).starts_with("The message in"),
            "the message discarded before is asked about again, elsewhere: {elsewhere}"
        );
        assert_eq!(cx.update(|cx| cx.windows().len()), 1, "{elsewhere}");
        visual.update(|window, _| window.remove_window());
    }
}

#[gpui::test]
async fn a_question_that_is_cancelled_ends_the_close_that_waited(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for escape in [false, true] {
        for cleared in [false, true] {
            let case = format!("escape: {escape}, cleared: {cleared}");
            let _data_dir = isolated_data_dir();
            let (startup, ids) = two_chats();
            let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
            click_row(&mut visual, &ids[0]);
            let held = close_behind_a_held_rename(&view, &mut visual, &ids[0]);
            click_unsettled(&mut visual, COMPOSER_SELECTOR);
            type_text(&mut visual, "Not sent");
            assert!(!visual.simulate_close(), "the window would lose a message");
            visual.run_until_parked();
            assert!(!visual.simulate_close(), "the window waits for the answer");
            visual.run_until_parked();

            if escape {
                press_unsettled(&mut visual, "escape");
            } else {
                click_unsettled(&mut visual, CONFIRM_CANCEL_SELECTOR);
            }
            assert!(!dialog_open(&mut visual), "{case}");
            if cleared {
                press_unsettled(&mut visual, SELECT_ALL_KEYS);
                press_unsettled(&mut visual, "backspace");
                assert_eq!(composer_text(&view, &visual), "", "{case}");
            }
            feedback.borrow_mut().clear();
            let_a_close_end(&view, &mut visual, held);

            assert_eq!(cx.update(|cx| cx.windows().len()), 1, "{case}");
            assert_eq!(last_question(&feedback), "", "{case}");
            visual.update(|window, _| window.remove_window());
        }
    }
}

#[gpui::test]
async fn a_message_sent_after_a_close_is_cancelled_gets_its_whole_reply(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half"]), phase(&[" a reply"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = two_chats();
    let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
    click_row(&mut visual, &ids[0]);
    let held = close_behind_a_held_rename(&view, &mut visual, &ids[0]);
    click_unsettled(&mut visual, COMPOSER_SELECTOR);
    type_text(&mut visual, "Now sent");
    assert!(!visual.simulate_close(), "the window would lose a message");
    visual.run_until_parked();
    click_unsettled(&mut visual, CONFIRM_CANCEL_SELECTOR);

    press_enter(&mut visual);
    let_a_close_end(&view, &mut visual, held);
    wait_for_draft(&view, &mut visual, "Half");
    stream.release();
    stream.release();
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert_eq!(
        stored_messages(&ids[0]).last(),
        Some(&(Role::Assistant, "Half a reply".to_owned()))
    );
}

#[gpui::test]
async fn a_quit_signal_closes_the_window_under_the_question_about_an_unsent_message(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, ids) = two_chats();
    let (window, _view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    click_row(&mut visual, &ids[0]);
    type_message(&mut visual, "Not sent");
    assert!(!visual.simulate_close());
    visual.run_until_parked();
    assert!(dialog_open(&mut visual));

    let answered = cx.update(|cx| answer_quit_signal(window, cx));

    assert_eq!(answered, std::ops::ControlFlow::Continue(()));
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

#[gpui::test]
async fn a_closing_question_that_gave_way_to_an_editor_is_asked_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (startup, ids) = two_chats();
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
    click_row(&mut visual, &ids[0]);
    type_message(&mut visual, "Not sent");
    assert!(!visual.simulate_close());
    visual.run_until_parked();

    view.update(&mut visual, |view, cx| {
        view.open_system_prompt_editor(SystemPromptEditorStart::New, Rc::new(|_, _, _, _| {}), cx);
    });
    settle_stored_work(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    feedback.borrow_mut().clear();

    assert!(!visual.simulate_close());
    visual.run_until_parked();
    assert!(last_question(&feedback).starts_with("The message"));
}

/// Clicks at `position` without letting any other work run.
fn dispatch_click(visual: &mut VisualTestContext, position: Point<Pixels>) {
    visual.update(|window, cx| {
        let button = MouseButton::Left;
        let down = MouseDownEvent {
            button,
            position,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseDown(down), cx);
        let up = MouseUpEvent {
            button,
            position,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    });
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
        click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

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
    wait_for_backend_probe(&view, &mut visual);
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

/// A way out of the start screen that is taken while a message sent there is being stored.
#[derive(Clone, Copy, Debug)]
enum Turn {
    NewSession,
    Row,
    /// A message found by a search, which is itself a write: the session's Branch path moves.
    Hit,
}

impl Turn {
    /// Takes the way, for the last two to session `other`, and runs none of the work it asks for.
    fn take(self, view: &Entity<AppView>, visual: &mut VisualTestContext, other: &str) {
        match self {
            Self::NewSession => click_without_running_tasks(visual, NEW_CHAT_SELECTOR),
            Self::Row => click_without_running_tasks(visual, leak(row_selector(other))),
            Self::Hit => {
                let hit = SidebarEvent::OpenMessage {
                    session_id: other.to_owned(),
                    message_id: 1,
                    first_match: None,
                };
                let sidebar = view.read_with(visual, |view, _| view.sidebar().clone());
                visual.update(|_, cx| sidebar.update(cx, |_, cx| cx.emit(hit)));
            }
        }
    }
}

/// Asserts that "Hello", sent on the start screen of [`two_chats`], was sent once, in the one session
/// stored for it, which is open.
fn assert_sent_once(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    ids: &[String],
    case: &str,
) {
    settle_stored_work(visual);
    wait_for_idle_chat(view, visual);
    let created: Vec<_> = stored_sessions()
        .into_iter()
        .map(|session| session.id)
        .filter(|id| !ids.contains(id))
        .collect();
    let [created] = created.as_slice() else {
        panic!("{case}: {created:?}");
    };
    let sent = stored_messages(created);
    assert_eq!(sent.len(), 2, "{case}: {sent:?}");
    assert_eq!(sent[0], (Role::User, "Hello".to_owned()), "{case}");
    assert_eq!(open_id(view, visual).as_ref(), Some(created), "{case}");
    assert_eq!(composer_text(view, visual), "", "{case}");
    press_new_chat_button(visual);
    assert_eq!(composer_text(view, visual), "", "{case}");
}

#[gpui::test]
async fn a_first_send_is_sent_once_when_another_session_is_opened_before_it_is_stored(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    for turn in [Turn::Row, Turn::Hit] {
        let _data_dir = isolated_data_dir();
        let (startup, ids) = two_chats();
        let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
        press_new_chat_button(&mut visual);
        type_message(&mut visual, "Hello");
        let (release, holder) = hold_write_lock();
        press_enter(&mut visual);

        turn.take(&view, &mut visual, &ids[0]);
        visual.run_until_parked();
        assert_eq!(open_id(&view, &visual), None, "{turn:?}");
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");

        assert_sent_once(&view, &mut visual, &ids, &format!("{turn:?}"));
    }
}

/// How long the storing of the session has gone when the way out is taken is up to the scheduler, so
/// it is taken after each number of steps that the opening may take.
#[gpui::test]
async fn a_first_send_is_sent_once_when_another_session_is_opened_before_its_own_is_shown(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    for turn in [Turn::NewSession, Turn::Row, Turn::Hit] {
        for steps in 0..6 {
            let _data_dir = isolated_data_dir();
            let (startup, ids) = two_chats();
            let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
            press_new_chat_button(&mut visual);
            type_message(&mut visual, "Hello");
            visual.update(|window, cx| {
                let enter = Keystroke::parse("enter").expect("the key parses");
                window.dispatch_keystroke(enter, cx);
            });
            while stored_sessions().len() == ids.len() {
                if !visual.executor().tick() {
                    std::thread::sleep(WAIT_STEP);
                }
            }
            for _ in 0..steps {
                std::thread::sleep(WAIT_STEP);
                visual.executor().tick();
            }
            if open_id(&view, &visual).is_some() {
                break;
            }

            turn.take(&view, &mut visual, &ids[0]);

            assert_sent_once(&view, &mut visual, &ids, &format!("{turn:?}, {steps}"));
        }
    }
}

/// The session of a first message is stored and then opened before the message is sent there. A
/// close asked for at any point of that, and a further one, wait for the message.
#[gpui::test]
async fn closing_after_a_first_send_stores_the_message_and_asks_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for asks_again in [false, true] {
        for steps in [None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(5)] {
            let _data_dir = isolated_data_dir();
            let (startup, ids) = two_chats();
            let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
            press_new_chat_button(&mut visual);
            type_message(&mut visual, "Hello");
            let held = steps.is_none().then(hold_write_lock);
            visual.update(|window, cx| {
                let enter = Keystroke::parse("enter").expect("the key parses");
                window.dispatch_keystroke(enter, cx);
            });
            if let Some(steps) = steps {
                while stored_sessions().len() == ids.len() {
                    if !visual.executor().tick() {
                        std::thread::sleep(WAIT_STEP);
                    }
                }
                for _ in 0..steps {
                    std::thread::sleep(WAIT_STEP);
                    visual.executor().tick();
                }
            }
            if open_id(&view, &visual).is_some() {
                // The next round waits for every window to be gone.
                settle_stored_work(&mut visual);
                visual.update(|window, _| window.remove_window());
                visual.run_until_parked();
                break;
            }
            let case = format!("{steps:?}, asks again: {asks_again}");

            for _ in 0..1 + usize::from(asks_again) {
                assert!(!visual.simulate_close(), "{case}");
            }
            if let Some((release, holder)) = held {
                release.send(()).expect("the lock holder is waiting");
                holder.join().expect("the lock holder ends");
            }
            wait_until(&mut visual, |_| {
                cx.update(|cx| cx.windows().is_empty()) || !last_question(&feedback).is_empty()
            });

            assert_eq!(last_question(&feedback), "", "{case}");
            let created: Vec<_> = stored_sessions()
                .into_iter()
                .map(|session| session.id)
                .filter(|id| !ids.contains(id))
                .collect();
            let [created] = created.as_slice() else {
                panic!("{case}: {created:?}");
            };
            assert_eq!(
                stored_messages(created).first(),
                Some(&(Role::User, "Hello".to_owned())),
                "{case}"
            );
        }
    }
}

#[gpui::test]
async fn a_first_send_that_fails_behind_another_session_says_where_the_message_is(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    let places = |visual: &mut VisualTestContext| {
        draw_again(visual);
        [
            COMPOSER_CARD_SELECTOR.to_owned(),
            CONTEXT_STRIP_SELECTOR.to_owned(),
            message_selector(0),
        ]
        .map(|selector| bounds_of(visual, leak(selector)))
    };
    for turn in [Turn::Row, Turn::Hit] {
        let _data_dir = isolated_data_dir();
        let (startup, ids) = two_chats();
        let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
        press_new_chat_button(&mut visual);
        turn.take(&view, &mut visual, &ids[0]);
        settle_stored_work(&mut visual);
        let undisturbed = places(&mut visual);
        press_new_chat_button(&mut visual);
        type_message(&mut visual, "Hello");
        // The save finds the trigger as it gets the lock, so it fails without waiting for a timeout.
        let held = hold_write_lock_then(
            "CREATE TRIGGER refuse_session BEFORE INSERT ON sessions
             BEGIN SELECT RAISE(ABORT, 'cannot create session'); END;"
                .to_owned(),
        );
        press_enter(&mut visual);
        turn.take(&view, &mut visual, &ids[0]);
        visual.run_until_parked();
        store_what_waits(held, &mut visual);
        settle_stored_work(&mut visual);

        assert_eq!(open_id(&view, &visual).as_ref(), Some(&ids[0]), "{turn:?}");
        assert_eq!(chat_error(&view, &visual), None, "{turn:?}");
        assert_eq!(places(&mut visual), undisturbed, "{turn:?}");
        assert_toast_text(&feedback, "A message was not sent");
        advance_feedback_clock(&visual, Duration::from_secs(1));
        click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
        assert_report_text(
            &feedback,
            "A message was not sent",
            &["It was left on the start screen.", "cannot create session"],
        );
        press(&mut visual, "escape");
        assert_eq!(stored_sessions().len(), ids.len(), "{turn:?}");
        press_new_chat_button(&mut visual);
        assert_eq!(composer_text(&view, &visual), "Hello", "{turn:?}");
    }
}

/// The wizard is asked for just before the send, so it opens although the send still waits.
#[gpui::test]
async fn a_first_send_that_fails_behind_a_chat_from_the_wizard_says_why(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = startup_after(|db| {
        import_card(db, ADA_CARD);
    });
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    type_message(&mut visual, "Hello");
    // Only a session without a character has the Assistant prompt.
    let held = hold_write_lock_then(format!(
        "CREATE TRIGGER refuse_session BEFORE INSERT ON sessions
         WHEN NEW.system_prompt_id = '{ASSISTANT_SYSTEM_PROMPT_ID}'
         BEGIN SELECT RAISE(ABORT, 'cannot create session'); END;"
    ));
    let choose = bounds_of(&mut visual, START_CHARACTER_SELECTOR).center();
    visual.update(|window, cx| {
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: choose,
                click_count: 1,
                ..MouseDownEvent::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: choose,
                click_count: 1,
                ..MouseUpEvent::default()
            }),
        ] {
            window.dispatch_event(event, cx);
        }
        window.dispatch_keystroke(Keystroke::parse("enter").expect("the key parses"), cx);
    });
    wait_until(&mut visual, |visual| wizard_is_open(&view, visual));
    click_unsettled(&mut visual, leak(new_chat_card("Ada Lovelace")));
    for _ in 0..3 {
        press_unsettled(&mut visual, primary_enter());
    }

    store_what_waits(held, &mut visual);
    settle_stored_work(&mut visual);

    let stored = stored_sessions();
    assert_eq!(stored.len(), 1);
    assert_eq!(open_id(&view, &visual).as_ref(), Some(&stored[0].id));
    assert_eq!(composer_text(&view, &visual), "Hello");
    assert_eq!(chat_error(&view, &visual), None);
    assert_toast_text(&feedback, "A message was not sent");
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(
        &feedback,
        "A message was not sent",
        &["It is still in the message field.", "cannot create session"],
    );
}
