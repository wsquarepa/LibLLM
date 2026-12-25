//! The questions and the report on the way out of the app: each keeps the window as it is while
//! what it was asked over goes on beneath it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;

use adamantine_app::data_operation::{DataOperation, DataOperationGuard};
use adamantine_core::preset::PresetKind;
use adamantine_gui::app_view::{AppView, CLOSE_WITHOUT_BACKUP_SELECTOR, FeedbackText, Quit};
use adamantine_gui::chat_view::COMPOSER_SELECTOR;
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR, UNSAVED_CANCEL_SELECTOR,
    UNSAVED_DISCARD_SELECTOR, UNSAVED_SAVE_SELECTOR,
};
use adamantine_gui::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::editor::EDITOR_NAME_SELECTOR;
use adamantine_gui::settings_modal::{Section, preset_edit_selector};
use adamantine_gui::startup::{answer_quit_signal, set_app_menu};
use gpui::{
    Entity, Keystroke, Modifiers, TestAppContext, VisualTestContext, WindowHandle, point, px,
};
use gpui_component::Root;
use uuid::Uuid;

use crate::support::*;

/// What asks before the window closes, or says why it did not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asks {
    /// The question about a message that is not sent.
    Message,
    /// The unsaved-changes guard of the Library.
    Draft,
    /// The report of a closing backup that failed.
    Report,
}

/// What ends beneath it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ends {
    Save,
    RefusedSave,
    OtherWrite,
    ClosingBackup,
    DataOperation,
}

/// What is typed, a key at a time: a message, or the name of a draft.
const TYPED: &str = "n e w";
const NEW: &str = "new";
const SENT: &str = "sent";

enum Running {
    Write((Sender<()>, JoinHandle<()>)),
    Backup,
    Operation(DataOperationGuard),
}

impl Running {
    fn end(self, view: &Entity<AppView>, visual: &mut VisualTestContext) {
        match self {
            Self::Write(held) => store_what_waits(held, visual),
            Self::Backup => {}
            Self::Operation(operation) => drop(operation),
        }
        wait_for_the_closing_backup_to_end(view, visual);
        settle_stored_work(visual);
    }
}

/// An app with a session, and the preset that the Library's editor is opened on.
struct App {
    view: Entity<AppView>,
    visual: VisualTestContext,
    session: String,
    preset: Uuid,
}

impl App {
    fn begin_operation(&self) -> Running {
        let operation = self.view.read_with(&self.visual, |view, _| {
            view.data_operations().begin(DataOperation::RebuildIndex)
        });
        Running::Operation(operation.expect("no other operation runs"))
    }

    fn close(&mut self) {
        assert!(!self.visual.simulate_close(), "the window stays open");
        self.visual.run_until_parked();
    }

    /// Asks to close and lets the backup that this takes begin. It goes on as soon as the app runs.
    fn close_until_the_backup_begins(&mut self) {
        assert!(!self.visual.simulate_close(), "the backup is taken first");
        wait_for_the_closing_backup_to_begin(&self.view, &mut self.visual);
    }

    /// Presses `keys` in the focused field without letting the app run on.
    fn press_meanwhile(&mut self, keys: &'static str) {
        self.visual.update(|window, cx| {
            window.draw(cx).clear(cx);
            for key in keys.split(' ') {
                window.dispatch_keystroke(Keystroke::parse(key).expect("the key parses"), cx);
            }
        });
    }

    fn type_message(&mut self) {
        click_unsettled(&mut self.visual, COMPOSER_SELECTOR);
        type_into_focus(&mut self.visual, NEW);
    }

    /// Types `name` in place of what the open editor's Name field holds.
    fn name_draft(&mut self, name: &str) {
        click_unsettled(&mut self.visual, EDITOR_NAME_SELECTOR);
        press_unsettled(&mut self.visual, SELECT_ALL_KEYS);
        type_into_focus(&mut self.visual, name);
    }

    fn open_presets(&mut self) {
        press_library_button(&mut self.visual);
        show_presets(&mut self.visual);
    }

    fn open_editor(&mut self) {
        self.open_presets();
        edit_from_list(&mut self.visual, self.preset);
        press(&mut self.visual, SELECT_ALL_KEYS);
    }

    fn rename_session(&mut self) {
        let sidebar = self
            .view
            .read_with(&self.visual, |view, _| view.sidebar().clone());
        let session = self.session.clone();
        sidebar.update_in(&mut self.visual, |sidebar, window, cx| {
            sidebar.begin_rename(&session, window, cx);
        });
        type_into_focus(&mut self.visual, "Renamed");
        press_unsettled(&mut self.visual, "enter");
    }

    /// Brings up what `asks` with what `ends` still running.
    fn ask_over(&mut self, asks: Asks, ends: Ends) -> Running {
        match (asks, ends) {
            (Asks::Message, Ends::Save | Ends::RefusedSave) => {
                self.type_message();
                self.open_editor();
                self.name_draft(SENT);
                self.close();
                let running = Running::Write(hold_write_lock());
                click_unsettled(&mut self.visual, UNSAVED_SAVE_SELECTOR);
                self.close();
                running
            }
            (Asks::Message, Ends::OtherWrite) => {
                let running = Running::Write(hold_write_lock());
                self.rename_session();
                self.close();
                self.type_message();
                self.close();
                running
            }
            (Asks::Message, Ends::ClosingBackup) => {
                self.close_until_the_backup_begins();
                let composer =
                    chat_value(&self.view, &self.visual, |chat, cx| chat.composer_focus(cx));
                self.visual.update(|window, cx| window.focus(&composer, cx));
                self.press_meanwhile(TYPED);
                assert!(!self.visual.simulate_close(), "the window stays open");
                Running::Backup
            }
            (Asks::Message, Ends::DataOperation) => {
                let running = self.begin_operation();
                self.type_message();
                self.close();
                running
            }
            (Asks::Draft, Ends::Save | Ends::RefusedSave) => {
                self.open_editor();
                self.name_draft(SENT);
                let running = Running::Write(hold_write_lock());
                press_unsettled(&mut self.visual, SAVE_DRAFT_KEYS);
                self.name_draft(NEW);
                self.close();
                self.close();
                running
            }
            (Asks::Draft, Ends::OtherWrite) => {
                self.open_presets();
                let running = Running::Write(hold_write_lock());
                click_unsettled(&mut self.visual, preset_row(self.preset));
                press_unsettled(&mut self.visual, DUPLICATE_ITEM_KEYS);
                press_unsettled(&mut self.visual, NEW_ITEM_KEYS);
                self.name_draft(NEW);
                self.close();
                running
            }
            (Asks::Draft, Ends::ClosingBackup) => {
                self.open_editor();
                self.close_until_the_backup_begins();
                self.press_meanwhile(TYPED);
                assert!(!self.visual.simulate_close(), "the window stays open");
                Running::Backup
            }
            (Asks::Draft, Ends::DataOperation) => {
                self.open_editor();
                let running = self.begin_operation();
                self.name_draft(NEW);
                self.close();
                running
            }
            (Asks::Report, _) => self.fail_a_closing_backup_over(ends),
        }
    }

    /// Has the backup of a close fail while a write asked for since is still under way.
    fn fail_a_closing_backup_over(&mut self, ends: Ends) -> Running {
        if ends != Ends::OtherWrite {
            self.open_editor();
        }
        let backups = adamantine_config::data_dir().join("backups");
        // A file where the backups directory belongs makes the snapshot fail.
        std::fs::write(&backups, "").expect("the file is written");
        self.close_until_the_backup_begins();
        let running = Running::Write(hold_write_lock());
        if ends == Ends::OtherWrite {
            let sidebar = self
                .view
                .read_with(&self.visual, |view, _| view.sidebar().clone());
            let session = self.session.clone();
            self.visual.update(|window, cx| {
                sidebar.update(cx, |sidebar, cx| sidebar.begin_rename(&session, window, cx));
            });
            self.press_meanwhile(TYPED);
            self.press_meanwhile("enter");
        } else {
            self.press_meanwhile(TYPED);
            self.press_meanwhile(SAVE_DRAFT_KEYS);
        }
        wait_until(&mut self.visual, |visual| {
            rendered(visual, CLOSE_WITHOUT_BACKUP_SELECTOR).is_some()
        });
        std::fs::remove_file(&backups).expect("the file is removed");
        running
    }

    fn dismiss(&mut self, asks: Asks, escape: bool) {
        match (escape, asks) {
            (true, _) => press(&mut self.visual, "escape"),
            (false, Asks::Message) => click(&mut self.visual, CONFIRM_CANCEL_SELECTOR),
            (false, Asks::Draft) => click(&mut self.visual, UNSAVED_CANCEL_SELECTOR),
            (false, Asks::Report) => {
                let layer = usize::from(self.library_open());
                let dialog = bounds_of(&mut self.visual, leak(format!("dialog-{layer}")));
                let cross = point(dialog.right() - px(24.), dialog.top() + px(24.));
                self.visual.simulate_click(cross, Modifiers::none());
                settle_stored_work(&mut self.visual);
            }
        }
    }

    fn library_open(&self) -> bool {
        self.view
            .read_with(&self.visual, |view, _| view.library().is_some())
    }

    /// The name in the open editor, if one is open.
    fn draft_name(&self) -> Option<String> {
        let library = self
            .view
            .read_with(&self.visual, |view, _| view.library().cloned())?;
        library.read_with(&self.visual, |library, cx| {
            Some(library.draft_head(cx)?.name(cx))
        })
    }

    /// Closes the window, discarding whatever it asks about. Returns the buttons that were pressed,
    /// or `None` when the window stays open and asks nothing.
    fn close_discarding(&mut self) -> Option<Vec<&'static str>> {
        const BUTTONS: [&str; 3] = [
            UNSAVED_DISCARD_SELECTOR,
            CONFIRM_ACCEPT_SELECTOR,
            CLOSE_WITHOUT_BACKUP_SELECTOR,
        ];
        let mut pressed = Vec::new();
        self.close();
        loop {
            settle_stored_work(&mut self.visual);
            if self.visual.windows().is_empty() {
                return Some(pressed);
            }
            wait_for_the_closing_backup_to_end(&self.view, &mut self.visual);
            settle_stored_work(&mut self.visual);
            if self.visual.windows().is_empty() {
                return Some(pressed);
            }
            let button = BUTTONS
                .into_iter()
                .find(|button| rendered(&mut self.visual, button).is_some())?;
            pressed.push(button);
            click_unsettled(&mut self.visual, button);
        }
    }
}

fn open_app(cx: &mut TestAppContext, ends: Ends) -> App {
    let (startup, session, preset) = startup_with_preset();
    if ends == Ends::RefusedSave {
        for taken in [SENT, NEW] {
            store_preset(&stored_database(), taken, 0.5);
        }
    }
    let (view, visual) = open_visual_app_with(cx, startup);
    App {
        view,
        visual,
        session,
        preset,
    }
}

fn last_shown(shown: &RefCell<Vec<FeedbackText>>) -> Option<&'static str> {
    shown.borrow().iter().rev().find_map(|text| match text {
        FeedbackText::Question { title, .. } | FeedbackText::Report { title, .. } => Some(*title),
        _ => None,
    })
}

/// Has each thing end beneath what `asks`, dismisses that with Escape and with its button, and
/// asserts that the window and all text in it stay, and that the next close asks again and closes.
fn assert_dismissed_over_what_ends<const N: usize>(
    cx: &mut TestAppContext,
    asks: Asks,
    ending: [Ends; N],
) {
    cx.executor().allow_parking();
    let shown = capture_feedback(cx);
    let mut failures = Vec::new();
    for ends in ending {
        for escape in [true, false] {
            let case = format!("{asks:?} over {ends:?}, escape: {escape}");
            let _data_dir = isolated_data_dir();
            let mut app = open_app(cx, ends);
            let running = app.ask_over(asks, ends);
            let title = match asks {
                Asks::Message => "Close the window",
                Asks::Draft => "Unsaved changes",
                Asks::Report => "The backup taken on closing failed",
            };
            assert_eq!(last_shown(&shown), Some(title), "{case}");

            running.end(&app.view, &mut app.visual);
            if !dialog_open(&mut app.visual) {
                failures.push(format!("{case}: the dialog is gone"));
                app.visual.update(|window, _| window.remove_window());
                continue;
            }
            let library = app.library_open();
            app.dismiss(asks, escape);

            let draft = match (asks, ends) {
                (Asks::Draft, _) => Some(NEW),
                (Asks::Message, Ends::RefusedSave) => Some(SENT),
                (Asks::Report, Ends::RefusedSave) => Some(NEW),
                _ => None,
            };
            if cx.update(|cx| cx.windows().is_empty()) {
                failures.push(format!("{case}: the window closed"));
                continue;
            }
            if app.library_open() != library || dialog_open(&mut app.visual) != library {
                failures.push(format!("{case}: more than the dialog closed or opened"));
            }
            if app.draft_name().as_deref() != draft {
                failures.push(format!("{case}: the draft reads {:?}", app.draft_name()));
            }
            let message = if asks == Asks::Message { NEW } else { "" };
            if composer_text(&app.view, &app.visual) != message {
                failures.push(format!("{case}: the message is gone"));
            }
            let asked = [
                draft.map(|_| UNSAVED_DISCARD_SELECTOR),
                (asks == Asks::Message).then_some(CONFIRM_ACCEPT_SELECTOR),
            ];
            let expected: Vec<_> = asked.into_iter().flatten().collect();
            let pressed = app.close_discarding();
            if pressed.as_ref() != Some(&expected) {
                failures.push(format!("{case}: the next close pressed {pressed:?}"));
            }
            if !app.visual.windows().is_empty() {
                app.visual.update(|window, _| window.remove_window());
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[gpui::test]
async fn what_ends_beneath_the_question_about_a_message_leaves_it_to_be_answered(
    cx: &mut TestAppContext,
) {
    let ending = [
        Ends::Save,
        Ends::RefusedSave,
        Ends::OtherWrite,
        Ends::ClosingBackup,
        Ends::DataOperation,
    ];
    assert_dismissed_over_what_ends(cx, Asks::Message, ending);
}

#[gpui::test]
async fn what_ends_beneath_the_guard_of_a_draft_leaves_it_to_be_answered(cx: &mut TestAppContext) {
    let ending = [
        Ends::Save,
        Ends::RefusedSave,
        Ends::OtherWrite,
        Ends::ClosingBackup,
        Ends::DataOperation,
    ];
    assert_dismissed_over_what_ends(cx, Asks::Draft, ending);
}

/// The report is only shown once the closing backup is over, which held the one data operation
/// there can be, and no other can be asked for beneath it.
#[gpui::test]
async fn what_ends_beneath_the_report_of_a_failed_closing_backup_leaves_it_to_be_answered(
    cx: &mut TestAppContext,
) {
    let ending = [Ends::Save, Ends::RefusedSave, Ends::OtherWrite];
    assert_dismissed_over_what_ends(cx, Asks::Report, ending);
}

#[gpui::test]
async fn a_save_that_returns_to_settings_leaves_the_question_over_the_library(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut app = open_app(cx, Ends::Save);
    allow_library_reads(&app.visual);
    app.type_message();
    open_settings_at(&mut app.visual, Section::Generation);
    let edit = leak(preset_edit_selector(PresetKind::Instruct));
    click_in_settings(&mut app.visual, edit);
    settle_stored_work(&mut app.visual);
    app.name_draft(SENT);
    app.close();
    let running = Running::Write(hold_write_lock());
    click_unsettled(&mut app.visual, UNSAVED_SAVE_SELECTOR);
    app.close();

    running.end(&app.view, &mut app.visual);

    assert!(app.library_open());
    click(&mut app.visual, CONFIRM_CANCEL_SELECTOR);
    assert!(app.library_open());
    assert_eq!(app.draft_name(), None);
}

#[gpui::test]
async fn a_draft_corrected_while_its_refused_save_runs_is_stored_on_closing(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let mut app = open_app(cx, Ends::RefusedSave);
    let running = app.ask_over(Asks::Draft, Ends::RefusedSave);
    click_unsettled(&mut app.visual, UNSAVED_CANCEL_SELECTOR);
    app.name_draft("Corrected");
    app.close();
    app.close();
    click_unsettled(&mut app.visual, UNSAVED_SAVE_SELECTOR);

    app.close();
    assert!(
        guard_open(&mut app.visual),
        "the correction is still not sent"
    );
    click_unsettled(&mut app.visual, UNSAVED_SAVE_SELECTOR);
    let Running::Write(held) = running else {
        panic!("a save runs");
    };
    store_what_waits(held, &mut app.visual);
    wait_until(&mut app.visual, |visual| visual.windows().is_empty());

    assert!(stored_preset_names().contains(&"Corrected".to_owned()));
}

/// Discards what was typed since the save that runs was sent.
fn discard_the_rest(app: &mut App) {
    click_unsettled(&mut app.visual, UNSAVED_DISCARD_SELECTOR);
    assert!(!guard_open(&mut app.visual));
    assert_eq!(
        app.draft_name().as_deref(),
        Some(NEW),
        "the save still runs"
    );
}

#[gpui::test]
async fn a_rest_discarded_over_a_save_that_is_refused_is_asked_about_with_the_whole_draft(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let mut app = open_app(cx, Ends::RefusedSave);
    let running = app.ask_over(Asks::Draft, Ends::RefusedSave);
    discard_the_rest(&mut app);

    running.end(&app.view, &mut app.visual);

    assert!(!app.visual.windows().is_empty(), "the window stays open");
    assert!(guard_open(&mut app.visual), "the guard asks again");
    assert_eq!(app.draft_name().as_deref(), Some(NEW));
    let reason = name_error(&app.view, &app.visual).expect("the Name field says why");
    assert!(reason.contains(SENT), "{reason}");
    click_unsettled(&mut app.visual, UNSAVED_DISCARD_SELECTOR);
    wait_until(&mut app.visual, |visual| visual.windows().is_empty());
}

/// The guard asked about the rest alone, and by then it is about the whole draft.
#[gpui::test]
async fn a_save_refused_beneath_the_guard_has_the_guard_ask_again(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let mut app = open_app(cx, Ends::RefusedSave);
    let running = app.ask_over(Asks::Draft, Ends::RefusedSave);
    shown.borrow_mut().clear();

    running.end(&app.view, &mut app.visual);

    assert_eq!(last_shown(&shown), Some("Unsaved changes"));
    assert!(guard_open(&mut app.visual));
    let reason = name_error(&app.view, &app.visual).expect("the Name field says why");
    assert!(reason.contains(SENT), "{reason}");
    click_unsettled(&mut app.visual, UNSAVED_CANCEL_SELECTOR);
    assert!(!guard_open(&mut app.visual), "one guard is open, not two");
    assert_eq!(app.draft_name().as_deref(), Some(NEW));
}

#[gpui::test]
async fn a_rest_discarded_over_a_save_goes_once_that_is_stored(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let mut app = open_app(cx, Ends::Save);
    let Running::Write(held) = app.ask_over(Asks::Draft, Ends::Save) else {
        panic!("a save runs");
    };
    discard_the_rest(&mut app);

    store_what_waits(held, &mut app.visual);
    wait_until(&mut app.visual, |visual| visual.windows().is_empty());

    assert_eq!(stored_preset(app.preset).name, SENT);
}

#[gpui::test]
async fn a_close_after_the_rest_is_discarded_does_not_wait_for_the_save(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut app = open_app(cx, Ends::Save);
    let Running::Write(held) = app.ask_over(Asks::Draft, Ends::Save) else {
        panic!("a save runs");
    };
    discard_the_rest(&mut app);

    assert!(app.visual.simulate_close(), "asking again closes at once");

    store_what_waits(held, &mut app.visual);
}

#[gpui::test]
async fn a_discarded_rest_is_asked_about_again_only_if_the_question_about_a_message_is_cancelled(
    cx: &mut TestAppContext,
) {
    for cancelled in [false, true] {
        let _data_dir = isolated_data_dir();
        let mut app = open_app(cx, Ends::Save);
        app.type_message();
        let Running::Write(held) = app.ask_over(Asks::Draft, Ends::Save) else {
            panic!("a save runs");
        };
        discard_the_rest(&mut app);
        app.close();

        if cancelled {
            click_unsettled(&mut app.visual, CONFIRM_CANCEL_SELECTOR);
            app.close();
            app.close();
            assert!(guard_open(&mut app.visual));
            app.visual.update(|window, _| window.remove_window());
        } else {
            click_unsettled(&mut app.visual, CONFIRM_ACCEPT_SELECTOR);
            assert!(app.visual.windows().is_empty(), "nothing is asked again");
        }
        store_what_waits(held, &mut app.visual);
    }
}

#[gpui::test]
async fn a_held_quit_shortcut_waits_for_a_save_that_closes_the_window(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let mut app = open_app(cx, Ends::Save);
    let window = app_window(&app);
    cx.update(|cx| set_app_menu(cx, window));
    app.open_editor();
    app.name_draft(SENT);
    let held = hold_write_lock();
    press_unsettled(&mut app.visual, SAVE_DRAFT_KEYS);
    app.visual.simulate_modifiers_change(Modifiers::command());

    for _ in 0..3 {
        cx.update(|cx| cx.dispatch_action(&Quit));
        app.visual.run_until_parked();
    }

    assert_eq!(app.visual.windows().len(), 1);
    store_what_waits(held, &mut app.visual);
    wait_until(&mut app.visual, |visual| visual.windows().is_empty());
    assert_eq!(indexed_points_newest_first().len(), 1);
}

fn app_window(app: &App) -> WindowHandle<Root> {
    app.visual.windows()[0]
        .downcast()
        .expect("the window shows the app")
}

/// The save asks for the close again when it ends, which must not count as the user's second
/// request, on which the backup is given up.
#[gpui::test]
async fn a_quit_signal_over_a_save_that_closes_the_window_still_takes_the_backup(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let mut app = open_app(cx, Ends::Save);
    app.open_editor();
    app.name_draft(SENT);
    let held = hold_write_lock();
    press_unsettled(&mut app.visual, SAVE_DRAFT_KEYS);
    app.close();

    let running_at_the_end = Rc::new(Cell::new(None));
    let (view, seen) = (app.view.clone(), running_at_the_end.clone());
    cx.update(|cx| {
        cx.on_window_closed(move |cx, _| {
            seen.set(Some(view.read(cx).data_operations().running()));
        })
        .detach();
    });
    let window = app_window(&app);
    let answered = cx.update(|cx| answer_quit_signal(window, cx));
    assert_eq!(answered, std::ops::ControlFlow::Continue(()));
    store_what_waits(held, &mut app.visual);
    wait_until(&mut app.visual, |visual| visual.windows().is_empty());

    assert_eq!(
        running_at_the_end.get(),
        Some(None),
        "the app would quit with the backup under way"
    );
    assert_eq!(indexed_points_newest_first().len(), 1);
}
