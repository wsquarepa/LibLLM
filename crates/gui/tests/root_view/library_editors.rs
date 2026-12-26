//! What every editor of the Library does alike: it opens, saves, is refused and is left the same
//! way, whatever kind of object it holds.

use std::path::PathBuf;
#[cfg(unix)]
use std::sync::Arc;

use adamantine_gui::app_view::AppView;
#[cfg(unix)]
use adamantine_gui::confirm::UNSAVED_SAVE_SELECTOR;
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, UNSAVED_CANCEL_SELECTOR, UNSAVED_DISCARD_SELECTOR,
};
use adamantine_gui::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::actions::Act;
#[cfg(unix)]
use adamantine_gui::library::character_editor::CharacterEditor;
use adamantine_gui::library::character_editor::{
    CHARACTER_EDITOR_DEPTH_SELECTOR, CHARACTER_EDITOR_FIELDS_SELECTOR,
    CHARACTER_EDITOR_PICTURE_SELECTOR,
};
use adamantine_gui::library::editor::{
    EDITOR_CANCEL_SELECTOR, EDITOR_ERROR_SELECTOR, EDITOR_NAME_ERROR_SELECTOR, EDITOR_SAVE_SELECTOR,
};
use adamantine_gui::library::importing::IMPORT_BACK_SELECTOR;
#[cfg(unix)]
use adamantine_gui::library::persona_editor::{PERSONA_EDITOR_PICTURE_SELECTOR, PersonaEditor};
use adamantine_gui::library::turn_prompt_preview::{
    TURN_PROMPT_PREVIEW_SELECTOR, TURN_PROMPT_PREVIEW_TOKENS_SELECTOR,
};
use adamantine_gui::library::{
    CLOSE_SELECTOR, EMPTY_SELECTOR, Kind, LIBRARY_SELECTOR, NEW_SELECTOR, rail_selector,
};
#[cfg(unix)]
use gpui::Image;
use gpui::{
    ClipboardItem, Entity, EntityInputHandler as _, FileDropEvent, Pixels, ScrollDelta,
    ScrollEvent, TestAppContext, VisualTestContext, point, px,
};
use gpui_component::WindowExt as _;
use gpui_component::input::AnyInputState;

use crate::support::*;

/// The kinds whose drafts the database stores, which is every one but the themes, and the table
/// of each.
const STORED_KINDS: [(Kind, &str); 10] = [
    (Kind::Character, "characters"),
    (Kind::Persona, "personas"),
    (Kind::SamplingPreset, "sampling_presets"),
    (Kind::InstructPreset, "instruct_presets"),
    (Kind::ContextPreset, "context_presets"),
    (Kind::ReasoningPreset, "reasoning_presets"),
    (Kind::RegexRule, "regex_rules"),
    (Kind::WorldBook, "worldbooks"),
    (Kind::SystemPrompt, "system_prompts"),
    (Kind::Macro, "macros"),
];

/// The kinds whose copy is stored as soon as it is asked for.
const COPIED_AT_ONCE: [Kind; 6] = [
    Kind::SamplingPreset,
    Kind::InstructPreset,
    Kind::ContextPreset,
    Kind::ReasoningPreset,
    Kind::RegexRule,
    Kind::WorldBook,
];

/// Makes the database refuse every new object.
fn refuse_every_new_object() -> String {
    STORED_KINDS
        .map(|(_, table)| {
            format!(
                "CREATE TRIGGER refuse_{table} BEFORE INSERT ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;"
            )
        })
        .concat()
}

fn allow_new_objects() {
    let drop = STORED_KINDS.map(|(_, table)| format!("DROP TRIGGER refuse_{table};"));
    stored_database()
        .execute_batch(&drop.concat())
        .expect("the triggers are dropped");
}

fn open_tables() -> rusqlite::Result<rusqlite::Connection> {
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
}

/// The names in `table` that hold "Kept", which no built-in has.
fn stored_drafts(table: &str) -> rusqlite::Result<Vec<String>> {
    open_tables()?
        .prepare(&format!(
            "SELECT name FROM {table} WHERE name LIKE '%Kept%'"
        ))?
        .query_map([], |row| row.get(0))?
        .collect()
}

fn show_section(visual: &mut VisualTestContext, kind: Kind) {
    click(visual, leak(rail_selector(kind)));
}

/// Opens an editor of `kind` on a new object and names it "Kept", with the caret after it.
fn name_a_new_one(visual: &mut VisualTestContext, kind: Kind) {
    show_section(visual, kind);
    press(visual, NEW_ITEM_KEYS);
    press(visual, SELECT_ALL_KEYS);
    type_into_focus(visual, "Kept");
}

/// What the focused field holds, read as the user would by copying it. Leaves the caret at its end.
fn copied(visual: &mut VisualTestContext) -> Option<String> {
    visual.write_to_clipboard(ClipboardItem::new_string("nothing".to_owned()));
    press_unsettled(visual, SELECT_ALL_KEYS);
    press_unsettled(visual, COPY_KEYS);
    press_unsettled(visual, "end");
    visual.read_from_clipboard()?.text()
}

/// Commits `text` at the caret of the focused field as an input method does, which sends no key.
fn commit_composed(visual: &mut VisualTestContext, text: &str) {
    visual.update(|window, cx| match window.focused_input(cx) {
        Some(AnyInputState::Input(field)) => field.update(cx, |field, cx| {
            field.replace_text_in_range(None, text, window, cx);
        }),
        other => panic!("a one-line field has the focus, not {other:?}"),
    });
    visual.run_until_parked();
}

/// The text in the Name field of the open editor, if one is open.
fn open_name(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, cx| Some(library.draft_head(cx)?.name(cx)))
}

#[gpui::test]
async fn what_reaches_a_form_while_its_save_runs_stays_as_an_unsaved_change_of_the_stored_object(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let outcomes = STORED_KINDS.map(|(kind, table)| {
        name_a_new_one(&mut visual, kind);
        let held = hold_write_lock();
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        commit_composed(&mut visual, "Later");
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        click_unsettled(&mut visual, EDITOR_SAVE_SELECTOR);
        store_what_waits(held, &mut visual);
        let first = (stored_drafts(table), open_name(&view, &visual));
        press(&mut visual, SAVE_DRAFT_KEYS);
        let second = (stored_drafts(table), open_name(&view, &visual));
        (kind, first, second)
    });

    let names = |name: &str| Ok(vec![name.to_owned()]);
    assert_eq!(
        outcomes,
        STORED_KINDS.map(|(kind, _)| (
            kind,
            (names("Kept"), Some("KeptLater".to_owned())),
            (names("KeptLater"), None)
        ))
    );
}

/// The picture the open editor of `kind` shows.
#[cfg(unix)]
fn draft_picture(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    kind: Kind,
) -> Option<Arc<Image>> {
    library(view, visual).read_with(visual, |library, cx| match kind {
        Kind::Persona => library
            .editor::<PersonaEditor>()?
            .read(cx)
            .picture()
            .cloned(),
        _ => library
            .editor::<CharacterEditor>()?
            .read(cx)
            .picture()
            .cloned(),
    })
}

/// Whether the character or persona called "Kept" is stored with a picture.
#[cfg(unix)]
fn kept_has_picture(table: &str) -> rusqlite::Result<bool> {
    open_tables()?.query_row(
        &format!("SELECT picture_png IS NOT NULL FROM {table} WHERE name = 'Kept'"),
        [],
        |row| row.get(0),
    )
}

#[cfg(unix)]
#[gpui::test]
async fn a_picture_that_arrives_around_a_save_stays_in_the_draft(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let kinds = [
        (
            Kind::Character,
            "characters",
            CHARACTER_EDITOR_PICTURE_SELECTOR,
        ),
        (Kind::Persona, "personas", PERSONA_EDITOR_PICTURE_SELECTOR),
    ];

    for (kind, table, change_picture) in kinds {
        for arrives_first in [true, false] {
            let case = format!("{kind:?}, the picture first: {arrives_first}");
            let path = data_dir.path().join(format!("{table}-{arrives_first}.png"));
            std::fs::write(&path, ADA_PICTURE).expect("the picture file is written");
            let mut picture = HeldFile::new(path.clone());
            name_a_new_one(&mut visual, kind);
            click_unsettled(&mut visual, change_picture);
            visual.simulate_path_prompt_response(|_| Some(vec![path]));
            wait_until(&mut visual, |_| picture.has_reader());
            stored_database()
                .execute_batch(&refuse_every_new_object())
                .expect("the triggers are created");
            press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
            wait_until(&mut visual, |visual| {
                rendered(visual, EDITOR_ERROR_SELECTOR).is_some()
            });
            allow_new_objects();
            let held = hold_write_lock();
            let has_picture =
                |visual: &mut VisualTestContext| draft_picture(&view, visual, kind).is_some();

            if arrives_first {
                press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
                picture.release();
                wait_until(&mut visual, has_picture);
                store_what_waits(held, &mut visual);
            } else {
                click_unsettled(&mut visual, CLOSE_SELECTOR);
                click_unsettled(&mut visual, UNSAVED_SAVE_SELECTOR);
                assert!(!guard_open(&mut visual), "{case}");
                let (release, holder) = held;
                release.send(()).expect("the lock holder is waiting");
                holder.join().expect("the lock holder ends");
                // The way out that the save was to take asks again about what is still missing.
                wait_until(&mut visual, guard_open);
                click_unsettled(&mut visual, UNSAVED_CANCEL_SELECTOR);
                picture.release();
                settle_stored_work(&mut visual);
            }

            assert_eq!(kept_has_picture(table), Ok(false), "{case}");
            assert!(has_picture(&mut visual), "{case}");
            let refused = rendered(&mut visual, EDITOR_ERROR_SELECTOR).is_some();
            assert!(
                !refused,
                "{case}: the refusal outlived the save that went through"
            );
            press(&mut visual, SAVE_DRAFT_KEYS);
            assert_eq!(open_name(&view, &visual), None, "{case}");
            assert_eq!(kept_has_picture(table), Ok(true), "{case}");
            stored_database()
                .execute_batch(&format!("DELETE FROM {table} WHERE name = 'Kept';"))
                .expect("the object is deleted");
        }
    }
}

#[gpui::test]
async fn a_failed_save_leaves_the_text_caret_and_footer_of_every_form_in_place(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let outcomes = STORED_KINDS.map(|(kind, _)| {
        name_a_new_one(&mut visual, kind);
        press_unsettled(&mut visual, "left");
        let footer = bounds_of(&mut visual, EDITOR_SAVE_SELECTOR);
        let held = hold_write_lock_then(refuse_every_new_object());
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        commit_composed(&mut visual, "!");
        store_what_waits(held, &mut visual);
        let said = rendered(&mut visual, EDITOR_ERROR_SELECTOR).is_some();
        let kept = bounds_of(&mut visual, EDITOR_SAVE_SELECTOR) == footer;
        type_into_focus(&mut visual, "?");
        let text = copied(&mut visual);
        allow_new_objects();
        press(&mut visual, "escape");
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert_eq!(editor_breadcrumb(&view, &visual), None);
        (kind, text, said, kept)
    });

    assert_eq!(
        outcomes,
        STORED_KINDS.map(|(kind, _)| (kind, Some("Kep!?t".to_owned()), true, true))
    );
}

/// Makes storing an object whose name is LIKE `stored` leave the one called "Old" of the same table unreadable,
/// so that the change goes through and the list read after it does not.
fn spoil_the_list_after_storing(stored: &str) {
    let spoil = STORED_KINDS.map(|(_, table)| {
        // A list shows a damaged name of some kinds, but none can do without the row's key.
        let key = if table == "macros" { "name" } else { "id" };
        format!(
            "CREATE TRIGGER spoil_{table} AFTER INSERT ON {table} WHEN NEW.name LIKE '{stored}'
             BEGIN UPDATE {table} SET {key} = x'ff' WHERE name = 'Old'; END;"
        )
    });
    stored_database()
        .execute_batch(&spoil.concat())
        .expect("the triggers are created");
}

#[gpui::test]
async fn a_save_whose_list_cannot_be_read_again_is_reported_as_stored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    spoil_the_list_after_storing("Kept");

    let outcomes = STORED_KINDS.map(|(kind, table)| {
        show_section(&mut visual, kind);
        press(&mut visual, NEW_ITEM_KEYS);
        press(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, "Old");
        press(&mut visual, SAVE_DRAFT_KEYS);
        name_a_new_one(&mut visual, kind);
        press(&mut visual, SAVE_DRAFT_KEYS);
        let left_open = open_name(&view, &visual).is_some();
        if left_open {
            press(&mut visual, "escape");
            click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        }
        let says_why = rendered(&mut visual, EMPTY_SELECTOR).is_some();
        (kind, stored_drafts(table), left_open, says_why)
    });

    assert_eq!(
        outcomes,
        STORED_KINDS.map(|(kind, _)| (kind, Ok(vec!["Kept".to_owned()]), false, true))
    );
}

/// The boxes, fills, borders and caret the last frame painted.
fn painted(visual: &mut VisualTestContext) -> String {
    visual.update(|window, _| format!("{:?}", window.painted_quads()))
}

#[gpui::test]
async fn a_save_that_runs_shows_nothing_of_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let changed = STORED_KINDS.map(|(kind, _)| {
        name_a_new_one(&mut visual, kind);
        if rendered(&mut visual, TURN_PROMPT_PREVIEW_SELECTOR).is_some() {
            wait_until(&mut visual, |visual| {
                rendered(visual, TURN_PROMPT_PREVIEW_TOKENS_SELECTOR).is_some()
            });
        }
        press_unsettled(&mut visual, "left");
        let before = painted(&mut visual);
        let held = hold_write_lock();
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        let saving = painted(&mut visual);
        store_what_waits(held, &mut visual);
        (kind, saving != before)
    });

    assert_eq!(changed, STORED_KINDS.map(|(kind, _)| (kind, false)));
}

/// What the Name field of the open editor says beside its label.
fn name_error_summary(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<&'static str> {
    library(view, visual).read_with(visual, |library, cx| {
        library.draft_head(cx)?.name_error_summary()
    })
}

#[gpui::test]
async fn a_refused_name_is_said_at_its_field_in_every_section(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let kinds = STORED_KINDS.map(|(kind, _)| kind).into_iter();

    let said: Vec<_> = kinds
        .chain([Kind::Theme])
        .map(|kind| {
            show_section(&mut visual, kind);
            click(&mut visual, NEW_SELECTOR);
            press(&mut visual, SELECT_ALL_KEYS);
            press(&mut visual, "backspace");
            press(&mut visual, SAVE_DRAFT_KEYS);
            let shown = [EDITOR_NAME_ERROR_SELECTOR, EDITOR_ERROR_SELECTOR]
                .map(|selector| rendered(&mut visual, selector).is_some());
            assert_eq!(
                name_error_summary(&view, &visual),
                Some("Needs a name"),
                "{kind:?}"
            );
            assert_eq!(
                rendered(&mut visual, details_of(EDITOR_NAME_ERROR_SELECTOR)),
                None,
                "{kind:?}: a missing name has nothing more to say"
            );
            type_into_focus(&mut visual, "N");
            assert_eq!(editor_name(&view, &visual), "N", "{kind:?} has the focus");
            assert_eq!(name_error(&view, &visual), None, "{kind:?}");
            click(&mut visual, EDITOR_CANCEL_SELECTOR);
            click(&mut visual, UNSAVED_DISCARD_SELECTOR);
            (kind, shown)
        })
        .collect();

    let elsewhere: Vec<_> = said
        .iter()
        .filter(|(_, shown)| *shown != [true, false])
        .collect();
    assert!(elsewhere.is_empty(), "{elsewhere:?}");

    for kind in [Kind::Character, Kind::ContextPreset] {
        for _ in 0..2 {
            name_a_new_one(&mut visual, kind);
            press(&mut visual, SAVE_DRAFT_KEYS);
        }
        let summary = name_error_summary(&view, &visual);
        assert_eq!(summary, Some("Name already in use"), "{kind:?}");
        assert!(
            rendered(&mut visual, details_of(EDITOR_NAME_ERROR_SELECTOR)).is_some(),
            "{kind:?}: Details says which name"
        );
        press(&mut visual, "escape");
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    }
}

/// How many stored objects of `kind` have "Kept" in their name.
fn kept_count(kind: Kind) -> usize {
    match STORED_KINDS.iter().find(|(stored, _)| *stored == kind) {
        Some((_, table)) => stored_drafts(table).expect("the names are read").len(),
        None => std::fs::read_dir(adamantine_config::data_dir().join("themes"))
            .expect("the themes folder is read")
            .count(),
    }
}

#[gpui::test]
async fn new_and_duplicate_answer_their_keys_from_the_filter_of_every_section(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let kinds = STORED_KINDS.map(|(kind, _)| kind).into_iter();

    let answered: Vec<_> = kinds
        .chain([Kind::Theme])
        .map(|kind| {
            show_section(&mut visual, kind);
            press(&mut visual, filter_shortcut());
            press(&mut visual, NEW_ITEM_KEYS);
            let new = editor_breadcrumb(&view, &visual).is_some();
            if !new {
                click(&mut visual, NEW_SELECTOR);
            }
            press(&mut visual, SELECT_ALL_KEYS);
            type_into_focus(&mut visual, "Kept");
            press(&mut visual, SAVE_DRAFT_KEYS);
            press(&mut visual, filter_shortcut());
            type_into_focus(&mut visual, "Kept");
            press(&mut visual, DUPLICATE_ITEM_KEYS);
            // Some kinds store the copy at once and others open an editor on it.
            if editor_breadcrumb(&view, &visual).is_some() {
                press(&mut visual, SAVE_DRAFT_KEYS);
            }
            (kind, new, kept_count(kind))
        })
        .collect();

    let unanswered: Vec<_> = answered
        .iter()
        .filter(|(_, new, kept)| (*new, *kept) != (true, 2))
        .collect();
    assert!(unanswered.is_empty(), "{unanswered:?}");
}

#[gpui::test]
async fn a_copy_whose_list_cannot_be_read_again_is_reported_as_stored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let shown = capture_feedback(cx);
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    spoil_the_list_after_storing("Kept %");

    let outcomes = COPIED_AT_ONCE.map(|kind| {
        for name in ["Old", "Kept"] {
            name_a_new_one(&mut visual, kind);
            press(&mut visual, SELECT_ALL_KEYS);
            type_into_focus(&mut visual, name);
            press(&mut visual, SAVE_DRAFT_KEYS);
        }
        press(&mut visual, filter_shortcut());
        type_into_focus(&mut visual, "Kept");
        press(&mut visual, DUPLICATE_ITEM_KEYS);
        let says_why = rendered(&mut visual, EMPTY_SELECTOR).is_some();
        (kind, kept_count(kind), says_why)
    });

    assert_eq!(outcomes, COPIED_AT_ONCE.map(|kind| (kind, 2, true)));
    assert_eq!(shown.borrow().len(), 0, "{shown:?}");
}

/// The id of the object of `table` called `name`.
fn stored_id(table: &str, name: &str) -> rusqlite::Result<String> {
    let query = format!("SELECT id FROM {table} WHERE name = ?1");
    open_tables()?.query_row(&query, [name], |row| row.get(0))
}

#[gpui::test]
async fn the_log_names_each_changed_object_by_its_id_and_never_a_macro(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (logged, _guard) = capture_log_field("item");

    for (kind, _) in STORED_KINDS {
        name_a_new_one(&mut visual, kind);
        press(&mut visual, SAVE_DRAFT_KEYS);
    }
    show_section(&mut visual, Kind::WorldBook);
    press(&mut visual, filter_shortcut());
    type_into_focus(&mut visual, "Kept");
    press(&mut visual, DUPLICATE_ITEM_KEYS);
    let copy = stored_id("worldbooks", "Kept (copy)");
    click(&mut visual, action(Kind::WorldBook, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    let with_ids = STORED_KINDS.iter().filter(|(kind, _)| *kind != Kind::Macro);
    let mut expected: Vec<_> = with_ids
        .map(|(_, table)| stored_id(table, "Kept").expect("the draft is stored"))
        .collect();
    let copy = copy.expect("the copy is stored");
    expected.extend([copy.clone(), copy]);
    assert_eq!(*logged.lock().expect("the log is not poisoned"), expected);
}

#[gpui::test]
async fn copies_asked_for_in_other_sections_while_one_is_stored_are_all_stored(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    for kind in COPIED_AT_ONCE {
        name_a_new_one(&mut visual, kind);
        press(&mut visual, SAVE_DRAFT_KEYS);
    }

    let held = view.update(&mut visual, |view, cx| view.hold_writes(cx));
    for kind in COPIED_AT_ONCE {
        click_unsettled(&mut visual, leak(rail_selector(kind)));
        press_unsettled(&mut visual, filter_shortcut());
        visual.simulate_input("Kept");
        press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);
    }
    drop(held);
    settle_stored_work(&mut visual);

    assert_eq!(COPIED_AT_ONCE.map(kept_count), [2; 6]);
}

#[gpui::test]
async fn new_is_refused_over_an_import_view_in_every_section(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);

    let opened = STORED_KINDS.map(|(kind, _)| {
        show_section(&mut visual, kind);
        let place = bounds_of(&mut visual, LIBRARY_SELECTOR).center();
        drop_files(&mut visual, place, &paths);
        press(&mut visual, NEW_ITEM_KEYS);
        let shown = (
            kind,
            editor_breadcrumb(&view, &visual),
            import_view(&view, &visual).is_some(),
        );
        if shown.1.is_some() {
            click(&mut visual, EDITOR_CANCEL_SELECTOR);
        }
        click(&mut visual, IMPORT_BACK_SELECTOR);
        shown
    });

    assert_eq!(opened, STORED_KINDS.map(|(kind, _)| (kind, None, true)));
}

/// A way out of an open editor.
#[derive(Clone, Copy, Debug)]
enum Way {
    Escape,
    Cancel,
    CloseButton,
    DroppedFile,
    WindowClose,
}

impl Way {
    /// One for each of [`STORED_KINDS`]. The window closes once.
    const PER_KIND: [Self; STORED_KINDS.len()] = [
        Self::Escape,
        Self::Cancel,
        Self::CloseButton,
        Self::DroppedFile,
        Self::Escape,
        Self::Cancel,
        Self::CloseButton,
        Self::DroppedFile,
        Self::Escape,
        Self::WindowClose,
    ];

    fn take(self, visual: &mut VisualTestContext, files: &[PathBuf]) {
        match self {
            Self::Escape => press_unsettled(visual, "escape"),
            Self::Cancel => click_unsettled(visual, EDITOR_CANCEL_SELECTOR),
            Self::CloseButton => click_unsettled(visual, CLOSE_SELECTOR),
            Self::DroppedFile => {
                let position = bounds_of(visual, LIBRARY_SELECTOR).center();
                drag_files_over(visual, position, files);
                visual.simulate_event(FileDropEvent::Submit { position });
                visual.run_until_parked();
            }
            Self::WindowClose => assert!(!visual.simulate_close(), "the save is under way"),
        }
    }

    /// Asserts that the way out was taken, and shows the Library's list again.
    fn assert_taken(self, view: &Entity<AppView>, visual: &mut VisualTestContext, case: &str) {
        match self {
            Self::Escape | Self::Cancel => {}
            Self::CloseButton => {
                assert!(library_closed(view, visual), "{case}");
                press_library_button(visual);
            }
            Self::DroppedFile => {
                assert!(import_view(view, visual).is_some(), "{case}");
                click(visual, IMPORT_BACK_SELECTOR);
            }
            Self::WindowClose => {
                wait_until(visual, |visual| visual.windows().is_empty());
                return;
            }
        }
        assert_eq!(editor_breadcrumb(view, visual), None, "{case}");
    }
}

/// Saves a new object of every kind over a held write lock that runs `sql` as it ends, asks to
/// leave meanwhile, and asserts that the way out is taken once `answered` has handled the answer.
fn leave_while_saving(
    cx: &mut TestAppContext,
    sql: &str,
    answered: impl Fn(&mut VisualTestContext, &str, &str),
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);

    for ((kind, table), way) in STORED_KINDS.into_iter().zip(Way::PER_KIND) {
        let case = format!("{kind:?} by {way:?}");
        name_a_new_one(&mut visual, kind);
        let held = hold_write_lock_then(sql.to_owned());
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        way.take(&mut visual, &paths);
        assert!(!guard_open(&mut visual), "{case}");
        assert!(editor_breadcrumb(&view, &visual).is_some(), "{case}");
        store_what_waits(held, &mut visual);
        answered(&mut visual, table, &case);
        way.assert_taken(&view, &mut visual, &case);
    }
}

#[gpui::test]
async fn a_way_out_asked_for_while_a_save_runs_is_taken_once_it_is_stored(cx: &mut TestAppContext) {
    leave_while_saving(cx, "", |_, table, case| {
        assert_eq!(stored_drafts(table), Ok(vec!["Kept".to_owned()]), "{case}");
    });
}

#[gpui::test]
async fn a_way_out_asked_for_while_a_save_runs_asks_about_the_draft_once_it_fails(
    cx: &mut TestAppContext,
) {
    leave_while_saving(cx, &refuse_every_new_object(), |visual, table, case| {
        assert!(guard_open(visual), "{case}");
        assert_eq!(stored_drafts(table), Ok(Vec::new()), "{case}");
        allow_new_objects();
        click(visual, UNSAVED_DISCARD_SELECTOR);
    });
}

#[gpui::test]
async fn a_second_close_while_a_save_runs_asks_only_about_what_was_typed_since(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    for (kind, table) in STORED_KINDS {
        name_a_new_one(&mut visual, kind);
        let held = hold_write_lock();
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        assert!(!visual.simulate_close(), "{kind:?}: the save is under way");
        assert!(visual.simulate_close(), "{kind:?}: nothing more is typed");

        type_into_focus(&mut visual, "!");
        assert!(!visual.simulate_close(), "{kind:?}: the window would close");
        visual.run_until_parked();
        assert!(guard_open(&mut visual), "{kind:?}");
        click_unsettled(&mut visual, UNSAVED_CANCEL_SELECTOR);
        store_what_waits(held, &mut visual);

        assert_eq!(stored_drafts(table), Ok(vec!["Kept".to_owned()]));
        assert_eq!(open_name(&view, &visual).as_deref(), Some("Kept!"));
        press(&mut visual, "escape");
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    }
}

/// Scrolls the page of the open character editor by `delta`, down when it is negative.
fn scroll_page(visual: &mut VisualTestContext, delta: Pixels) {
    let page = bounds_of(visual, CHARACTER_EDITOR_FIELDS_SELECTOR);
    visual.simulate_event(ScrollEvent {
        position: page.center(),
        delta: ScrollDelta::Pixels(point(px(0.), delta)),
        ..ScrollEvent::default()
    });
    visual.run_until_parked();
}

#[gpui::test]
async fn a_second_close_while_a_save_runs_leaves_a_draft_that_cannot_be_saved_as_it_is_shown(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    name_a_new_one(&mut visual, Kind::Character);
    let held = hold_write_lock();
    press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
    scroll_page(&mut visual, px(-5000.));
    click_unsettled(&mut visual, CHARACTER_EDITOR_DEPTH_SELECTOR);
    type_into_focus(&mut visual, "x");
    scroll_page(&mut visual, px(5000.));
    let place = |visual: &mut VisualTestContext| {
        draw_again(visual);
        bounds_of(visual, CHARACTER_EDITOR_PICTURE_SELECTOR)
    };
    let before = place(&mut visual);

    assert!(!visual.simulate_close(), "the save is under way");
    assert!(!visual.simulate_close(), "the depth would be lost");
    visual.run_until_parked();

    assert!(guard_open(&mut visual));
    assert_eq!(place(&mut visual), before, "the page is not scrolled");
    store_what_waits(held, &mut visual);
}

#[cfg(unix)]
#[gpui::test]
async fn a_second_close_while_a_save_runs_asks_about_a_picture_being_chosen(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    name_a_new_one(&mut visual, Kind::Character);
    let held = hold_write_lock();
    press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
    click_unsettled(&mut visual, CHARACTER_EDITOR_PICTURE_SELECTOR);

    assert!(!visual.simulate_close(), "the save is under way");
    assert!(!visual.simulate_close(), "the picture would be lost");
    visual.run_until_parked();
    assert!(guard_open(&mut visual));
    store_what_waits(held, &mut visual);
}
