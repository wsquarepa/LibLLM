//! An edit stays in its editor until its text is stored, whatever happens meanwhile.

use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{EDIT_SAVE_WAITS, EDITOR_SELECTOR, retry_row_selector};
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use tokio::runtime::Runtime;

use crate::support::*;

/// Opens the editor of the reply or Summary in row `index` and types `addition` at its end. By
/// key, because a row scrolled out of sight by a reply streaming in cannot be clicked.
fn edit_row(visual: &mut VisualTestContext, index: usize, addition: &str) {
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
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"]), phase(&[" reply"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(
        cx,
        &stream.api_url,
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    send(&mut visual, "More");
    wait_for_draft(&view, &mut visual, "Half a");

    edit_row(&mut visual, 1, ", edited");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);

    assert_eq!(
        editor(&view, &visual).as_deref(),
        Some("Answer, edited"),
        "the editor stays open"
    );
    assert_eq!(chat_note(&view, &visual).as_deref(), Some(EDIT_SAVE_WAITS));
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

#[gpui::test]
async fn a_retry_right_after_an_edit_is_saved_does_not_take_its_place(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half a"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &stream.api_url, &FOUR_MESSAGES);
    visual.simulate_resize(size(px(1200.), px(1200.)));
    send(&mut visual, "Go on");
    wait_for_draft(&view, &mut visual, "Half a");
    edit_row(&mut visual, 1, ", edited");
    let (release, holder) = hold_write_lock();

    press_enter(&mut visual);
    click_unsettled(&mut visual, leak(retry_row_selector(3)));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |_| stream.following_prompt().is_some());
    settle_stored_work(&mut visual);

    assert!(is_kept(&view, &visual, &id, "Answer, edited"));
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
