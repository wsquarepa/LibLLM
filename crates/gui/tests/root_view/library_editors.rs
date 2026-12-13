//! What every editor of the Library does alike: it opens, saves, is refused and is left the same
//! way, whatever kind of object it holds.

use adamantine_core::preset::{ContextPreset, InstructPreset, ReasoningPreset, Stored};
use adamantine_gui::confirm::UNSAVED_DISCARD_SELECTOR;
use adamantine_gui::keyboard::{NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::{
    CHARACTER_EDITOR_NAME_SELECTOR, CHARACTER_EDITOR_SAVE_SELECTOR, CLOSE_SELECTOR,
    CONTEXT_EDITOR_NAME_SELECTOR, CONTEXT_EDITOR_SAVE_SELECTOR, EDITOR_BACK_SELECTOR,
    EDITOR_NAME_SELECTOR, EDITOR_SAVE_SELECTOR, IMPORT_BACK_SELECTOR,
    INSTRUCT_EDITOR_NAME_SELECTOR, INSTRUCT_EDITOR_SAVE_SELECTOR, Kind, LIBRARY_SELECTOR,
    PERSONA_EDITOR_NAME_SELECTOR, PERSONA_EDITOR_SAVE_SELECTOR, REASONING_EDITOR_NAME_SELECTOR,
    REASONING_EDITOR_SAVE_SELECTOR, REGEX_EDITOR_NAME_SELECTOR, REGEX_EDITOR_SAVE_SELECTOR,
    WORLD_BOOK_EDITOR_NAME_SELECTOR, WORLD_BOOK_EDITOR_SAVE_SELECTOR, rail_selector,
};
use adamantine_storage::db::Database;
use gpui::{ClipboardItem, TestAppContext, VisualTestContext};

use crate::support::*;

/// An editor of one kind: the selectors of its Name field and its Save, and the names stored.
struct Editor {
    kind: Kind,
    name: &'static str,
    save: &'static str,
    stored: fn(&Database) -> Vec<String>,
}

const fn editor(
    kind: Kind,
    name: &'static str,
    save: &'static str,
    stored: fn(&Database) -> Vec<String>,
) -> Editor {
    Editor {
        kind,
        name,
        save,
        stored,
    }
}

fn named<T>(stored: Vec<Stored<T>>, name: fn(T) -> String) -> Vec<String> {
    stored
        .into_iter()
        .map(|stored| name(stored.preset))
        .collect()
}

/// The editors whose drafts the database stores, which is every one but the themes'.
const STORED_EDITORS: [Editor; 10] = [
    editor(
        Kind::Character,
        CHARACTER_EDITOR_NAME_SELECTOR,
        CHARACTER_EDITOR_SAVE_SELECTOR,
        |db| {
            db.list_characters()
                .unwrap()
                .into_iter()
                .map(|(_, name)| name)
                .collect()
        },
    ),
    editor(
        Kind::Persona,
        PERSONA_EDITOR_NAME_SELECTOR,
        PERSONA_EDITOR_SAVE_SELECTOR,
        |db| {
            db.list_personas()
                .unwrap()
                .into_iter()
                .map(|(_, name)| name)
                .collect()
        },
    ),
    editor(
        Kind::SamplingPreset,
        EDITOR_NAME_SELECTOR,
        EDITOR_SAVE_SELECTOR,
        |db| {
            db.list_sampling_presets()
                .unwrap()
                .into_iter()
                .map(|preset| preset.name)
                .collect()
        },
    ),
    editor(
        Kind::InstructPreset,
        INSTRUCT_EDITOR_NAME_SELECTOR,
        INSTRUCT_EDITOR_SAVE_SELECTOR,
        |db| {
            named(db.list_presets::<InstructPreset>().unwrap(), |preset| {
                preset.name
            })
        },
    ),
    editor(
        Kind::ContextPreset,
        CONTEXT_EDITOR_NAME_SELECTOR,
        CONTEXT_EDITOR_SAVE_SELECTOR,
        |db| {
            named(db.list_presets::<ContextPreset>().unwrap(), |preset| {
                preset.name
            })
        },
    ),
    editor(
        Kind::ReasoningPreset,
        REASONING_EDITOR_NAME_SELECTOR,
        REASONING_EDITOR_SAVE_SELECTOR,
        |db| {
            named(db.list_presets::<ReasoningPreset>().unwrap(), |preset| {
                preset.name
            })
        },
    ),
    editor(
        Kind::RegexRule,
        REGEX_EDITOR_NAME_SELECTOR,
        REGEX_EDITOR_SAVE_SELECTOR,
        |db| {
            db.list_regex_rules()
                .unwrap()
                .into_iter()
                .map(|stored| stored.rule.name)
                .collect()
        },
    ),
    editor(
        Kind::WorldBook,
        WORLD_BOOK_EDITOR_NAME_SELECTOR,
        WORLD_BOOK_EDITOR_SAVE_SELECTOR,
        |db| {
            db.list_worldbooks()
                .unwrap()
                .into_iter()
                .map(|book| book.name)
                .collect()
        },
    ),
    editor(
        Kind::SystemPrompt,
        "system-prompt-editor-name",
        "system-prompt-editor-save",
        |db| {
            db.list_system_prompts()
                .unwrap()
                .into_iter()
                .map(|prompt| prompt.name)
                .collect()
        },
    ),
    editor(
        Kind::Macro,
        "macro-editor-name",
        "macro-editor-save",
        |db| {
            db.list_macros()
                .unwrap()
                .into_iter()
                .map(|stored| stored.name)
                .collect()
        },
    ),
];

/// The tables of [`STORED_EDITORS`].
const TABLES: [&str; 10] = [
    "characters",
    "personas",
    "sampling_presets",
    "instruct_presets",
    "context_presets",
    "reasoning_presets",
    "regex_rules",
    "worldbooks",
    "system_prompts",
    "macros",
];

/// Makes the database refuse every new object.
fn refuse_every_new_object() -> String {
    TABLES
        .map(|table| {
            format!(
                "CREATE TRIGGER refuse_{table} BEFORE INSERT ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;"
            )
        })
        .concat()
}

fn allow_new_objects() {
    let drop = TABLES.map(|table| format!("DROP TRIGGER refuse_{table};"));
    stored_database()
        .execute_batch(&drop.concat())
        .expect("the triggers are dropped");
}

/// The names stored that hold "Kept", for a kind that has built-ins.
fn stored_drafts(editor: &Editor) -> Vec<String> {
    let mut names = (editor.stored)(&stored_database());
    names.retain(|name| name.contains("Kept"));
    names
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
fn work_on(visual: &mut VisualTestContext, editor: &Editor) {
    type_into_focus(visual, " more");
    press_unsettled(visual, "backspace");
    visual.write_to_clipboard(ClipboardItem::new_string(" pasted".to_owned()));
    press_unsettled(visual, PASTE_KEYS);
    click_unsettled(visual, editor.name);
    type_into_focus(visual, " again");
    press_unsettled(visual, SAVE_DRAFT_KEYS);
    click_unsettled(visual, editor.save);
}

#[gpui::test]
async fn no_editor_takes_input_or_a_second_save_while_its_save_runs(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let outcomes = STORED_EDITORS.each_ref().map(|editor| {
        name_a_new_one(&mut visual, editor.kind);
        let held = hold_write_lock();
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        work_on(&mut visual, editor);
        store_what_waits(held, &mut visual);
        let open = editor_breadcrumb(&view, &visual).is_some();
        (editor.kind, stored_drafts(editor), open)
    });

    assert_eq!(
        outcomes,
        STORED_EDITORS.map(|editor| (editor.kind, vec!["Kept".to_owned()], false))
    );
}

#[gpui::test]
async fn a_failed_save_gives_every_form_back_with_its_text_and_caret(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let outcomes = STORED_EDITORS.each_ref().map(|editor| {
        name_a_new_one(&mut visual, editor.kind);
        press_unsettled(&mut visual, "left");
        let held = hold_write_lock_then(refuse_every_new_object());
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        work_on(&mut visual, editor);
        store_what_waits(held, &mut visual);
        type_into_focus(&mut visual, "!");
        let text = copied(&mut visual);
        allow_new_objects();
        press(&mut visual, "escape");
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert_eq!(editor_breadcrumb(&view, &visual), None);
        (editor.kind, text)
    });

    assert_eq!(
        outcomes,
        STORED_EDITORS.map(|editor| (editor.kind, Some("Kep!t".to_owned())))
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

    let changed = STORED_EDITORS.each_ref().map(|editor| {
        name_a_new_one(&mut visual, editor.kind);
        press_unsettled(&mut visual, "left");
        let before = painted(&mut visual);
        let held = hold_write_lock();
        press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
        let saving = painted(&mut visual);
        store_what_waits(held, &mut visual);
        (editor.kind, saving != before)
    });

    assert_eq!(changed, STORED_EDITORS.map(|editor| (editor.kind, false)));
}

#[gpui::test]
async fn new_is_refused_over_an_import_view_in_every_section(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);

    let opened = STORED_EDITORS.each_ref().map(|editor| {
        show_section(&mut visual, editor.kind);
        let place = bounds_of(&mut visual, LIBRARY_SELECTOR).center();
        drop_files(&mut visual, place, &paths);
        press(&mut visual, NEW_ITEM_KEYS);
        let shown = (
            editor.kind,
            editor_breadcrumb(&view, &visual),
            import_view(&view, &visual).is_some(),
        );
        if shown.1.is_some() {
            click(&mut visual, EDITOR_BACK_SELECTOR);
        }
        click(&mut visual, IMPORT_BACK_SELECTOR);
        shown
    });

    assert_eq!(
        opened,
        STORED_EDITORS.map(|editor| (editor.kind, None, true))
    );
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

    for (editor, way) in STORED_EDITORS.iter().zip(ways.into_iter().cycle()) {
        let kind = editor.kind;
        let held = leave_a_running_save(&mut visual, kind, String::new(), way);
        assert!(!guard_open(&mut visual), "{kind:?} by {way}");
        assert!(
            editor_breadcrumb(&view, &visual).is_some(),
            "{kind:?} by {way}"
        );
        store_what_waits(held, &mut visual);

        assert!(!guard_open(&mut visual), "{kind:?} by {way}");
        assert_eq!(stored_drafts(editor), ["Kept"], "{kind:?} by {way}");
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
