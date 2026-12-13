//! What every editor of the Library does alike: it opens, saves, is refused and is left the same
//! way, whatever kind of object it holds.

use adamantine_gui::confirm::UNSAVED_DISCARD_SELECTOR;
use adamantine_gui::keyboard::{NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::{
    CLOSE_SELECTOR, EDITOR_BACK_SELECTOR, EDITOR_ERROR_SELECTOR, EDITOR_NAME_ERROR_SELECTOR,
    EDITOR_NAME_SELECTOR, EDITOR_SAVE_SELECTOR, IMPORT_BACK_SELECTOR, Kind, LIBRARY_SELECTOR,
    NEW_SELECTOR, rail_selector,
};
use gpui::{ClipboardItem, TestAppContext, VisualTestContext};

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

/// The names in `table` that hold "Kept", which no built-in has.
fn stored_drafts(table: &str) -> rusqlite::Result<Vec<String>> {
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))?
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

/// Puts everything a user can into the form while its save runs: text, a deletion, a paste, a
/// click in the Name field with more text, and another save.
fn work_on(visual: &mut VisualTestContext) {
    type_into_focus(visual, " more");
    press_unsettled(visual, "backspace");
    visual.write_to_clipboard(ClipboardItem::new_string(" pasted".to_owned()));
    press_unsettled(visual, PASTE_KEYS);
    click_unsettled(visual, EDITOR_NAME_SELECTOR);
    type_into_focus(visual, " again");
    press_unsettled(visual, SAVE_DRAFT_KEYS);
    click_unsettled(visual, EDITOR_SAVE_SELECTOR);
}

#[gpui::test]
async fn no_editor_takes_input_or_a_second_save_while_its_save_runs(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let outcomes = STORED_KINDS.map(|(kind, table)| {
        name_a_new_one(&mut visual, kind);
        let held = hold_write_lock();
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        work_on(&mut visual);
        store_what_waits(held, &mut visual);
        let open = editor_breadcrumb(&view, &visual).is_some();
        (kind, stored_drafts(table), open)
    });

    assert_eq!(
        outcomes,
        STORED_KINDS.map(|(kind, _)| (kind, Ok(vec!["Kept".to_owned()]), false))
    );
}

#[gpui::test]
async fn a_failed_save_gives_every_form_back_with_its_text_caret_and_footer_in_place(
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
        work_on(&mut visual);
        store_what_waits(held, &mut visual);
        let said = rendered(&mut visual, EDITOR_ERROR_SELECTOR).is_some();
        let kept = bounds_of(&mut visual, EDITOR_SAVE_SELECTOR) == footer;
        type_into_focus(&mut visual, "!");
        let text = copied(&mut visual);
        allow_new_objects();
        press(&mut visual, "escape");
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert_eq!(editor_breadcrumb(&view, &visual), None);
        (kind, text, said, kept)
    });

    assert_eq!(
        outcomes,
        STORED_KINDS.map(|(kind, _)| (kind, Some("Kep!t".to_owned()), true, true))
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
            type_into_focus(&mut visual, "N");
            assert_eq!(editor_name(&view, &visual), "N", "{kind:?} has the focus");
            assert_eq!(name_error(&view, &visual), None, "{kind:?}");
            click(&mut visual, EDITOR_BACK_SELECTOR);
            click(&mut visual, UNSAVED_DISCARD_SELECTOR);
            (kind, shown)
        })
        .collect();

    let elsewhere: Vec<_> = said
        .iter()
        .filter(|(_, shown)| *shown != [true, false])
        .collect();
    assert!(elsewhere.is_empty(), "{elsewhere:?}");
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
            click(&mut visual, EDITOR_BACK_SELECTOR);
        }
        click(&mut visual, IMPORT_BACK_SELECTOR);
        shown
    });

    assert_eq!(opened, STORED_KINDS.map(|(kind, _)| (kind, None, true)));
}

/// Opens a new object of `kind`, saves it over a held write lock that runs `sql` as it ends, and
/// asks to leave by `way`.
fn leave_a_running_save(
    visual: &mut VisualTestContext,
    kind: Kind,
    sql: String,
    way: &'static str,
) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    name_a_new_one(visual, kind);
    let held = hold_write_lock_then(sql);
    press_unsettled(visual, SAVE_DRAFT_KEYS);
    match way {
        "escape" => press_unsettled(visual, way),
        button => click_unsettled(visual, button),
    }
    held
}

#[gpui::test]
async fn a_way_out_asked_for_while_a_save_runs_is_taken_once_it_is_stored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ways = ["escape", EDITOR_BACK_SELECTOR, CLOSE_SELECTOR];

    for ((kind, table), way) in STORED_KINDS.into_iter().zip(ways.into_iter().cycle()) {
        let held = leave_a_running_save(&mut visual, kind, String::new(), way);
        assert!(!guard_open(&mut visual), "{kind:?} by {way}");
        assert!(
            editor_breadcrumb(&view, &visual).is_some(),
            "{kind:?} by {way}"
        );
        store_what_waits(held, &mut visual);

        assert!(!guard_open(&mut visual), "{kind:?} by {way}");
        assert_eq!(
            stored_drafts(table),
            Ok(vec!["Kept".to_owned()]),
            "{kind:?} by {way}"
        );
        let closed = library_closed(&view, &visual);
        assert_eq!(closed, way == CLOSE_SELECTOR, "{kind:?} by {way}");
        if closed {
            press_library_button(&mut visual);
            settle_stored_work(&mut visual);
        }
        assert_eq!(editor_breadcrumb(&view, &visual), None, "{kind:?} by {way}");
    }
}

#[gpui::test]
async fn a_way_out_asked_for_while_a_save_runs_asks_about_the_draft_once_it_fails(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let held = leave_a_running_save(
        &mut visual,
        Kind::Character,
        refuse_every_new_object(),
        CLOSE_SELECTOR,
    );
    store_what_waits(held, &mut visual);

    assert!(guard_open(&mut visual));
    assert!(editor_breadcrumb(&view, &visual).is_some());
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert!(library_closed(&view, &visual));
}
