//! An edit stays in its editor until its text is stored, whatever happens meanwhile.

use std::ops::ControlFlow;
use std::time::Duration;

use adamantine_core::session::{Message, Role, Session};
use adamantine_gui::app_view::{AppView, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_SELECTOR};
use adamantine_gui::chat_view::{
    COMPOSER_CARD_SELECTOR, COMPOSER_EDIT_SELECTOR, EDIT_IS_OPEN, EDIT_SAVE_WAITS, EDITOR_SELECTOR,
    MESSAGE_LIST_SELECTOR, edit_selector, message_selector, previous_selector, retry_row_selector,
};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR};
use adamantine_gui::launch::Startup;
use adamantine_gui::new_chat::{WIZARD_NEXT_SELECTOR, WIZARD_WITHOUT_CHARACTER_SELECTOR};
use adamantine_gui::startup::answer_quit_signal;
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use tokio::runtime::Runtime;

use crate::message_search::{jump_to_first_hit, seeded_sessions};
use crate::support::*;

/// Opens the editor of the reply or Summary in row `index` and types `addition` at its end. By
/// key, because a row scrolled out of sight by a reply streaming in cannot be clicked.
pub(crate) fn edit_row(visual: &mut VisualTestContext, index: usize, addition: &str) {
    focus_message(visual, index);
    keys(visual, "e");
    visual.simulate_input(addition);
    visual.run_until_parked();
}

fn editor(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, cx| chat.editor_text(cx))
}

/// Whether the edit's text is where the user can get at it: in the editor, or stored.
fn is_kept(view: &Entity<AppView>, visual: &VisualTestContext, id: &str, text: &str) -> bool {
    editor(view, visual).as_deref() == Some(text)
        || stored_messages(id).iter().any(|(_, stored)| stored == text)
}

#[gpui::test]
async fn a_row_edit_is_stored_without_a_connection(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for (role, stored) in [
        (
            Role::Assistant,
            vec!["Question", "Answer", "Answer, edited"],
        ),
        (Role::Summary, vec!["Question", "Answer, edited"]),
    ] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual, id) = open_chat(
            cx,
            "http://127.0.0.1:9/v1",
            &[(Role::User, "Question"), (role, "Answer")],
        );
        edit_row(&mut visual, 1, ", edited");
        view.update(&mut visual, |view, cx| {
            let chat = view.chat().clone();
            chat.update(cx, |chat, cx| chat.disconnect("Offline".to_owned(), cx));
        });

        press_enter(&mut visual);
        settle_stored_work(&mut visual);

        assert!(is_kept(&view, &visual, &id, "Answer, edited"), "{role:?}");
        let texts: Vec<_> = stored_messages(&id).into_iter().map(|it| it.1).collect();
        assert_eq!(texts, stored);
        assert_eq!(editor(&view, &visual), None);
        assert_eq!(shown_texts(&view, &visual), ["Question", "Answer, edited"]);

        focus_message(&mut visual, 1);
        keys(&mut visual, "e");
        assert_eq!(
            editor(&view, &visual).as_deref(),
            Some("Answer, edited"),
            "opening the editor needs no connection either"
        );
    }
}

#[gpui::test]
async fn an_edit_saved_while_a_reply_streams_waits_in_its_editor_and_the_reply_goes_on(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    cx.executor().allow_parking();
    for window in [size(px(520.), px(400.)), size(px(1200.), px(800.))] {
        let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"]), phase(&[" reply"])]);
        let _data_dir = isolated_data_dir();
        let (view, mut visual, id) = open_chat(
            cx,
            &stream.api_url,
            &[(Role::User, "Question"), (Role::Assistant, "Answer")],
        );
        visual.simulate_resize(window);
        send(&mut visual, "More");
        wait_for_draft(&view, &mut visual, "Half a");
        edit_row(&mut visual, 1, ", edited");
        let place = bounds_of(&mut visual, EDITOR_SELECTOR);

        press_enter(&mut visual);
        settle_stored_work(&mut visual);

        assert_eq!(
            editor(&view, &visual).as_deref(),
            Some("Answer, edited"),
            "the editor stays open"
        );
        assert_eq!(chat_note(&view, &visual).as_deref(), Some(EDIT_SAVE_WAITS));
        assert_eq!(bounds_of(&mut visual, EDITOR_SELECTOR), place);
        stream.release();
        wait_for_draft(&view, &mut visual, "Half a reply");
        stream.release();
        wait_for_idle_chat(&view, &mut visual);
        assert_eq!(editor(&view, &visual).as_deref(), Some("Answer, edited"));
        press_enter(&mut visual);
        settle_stored_work(&mut visual);

        assert_eq!(editor(&view, &visual), None);
        let stored = stored_messages(&id);
        assert_eq!(
            stored[2..],
            [
                (Role::User, "More".to_owned()),
                (Role::Assistant, "Half a reply".to_owned()),
                (Role::Assistant, "Answer, edited".to_owned()),
            ]
        );
    }
}

#[gpui::test]
async fn a_retry_that_waits_for_the_reply_it_stopped_does_not_take_the_place_of_an_edit(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &stream.api_url, &FOUR_MESSAGES);
    visual.simulate_resize(size(px(1200.), px(1200.)));
    send(&mut visual, "Go on");
    wait_for_draft(&view, &mut visual, "Half a");
    let (release, holder) = hold_write_lock();

    click_unsettled(&mut visual, leak(retry_row_selector(1)));
    edit_row(&mut visual, 1, ", edited");
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_for_idle_chat(&view, &mut visual);
    settle_stored_work(&mut visual);

    assert_eq!(editor(&view, &visual).as_deref(), Some("Answer, edited"));
    assert_eq!(chat_note(&view, &visual).as_deref(), Some(EDIT_IS_OPEN));
}

#[gpui::test]
async fn edit_is_not_offered_while_the_branch_moves(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = two_chats();
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
    visual.simulate_resize(size(px(1200.), px(1200.)));
    let (release, holder) = hold_write_lock();

    click_unsettled(&mut visual, leak(previous_selector(1)));
    for row in [0, 3] {
        click_unsettled(&mut visual, leak(edit_selector(row)));
        assert_eq!(Place::Row.text(&view, &visual), None);
        assert_eq!(Place::Composer.text(&view, &visual), None);
    }

    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    assert_eq!(shown_texts(&view, &visual), ["Question", "Another answer"]);
}

#[gpui::test]
async fn an_edit_that_is_being_stored_or_fails_keeps_its_editor_and_nothing_moves(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    for window in [size(px(520.), px(400.)), size(px(1200.), px(800.))] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual, id) = open_chat(
            cx,
            "http://127.0.0.1:9/v1",
            &[(Role::User, "Question"), (Role::Assistant, "Answer")],
        );
        visual.simulate_resize(window);
        edit_row(&mut visual, 1, ", edited");
        let place = bounds_of(&mut visual, EDITOR_SELECTOR);
        let (release, holder) = hold_write_lock_then(refusing_message("Answer, edited"));

        press_enter(&mut visual);
        visual.run_until_parked();

        assert_eq!(
            editor(&view, &visual).as_deref(),
            Some("Answer, edited"),
            "the editor stays open while its text is stored"
        );
        assert_eq!(bounds_of(&mut visual, EDITOR_SELECTOR), place);
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");
        wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
        settle_stored_work(&mut visual);

        let error = chat_error(&view, &visual).expect("the chat says why");
        assert!(error.contains("injected message failure"), "{error}");
        assert_eq!(editor(&view, &visual).as_deref(), Some("Answer, edited"));
        assert_eq!(bounds_of(&mut visual, EDITOR_SELECTOR), place);
        assert_eq!(stored_messages(&id).len(), 2);
    }
}

/// The sessions "Other" and "Open", which is open, each with [`FOUR_MESSAGES`] and another version
/// of its first answer off its Branch: "Elsewhere" and "Another answer".
pub(crate) fn two_chats() -> (Startup, Vec<String>) {
    let chat = |version| {
        let mut session = Session::default();
        let mut push = |parent, (role, text): (Role, &str)| {
            let message = Message::new(role, text.to_owned());
            Some(session.tree.push(parent, message))
        };
        let question = push(None, FOUR_MESSAGES[0]);
        push(question, (Role::Assistant, version));
        FOUR_MESSAGES[1..].iter().copied().fold(question, push);
        session
    };
    seeded_sessions(vec![
        ("Other", chat("Elsewhere")),
        ("Open", chat("Another answer")),
    ])
}

/// Where an edit is made: a reply in its row, and a user message in the composer.
#[derive(Clone, Copy, Debug)]
enum Place {
    Row,
    Composer,
}

impl Place {
    /// Opens one of the last two messages, edits it, and returns the text its editor then holds.
    fn edit(self, visual: &mut VisualTestContext) -> &'static str {
        match self {
            Self::Row => {
                edit_row(visual, 3, ", edited");
                "Even more, edited"
            }
            Self::Composer => {
                edit_row(visual, 2, ", edited");
                "More, edited"
            }
        }
    }

    fn text(self, view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
        match self {
            Self::Row => editor(view, visual),
            Self::Composer => chat_value(view, visual, |chat, cx| {
                chat.is_editing_in_composer()
                    .then(|| chat.composer_text(cx))
            }),
        }
    }
}

/// Takes the step `way` names to another session than the one open, which a wizard asks for only
/// once it is open and filled in.
fn leave(way: &str, visual: &mut VisualTestContext, other: &str) {
    match way {
        "its row" => click_row(visual, other),
        "a hit in it" => jump_to_first_hit(visual, "elsewhere"),
        "Fork" => {
            focus_message(visual, 0);
            press(visual, "f");
        }
        "Start without a character" => click(visual, WIZARD_WITHOUT_CHARACTER_SELECTOR),
        "Create" => click(visual, WIZARD_NEXT_SELECTOR),
        command => submit(visual, command),
    }
}

#[gpui::test]
async fn leaving_an_edit_for_another_session_asks_before_anything_is_stored(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let both = [
        "its row",
        "a hit in it",
        "Fork",
        "Start without a character",
        "Create",
    ];
    let in_composer = both.map(|way| (Place::Composer, way));
    // No command runs while the composer holds an edit.
    let in_row = both.map(|way| (Place::Row, way));
    for (place, way) in in_row
        .into_iter()
        .chain([(Place::Row, "/clear")])
        .chain(in_composer)
    {
        let case = format!("{place:?}, {way}");
        let _data_dir = isolated_data_dir();
        let (startup, ids) = two_chats();
        let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        let text = place.edit(&mut visual);
        if way == "Create" {
            import_card(&stored_database(), BOB_CARD);
            open_wizard(&view, &mut visual);
            click(&mut visual, leak(new_chat_card(BOB_NAME)));
            press(&mut visual, primary_enter());
            press(&mut visual, primary_enter());
        } else if way == "Start without a character" {
            open_wizard(&view, &mut visual);
        }
        let stored = || {
            let heads: Vec<_> = ids
                .iter()
                .map(|id| stored_session(id).tree.head())
                .collect();
            (stored_sessions().len(), heads)
        };
        let before = stored();

        leave(way, &mut visual, &ids[0]);
        click(&mut visual, CONFIRM_CANCEL_SELECTOR);

        assert_eq!(stored(), before, "{case}");
        assert_eq!(open_id(&view, &visual).as_ref(), Some(&ids[1]), "{case}");
        assert_eq!(place.text(&view, &visual).as_deref(), Some(text), "{case}");

        leave(way, &mut visual, &ids[0]);
        click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

        assert_ne!(open_id(&view, &visual).as_ref(), Some(&ids[1]), "{case}");
        assert_eq!(place.text(&view, &visual), None, "{case}");
        assert_eq!(stored_messages(&ids[1]).len(), 5, "{case}");
    }
}

#[gpui::test]
async fn an_open_session_that_cannot_be_loaded_says_so_and_its_edit_is_in_a_report(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for place in [Place::Row, Place::Composer] {
        let _data_dir = isolated_data_dir();
        let (startup, ids) = two_chats();
        let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        let text = place.edit(&mut visual);
        stored_database()
            .execute_batch("UPDATE sessions SET model = x'00'")
            .expect("the model is changed");

        click_row(&mut visual, &ids[1]);

        assert!(rendered(&mut visual, CONFIRM_CANCEL_SELECTOR).is_none());
        assert!(sidebar_error(&view, &visual).is_some(), "{place:?}");
        // A toast takes its clicks once it has finished appearing.
        advance_feedback_clock(&visual, Duration::from_secs(1));
        click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
        assert_report_text(&feedback, "An edit is not saved", &[text]);
    }
}

#[gpui::test]
async fn an_edit_marks_its_message_and_the_line_under_the_composer_says_what_enter_does(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    for (place, edited, other, hint) in [
        (
            Place::Row,
            3,
            2,
            "Enter to save the edit \u{b7} Esc to cancel",
        ),
        (
            Place::Composer,
            2,
            3,
            "Enter to send the edit \u{b7} Esc to cancel",
        ),
    ] {
        let _data_dir = isolated_data_dir();
        let (startup, _) = two_chats();
        let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        place.edit(&mut visual);
        draw_again(&mut visual);

        let chat = view.read_with(&visual, |view, _| view.chat().clone());
        let shown = visual.update(|window, cx| chat.read(cx).enter_hint(window, cx));
        assert_eq!(shown, hint);
        for (index, marked) in [(edited, true), (other, false)] {
            let row = bounds_of(&mut visual, leak(message_selector(index)));
            assert_eq!(
                fill_of(&mut visual, row).is_some(),
                marked,
                "{place:?} {index}"
            );
        }

        keys(&mut visual, "escape");
        draw_again(&mut visual);
        let row = bounds_of(&mut visual, leak(message_selector(edited)));
        assert_eq!(fill_of(&mut visual, row), None, "{place:?}");
    }
}

#[gpui::test]
async fn closing_the_window_over_an_edit_is_refused_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let feedback = capture_feedback(cx);
    for place in [Place::Row, Place::Composer] {
        let _data_dir = isolated_data_dir();
        let (startup, _) = two_chats();
        let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        let text = place.edit(&mut visual);

        assert!(!visual.simulate_close());
        wait_until(&mut visual, |visual| {
            cx.update(|cx| cx.windows().is_empty())
                || rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
        });

        assert_eq!(cx.update(|cx| cx.windows().len()), 1, "{place:?}");
        assert_eq!(place.text(&view, &visual).as_deref(), Some(text));
        assert_report_text(
            &feedback,
            "The edit is not saved",
            &["Closing the window again does not save it."],
        );
        assert!(!visual.simulate_close(), "the window waits for the backup");
        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    }
}

#[gpui::test]
async fn nothing_in_the_chat_takes_the_place_of_an_edit(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let replacing = [
        edit_selector(0),
        edit_selector(1),
        previous_selector(1),
        retry_row_selector(1),
    ];
    let mut cases: Vec<_> = [Place::Row, Place::Composer]
        .into_iter()
        .flat_map(|place| replacing.iter().map(move |way| (place, way.clone())))
        .collect();
    // It is after the message edited, so that message would stay.
    cases.push((Place::Composer, retry_row_selector(3)));
    for (place, way) in cases {
        let _data_dir = isolated_data_dir();
        let (startup, _) = two_chats();
        let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        visual.simulate_resize(size(px(1200.), px(1200.)));
        let text = place.edit(&mut visual);

        click(&mut visual, leak(way.clone()));
        settle_stored_work(&mut visual);

        let kept = place.text(&view, &visual);
        assert_eq!(kept.as_deref(), Some(text), "{place:?} {way}");
        assert_eq!(chat_note(&view, &visual).as_deref(), Some(EDIT_IS_OPEN));
    }
}

#[gpui::test]
async fn an_edit_on_its_way_to_the_database_is_stored_however_the_app_ends(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    for end in ["close", "signal", "platform"] {
        let _data_dir = isolated_data_dir();
        let (startup, ids) = two_chats();
        let (_view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        let text = Place::Row.edit(&mut visual);
        let (release, holder) = hold_write_lock();
        press_enter(&mut visual);
        visual.run_until_parked();
        let releasing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            release.send(()).expect("the lock holder is waiting");
        });

        match end {
            "close" => assert!(!visual.simulate_close(), "the window waits for the edit"),
            "signal" => {
                let window = visual.windows()[0].downcast().expect("the app's window");
                let answered = cx.update(|cx| answer_quit_signal(window, cx));
                assert_eq!(answered, ControlFlow::Continue(()));
            }
            _ => cx.quit(),
        }

        releasing.join().expect("the lock is released");
        holder.join().expect("the lock holder ends");
        wait_until(&mut visual, |_| {
            stored_messages(&ids[1]).last() == Some(&(Role::Assistant, text.to_owned()))
        });
    }
}

#[gpui::test]
async fn a_message_edit_that_is_refused_comes_back_where_it_was(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    for window in [size(px(520.), px(400.)), size(px(1200.), px(800.))] {
        let _data_dir = isolated_data_dir();
        let (startup, _) = two_chats();
        let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);
        visual.simulate_resize(window);
        let text = Place::Composer.edit(&mut visual);
        let parts = [
            MESSAGE_LIST_SELECTOR,
            COMPOSER_EDIT_SELECTOR,
            COMPOSER_CARD_SELECTOR,
        ];
        draw_again(&mut visual);
        let place = parts.map(|part| bounds_of(&mut visual, part));
        let (release, holder) = hold_write_lock_then(refusing_message(text));

        press_enter(&mut visual);
        draw_again(&mut visual);
        assert!(rendered(&mut visual, COMPOSER_EDIT_SELECTOR).is_none());
        assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), place[2]);
        release.send(()).expect("the lock holder is waiting");
        holder.join().expect("the lock holder ends");
        wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());
        settle_stored_work(&mut visual);
        draw_again(&mut visual);

        assert_eq!(Place::Composer.text(&view, &visual).as_deref(), Some(text));
        assert_eq!(parts.map(|part| bounds_of(&mut visual, part)), place);
    }
}
