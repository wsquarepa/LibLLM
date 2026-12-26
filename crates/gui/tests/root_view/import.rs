//! Importing files by drop or dialog, and replacing stored items.

use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::data_operation::DataOperation;
use adamantine_app::import::{CollisionChoice, ImportKind};
use adamantine_app::preset_store;
use adamantine_app::sessions_store::{self, NewChat};
use adamantine_core::config::Config;
use adamantine_core::preset::{ContextPreset, InstructPreset, PresetKind, ReasoningPreset};
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
#[cfg(unix)]
use adamantine_gui::app_view::FEEDBACK_CLOSE_SELECTOR;
use adamantine_gui::app_view::{AppView, FEEDBACK_DETAILS_SELECTOR, FeedbackText};
use adamantine_gui::chat_view::COMPOSER_CARD_SELECTOR;
#[cfg(unix)]
use adamantine_gui::chat_view::START_CHARACTER_SELECTOR;
use adamantine_gui::composer_chips::{
    PROMPT_CHIP_SELECTOR, SAMPLING_CHIP_SELECTOR, prompt_option_selector,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, UNSAVED_CANCEL_SELECTOR, UNSAVED_DISCARD_SELECTOR,
};
use adamantine_gui::import_view::{
    IMPORT_COMMIT_SELECTOR, IMPORT_DROP_OVERLAY_SELECTOR, IMPORT_VIEW_SELECTOR, ImportRow,
    RowState, collision_option_selector, collision_select_selector, kind_option_selector,
    kind_select_selector, row_selector,
};
use adamantine_gui::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS};
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::importing::IMPORT_BACK_SELECTOR;
use adamantine_gui::library::sampling_editor::SamplingEditor;
use adamantine_gui::library::{
    CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR, IMPORT_SELECTOR as LIBRARY_IMPORT_SELECTOR, Kind,
    LIBRARY_SELECTOR, rail_selector,
};
use adamantine_gui::new_chat::WIZARD_IMPORT_SELECTOR;
#[cfg(unix)]
use adamantine_gui::new_chat::{
    WIZARD_CREATE_SELECTOR, WIZARD_NEXT_SELECTOR, WIZARD_PRESET_SELECTOR, new_chat_preset_selector,
};
use adamantine_gui::settings_modal::{SETTINGS_SELECTOR, Section};
#[cfg(unix)]
use adamantine_gui::sidebar::LIBRARY_BUTTON_SELECTOR;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use adamantine_storage::ObjectKind;
use gpui::{Entity, FileDropEvent, Pixels, TestAppContext, VisualTestContext, px};
use gpui_component::Theme;
use tokio::runtime::Runtime;

use crate::support::*;

const ROW_DETAILS_SELECTOR: &str = "import-row-line-details";
const DROP_LABEL_SELECTOR: &str = "import-drop-label";
/// A PNG picture of one pixel, which holds no character card.
const PLAIN_PICTURE: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\
\x00\x00\x00\x90wS\xde\x00\x00\x00\x0cIDATx\x9cchpP\x00\x00\x02$\x00\xe1\xabYb'\x00\x00\x00\x00IEND\xaeB`\x82";

const CHARACTER_CARD: ImportKind = ImportKind::Object(ObjectKind::Character);
const WORLD_BOOK: ImportKind = ImportKind::Object(ObjectKind::Worldbook);
const PERSONA: ImportKind = ImportKind::Object(ObjectKind::Persona);
const SYSTEM_PROMPT: ImportKind = ImportKind::Object(ObjectKind::SystemPrompt);
const INSTRUCT: ImportKind = ImportKind::Object(ObjectKind::Preset(PresetKind::Instruct));
const CONTEXT: ImportKind = ImportKind::Object(ObjectKind::Preset(PresetKind::Context));
const REASONING: ImportKind = ImportKind::Object(ObjectKind::Preset(PresetKind::Reasoning));
const SAMPLING: ImportKind = ImportKind::Object(ObjectKind::SamplingPreset);
const MACRO: ImportKind = ImportKind::Object(ObjectKind::Macro);

const DROPPED_BOOK: &str = r#"{"name": "Lore", "entries": {"0": {"key": ["k"], "content": "c"}, "1": {"key": ["l"], "content": "d"}}}"#;

/// The kinds that read a `.json` file, in the order a row offers them.
fn json_kinds() -> Vec<ImportKind> {
    vec![
        CHARACTER_CARD,
        WORLD_BOOK,
        ImportKind::Theme,
        INSTRUCT,
        CONTEXT,
        REASONING,
        SAMPLING,
        MACRO,
    ]
}

/// The rows as (kind, name, preview, state).
fn row_summaries(rows: &[ImportRow]) -> Vec<(Option<ImportKind>, &str, &str, &RowState)> {
    rows.iter()
        .map(|row| {
            (
                row.kind,
                row.name.as_str(),
                row.preview.as_str(),
                &row.state,
            )
        })
        .collect()
}

#[gpui::test]
async fn files_dropped_on_the_window_show_the_overlay_then_one_row_per_item(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("grace.json", DROPPED_CARD),
        ("lore.json", DROPPED_BOOK),
        ("Dana.txt", "A dancer.\nOf note."),
    ]);
    let position = somewhere_in_the_window(&mut visual);

    drag_files_over(&mut visual, position, &paths);
    assert!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR).is_some());
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    let overlay = bounds_of(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR);
    let label = bounds_of(&mut visual, DROP_LABEL_SELECTOR);
    let ring = visual.update(|_, cx| Theme::global(cx).ring);
    assert!(overlay.contains(&label.center()));
    assert!(
        visual.update(|window, _| {
            let label = label.scale(window.scale_factor());
            window.painted_quads().into_iter().any(|quad| {
                quad.bounds == label
                    && quad.border_widths.top.as_f32() > 0.
                    && quad.border_color == ring
            })
        }),
        "the label's box has an edge"
    );

    visual.simulate_event(FileDropEvent::Submit { position });
    let rows = import_rows(&view, &mut visual);

    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    assert!(rendered(&mut visual, IMPORT_VIEW_SELECTOR).is_some());
    assert_eq!(
        row_summaries(&rows),
        [
            (
                Some(CHARACTER_CARD),
                "Grace Hopper",
                "1 greeting",
                &RowState::Ready
            ),
            (Some(WORLD_BOOK), "Lore", "2 entries", &RowState::Ready),
            (
                None,
                "Dana.txt",
                "",
                &RowState::Unreadable("Not a recognised file; choose its kind".to_owned())
            ),
        ]
    );
    let kinds: Vec<Vec<ImportKind>> = rows.iter().map(|row| row.kinds.clone()).collect();
    assert_eq!(
        kinds,
        [json_kinds(), json_kinds(), vec![PERSONA, SYSTEM_PROMPT],],
        "a row offers the kinds that read its extension"
    );
}

#[gpui::test]
async fn files_dropped_on_the_composer_are_not_imported(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let composer = rendered(&mut visual, COMPOSER_CARD_SELECTOR)
        .expect("the composer is shown")
        .center();

    drag_files_over(&mut visual, composer, &paths);
    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    visual.simulate_event(FileDropEvent::Submit { position: composer });
    settle_stored_work(&mut visual);

    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    assert!(!dialog_open(&mut visual));
}

#[gpui::test]
async fn files_dropped_while_settings_is_open_are_ignored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    open_settings(&mut visual);
    let settings = rendered(&mut visual, SETTINGS_SELECTOR)
        .expect("Settings is shown")
        .center();

    drag_files_over(&mut visual, settings, &paths);
    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    visual.simulate_event(FileDropEvent::Submit { position: settings });
    settle_stored_work(&mut visual);

    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
}

#[gpui::test]
async fn files_dropped_while_a_data_operation_runs_are_ignored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    let restore = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::Restore)
        })
        .expect("nothing else runs");

    drag_files_over(&mut visual, position, &paths);
    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    visual.simulate_event(FileDropEvent::Submit { position });
    settle_stored_work(&mut visual);

    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    drop(restore);
}

#[gpui::test]
async fn an_import_button_held_off_by_a_data_operation_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let _restore = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::Restore)
        })
        .expect("nothing else runs");
    let reason: &'static str = leak(DataOperation::Restore.wait_note());

    open_wizard(&view, &mut visual);
    hover(&mut visual, WIZARD_IMPORT_SELECTOR);
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(rendered(&mut visual, reason).is_some(), "in the wizard");

    keys(&mut visual, "escape");
    press_library_button(&mut visual);
    hover(&mut visual, LIBRARY_IMPORT_SELECTOR);
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(rendered(&mut visual, reason).is_some(), "in the Library");
}

fn in_the_library(visual: &mut VisualTestContext) -> gpui::Point<Pixels> {
    rendered(visual, LIBRARY_SELECTOR)
        .expect("the Library is shown")
        .center()
}

#[gpui::test]
async fn files_dropped_on_the_library_open_the_import_view_in_place_of_the_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = in_the_library(&mut visual);

    drag_files_over(&mut visual, position, &paths);
    assert!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR).is_some());
    visual.simulate_event(FileDropEvent::Submit { position });
    let rows = import_rows(&view, &mut visual);

    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    assert_eq!(
        row_summaries(&rows),
        [(
            Some(CHARACTER_CARD),
            "Grace Hopper",
            "1 greeting",
            &RowState::Ready
        )]
    );
    click(&mut visual, IMPORT_BACK_SELECTOR);
    assert!(import_view(&view, &visual).is_none());
    assert!(!library_closed(&view, &visual), "Back returns to the list");
    assert_eq!(
        card_labels(&view, &visual),
        [
            "Ada Lovelace, Used by 2 sessions",
            "Bob Builder, Used by no sessions"
        ]
    );
}

#[gpui::test]
async fn files_dropped_on_the_library_show_at_once_whatever_is_being_stored(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::SamplingPreset)));
    click(&mut visual, preset_row(creative));
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = in_the_library(&mut visual);
    let held = hold_write_lock();
    press_unsettled(&mut visual, DUPLICATE_ITEM_KEYS);

    drag_files_over(&mut visual, position, &paths);
    visual.simulate_event(FileDropEvent::Submit { position });
    visual.run_until_parked();
    let shown = import_view(&view, &visual).is_some();
    store_what_waits(held, &mut visual);

    assert!(shown, "no section can be chosen that would drop the import");
}

#[gpui::test]
async fn a_drop_on_a_changed_draft_asks_first_and_cancel_drops_the_import(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    show_presets(&mut visual);
    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Terse");
    let position = in_the_library(&mut visual);

    drag_files_over(&mut visual, position, &paths);
    assert_eq!(
        rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR),
        None,
        "a changed draft is asked about before anything is imported"
    );
    visual.simulate_event(FileDropEvent::Submit { position });
    settle_stored_work(&mut visual);
    assert!(guard_open(&mut visual));
    assert!(import_view(&view, &visual).is_none());
    drag_files_over(&mut visual, position, &paths);
    assert_eq!(
        rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR),
        None,
        "the guard takes no drop"
    );
    visual.simulate_event(FileDropEvent::Exited);
    click(&mut visual, UNSAVED_CANCEL_SELECTOR);

    assert!(import_view(&view, &visual).is_none());
    assert_eq!(editor_name(&view, &visual), "Terse");

    drop_files(&mut visual, position, &paths);
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    let rows = import_rows(&view, &mut visual);
    assert_eq!(rows.len(), 1);
    assert!(library(&view, &visual).read_with(&visual, |library, _| {
        library.editor::<SamplingEditor>().is_none()
    }));
}

#[gpui::test]
async fn files_dropped_over_a_question_are_ignored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    show_presets(&mut visual);
    click(&mut visual, preset_row(creative));
    press(&mut visual, "delete");
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    let position = in_the_library(&mut visual);

    drag_files_over(&mut visual, position, &paths);
    assert_eq!(rendered(&mut visual, IMPORT_DROP_OVERLAY_SELECTOR), None);
    visual.simulate_event(FileDropEvent::Submit { position });
    settle_stored_work(&mut visual);

    assert!(import_view(&view, &visual).is_none());
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
}

#[gpui::test]
async fn a_toasts_details_ask_about_a_changed_draft_before_they_show_the_import(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    press_library_button(&mut visual);
    show_presets(&mut visual);
    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Terse");

    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);

    assert!(guard_open(&mut visual));
    assert!(import_view(&view, &visual).is_none());
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );
}

#[gpui::test]
async fn import_in_characters_reads_each_file_as_what_it_is_and_one_it_cannot_tell_as_a_card(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[
        ("lore.json", DROPPED_BOOK),
        ("bare.json", r#"{"name": "Bare"}"#),
        ("Dana.txt", "A dancer."),
    ]);

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [
            (Some(WORLD_BOOK), "Lore", "2 entries", &RowState::Ready),
            (
                Some(CHARACTER_CARD),
                "Bare",
                "0 greetings",
                &RowState::Ready
            ),
            (
                None,
                "Dana.txt",
                "",
                &RowState::Unreadable("Not a recognised file; choose its kind".to_owned())
            ),
        ]
    );
    pick(
        &mut visual,
        leak(kind_select_selector(1)),
        kind_option_selector(1, MACRO),
    );
    assert!(
        matches!(
            &import_rows(&view, &mut visual)[1].state,
            RowState::Unreadable(_)
        ),
        "a kind chosen for the file is the kind it is read as"
    );
    commit_import(&view, &mut visual);
    assert_eq!(
        import_rows(&view, &mut visual)[2].state,
        RowState::Unreadable(
            "Not a recognised file; import it again to choose its kind".to_owned()
        ),
        "nothing can be chosen any more"
    );
    assert_eq!(stored_character_names(), ["Ada Lovelace", "Bob Builder"]);
    let books = stored_database()
        .list_worldbooks()
        .expect("the books are read");
    assert!(books.iter().any(|book| book.name == "Lore"), "{books:?}");
}

#[gpui::test]
async fn a_world_book_says_what_it_leaves_out_before_and_after_it_is_stored(
    cx: &mut TestAppContext,
) {
    const PARTIAL_BOOK: &str = r#"{"name": "Lore", "entries": {
        "0": {"key": ["k"], "content": "c"},
        "1": {"key": ["l"], "content": "d", "disable": true},
        "2": {"key": ["m"], "content": ""}}}"#;
    const LEFT_OUT: &str = "1 disabled entry left out, 1 empty entry left out. 1 entry";
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("lore.json", PARTIAL_BOOK)]);
    click(&mut visual, leak(rail_selector(Kind::WorldBook)));

    import_through_the_dialog(&mut visual, &paths);
    assert_eq!(import_rows(&view, &mut visual)[0].preview, LEFT_OUT);
    commit_import(&view, &mut visual);

    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        row_summaries(&rows),
        [(Some(WORLD_BOOK), "Lore", LEFT_OUT, &RowState::Imported)]
    );
    draw_next_frame(&mut visual);
    assert!(
        rendered(&mut visual, ROW_DETAILS_SELECTOR).is_none(),
        "the whole line fits"
    );
}

#[gpui::test]
async fn a_line_that_does_not_fit_its_row_has_details_whether_or_not_the_row_failed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(gpui::size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    allow_library_reads(&visual);
    let long_name = format!("{}.json", "the lore of the northern coast ".repeat(6));
    let (_files, paths) = files_to_import(&[(&long_name, DROPPED_BOOK)]);
    let position = somewhere_in_the_window(&mut visual);

    drop_files(&mut visual, position, &paths);

    assert_eq!(
        import_rows(&view, &mut visual)[0].state,
        RowState::Ready,
        "the row did not fail"
    );
    // Whether the line was cut is known once a frame has drawn it.
    draw_next_frame(&mut visual);
    assert!(rendered(&mut visual, ROW_DETAILS_SELECTOR).is_some());
}

const DAMAGED: &str = "This file is damaged: it is not valid JSON";

#[gpui::test]
async fn a_row_says_plainly_why_a_file_cannot_be_imported_and_keeps_the_rest_for_details(
    cx: &mut TestAppContext,
) {
    for (name, contents, said, in_details, offers_kinds) in [
        (
            "plain.png",
            PLAIN_PICTURE,
            "This picture has no character card in it",
            "PNG file does not contain a 'chara' tEXt chunk",
            false,
        ),
        (
            "broken.json",
            b"{not json".as_slice(),
            DAMAGED,
            "key must be a string at line 1 column 2",
            false,
        ),
        (
            "Dana.txt",
            b"A dancer.".as_slice(),
            "Not a recognised file; choose its kind",
            "",
            true,
        ),
    ] {
        let _data_dir = isolated_data_dir();
        let (startup, _) = library_startup();
        let shown = capture_feedback(cx);
        let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
        let files = tempfile::tempdir().expect("a directory for the file");
        let path = files.path().join(name);
        std::fs::write(&path, contents).expect("the file is written");

        import_through_the_dialog(&mut visual, std::slice::from_ref(&path));
        let rows = import_rows(&view, &mut visual);
        draw_next_frame(&mut visual);

        assert_eq!(rows[0].state, RowState::Unreadable(said.to_owned()));
        assert_eq!(
            rendered(&mut visual, leak(kind_select_selector(0))).is_some(),
            offers_kinds,
            "{name}"
        );
        if !in_details.is_empty() {
            click(&mut visual, ROW_DETAILS_SELECTOR);
            assert_report_text(&shown, "Not imported", &[name, in_details]);
        }
    }
}

#[gpui::test]
async fn the_footer_counts_the_files_left_out_before_the_import_and_nothing_moves(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("grace.json", DROPPED_CARD),
        ("broken.json", "{not json"),
        ("Dana.txt", "A dancer."),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    let smallest = gpui::size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT));

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("2 will not be imported")
    );
    let mut said = Vec::new();
    for window in [gpui::size(px(1200.), px(800.)), smallest] {
        visual.simulate_resize(window);
        draw_next_frame(&mut visual);
        said.push((
            bounds_of(&mut visual, IMPORT_COMMIT_SELECTOR),
            bounds_of(&mut visual, leak(row_selector(0, 0))),
        ));
    }

    visual.simulate_resize(gpui::size(px(1200.), px(800.)));
    pick(
        &mut visual,
        leak(kind_select_selector(2)),
        kind_option_selector(2, PERSONA),
    );
    import_rows(&view, &mut visual);
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("1 will not be imported")
    );
    commit_import(&view, &mut visual);
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 2 of 3, 1 failed")
    );

    let library = in_the_library(&mut visual);
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    drop_files(&mut visual, library, &paths[..1]);
    import_rows(&view, &mut visual);
    assert_eq!(import_status(&view, &visual), None);
    for (window, (button, first_row)) in [gpui::size(px(1200.), px(800.)), smallest]
        .into_iter()
        .zip(said)
    {
        visual.simulate_resize(window);
        draw_next_frame(&mut visual);
        assert_eq!(
            bounds_of(&mut visual, IMPORT_COMMIT_SELECTOR),
            button,
            "{window:?}"
        );
        assert_eq!(
            bounds_of(&mut visual, leak(row_selector(0, 0))),
            first_row,
            "{window:?}"
        );
    }
}

#[gpui::test]
async fn the_second_click_of_a_double_click_on_import_does_not_leave_the_result(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    import_through_the_dialog(&mut visual, &paths);
    import_rows(&view, &mut visual);
    let button = bounds_of(&mut visual, IMPORT_COMMIT_SELECTOR).center();
    commit_import(&view, &mut visual);

    click_at(&mut visual, button, 2);
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );

    click_at(&mut visual, button, 1);
    assert!(import_view(&view, &visual).is_none());
}

#[gpui::test]
async fn every_row_shows_its_file_and_stays_in_place_from_reading_to_its_end(
    cx: &mut TestAppContext,
) {
    for window in [
        gpui::size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)),
        gpui::size(px(1200.), px(800.)),
    ] {
        let _data_dir = isolated_data_dir();
        let (startup, _) = library_startup();
        let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
        visual.simulate_resize(window);
        settle_stored_work(&mut visual);
        let (_files, paths) = files_to_import(&[
            ("grace.json", DROPPED_CARD),
            ("broken.json", "{not json"),
            ("ada.json", DROPPED_ADA),
            ("lore.json", DROPPED_BOOK),
        ]);
        let position = in_the_library(&mut visual);
        drag_files_over(&mut visual, position, &paths);
        drop_without_running_tasks(&mut visual, position);
        let rows = |visual: &mut VisualTestContext| -> Vec<_> {
            (0..paths.len())
                .map(|file| bounds_of(visual, leak(row_selector(file, 0))))
                .collect()
        };
        // The damaged file, the second, loses its kind select once it is read.
        let kinds = |visual: &mut VisualTestContext| -> Vec<_> {
            [0, 2, 3]
                .map(|file| bounds_of(visual, leak(kind_select_selector(file))))
                .to_vec()
        };
        assert!(
            import_view(&view, &visual)
                .expect("the Import view is open")
                .read_with(&visual, |import, _| import
                    .rows()
                    .iter()
                    .all(|row| matches!(row.state, RowState::Reading))),
            "{window:?}: no file is shown as read yet"
        );
        let (reading, offered) = (rows(&mut visual), kinds(&mut visual));
        let view_width = bounds_of(&mut visual, IMPORT_VIEW_SELECTOR).size.width;
        for (row, kind) in [&reading[0], &reading[2], &reading[3]]
            .into_iter()
            .zip(&offered)
        {
            assert!(
                kind.top() > row.center().y || kind.left() - row.left() >= view_width / 2.,
                "{window:?}: the file has too little room beside {kind:?} in {row:?}"
            );
        }

        import_rows(&view, &mut visual);
        assert_eq!(rows(&mut visual), reading, "{window:?}: once read");
        assert_eq!(kinds(&mut visual), offered, "{window:?}: once read");
        let collision = leak(collision_select_selector(2, 0));
        let choice = bounds_of(&mut visual, collision);
        store_grace_behind_the_import_view();
        commit_import(&view, &mut visual);
        let states: Vec<RowState> = import_rows(&view, &mut visual)
            .into_iter()
            .map(|row| row.state)
            .collect();
        assert!(
            matches!(
                states.as_slice(),
                [
                    RowState::Failed(_),
                    RowState::Unreadable(_),
                    RowState::Imported,
                    RowState::Imported
                ]
            ),
            "{states:?}"
        );
        assert_eq!(rows(&mut visual), reading, "{window:?}: once stored");
        assert_eq!(kinds(&mut visual), offered, "{window:?}: once stored");
        assert_eq!(bounds_of(&mut visual, collision), choice, "{window:?}");
    }
}

#[gpui::test]
async fn the_finished_page_counts_the_files_that_failed_and_enter_leaves_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) =
        files_to_import(&[("grace.json", DROPPED_CARD), ("broken.json", "{not json")]);

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);
    assert_eq!(rows[1].state, RowState::Unreadable(DAMAGED.to_owned()));
    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 2, 1 failed")
    );
    activate_focused(&mut visual);
    assert!(import_view(&view, &visual).is_none());
    assert!(!library_closed(&view, &visual), "Done returns to the list");

    let library = in_the_library(&mut visual);
    drop_files(&mut visual, library, &paths[1..]);
    import_rows(&view, &mut visual);
    assert_eq!(ready_count(&view, &visual), 0);
    activate_focused(&mut visual);
    assert!(
        import_view(&view, &visual).is_some(),
        "Enter leaves only a finished import"
    );
}

#[gpui::test]
async fn a_card_row_says_whether_it_has_a_picture_and_what_importing_drops(
    cx: &mut TestAppContext,
) {
    const DROPPING_CARD: &str = r#"{"spec": "chara_card_v3", "data": {"name": "Kept", "first_mes": "Hi",
        "tags": ["a"], "creator": "Me", "character_book": {"entries": []},
        "extensions": {"fav": true}}}"#;
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (files, mut paths) = files_to_import(&[("kept.json", DROPPING_CARD)]);
    let png = files.path().join("ada.png");
    std::fs::write(
        &png,
        include_bytes!("../../../cli/tests/fixtures/ada-card-v3.png"),
    )
    .unwrap();
    paths.push(png);

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [
            (
                Some(CHARACTER_CARD),
                "Kept",
                "tags, creator, character book, fav left out. 1 greeting",
                &RowState::Ready
            ),
            (
                Some(CHARACTER_CARD),
                "Ada V3",
                "tags, creator left out. 2 greetings, picture",
                &RowState::Ready
            ),
        ]
    );
}

#[gpui::test]
async fn import_in_personas_reads_a_text_file_as_a_persona(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[(" Dana .txt", "A dancer.\nOf note.")]);
    click(&mut visual, leak(rail_selector(Kind::Persona)));

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [(Some(PERSONA), "Dana", "A dancer.", &RowState::Ready)]
    );
}

#[gpui::test]
async fn a_persona_file_whose_stem_is_blank_is_refused_on_its_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("   .txt", "A nobody.")]);
    click(&mut visual, leak(rail_selector(Kind::Persona)));

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    let [row] = rows.as_slice() else {
        panic!("one row: {rows:?}");
    };
    let RowState::Unreadable(reason) = &row.state else {
        panic!("the row is refused: {row:?}");
    };
    assert_eq!(reason, "The Persona name is empty");
}

#[gpui::test]
async fn import_in_system_prompts_reads_a_text_file_as_a_system_prompt_and_offers_replace_on_a_collision(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[
        (" Muse .txt", "Be poetic.\nBe brief."),
        ("ASSISTANT.txt", "Be helpful."),
    ]);
    click(&mut visual, leak(rail_selector(Kind::SystemPrompt)));

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [
            (Some(SYSTEM_PROMPT), "Muse", "Be poetic.", &RowState::Ready),
            (
                Some(SYSTEM_PROMPT),
                "ASSISTANT (2)",
                "Be helpful.",
                &RowState::Ready
            ),
        ]
    );
    assert_eq!(
        (rows[0].collision, rows[1].collision),
        (None, Some(CollisionChoice::Rename))
    );
    assert!(offers_replace(&mut visual, 1, 0));
}

#[gpui::test]
async fn import_in_macros_lists_the_stored_macro(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[(
        "greet.json",
        r#"{"kind": "macro", "name": "greet", "template": "Hello {{1}}"}"#,
    )]);
    click(&mut visual, leak(rail_selector(Kind::Macro)));

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        rows[0].kind,
        Some(MACRO),
        "the Macro file is read as a Macro"
    );
    assert_eq!(
        (rows[0].name.as_str(), &rows[0].state),
        ("greet", &RowState::Ready)
    );

    commit_import(&view, &mut visual);
    click(&mut visual, IMPORT_BACK_SELECTOR);

    assert_eq!(
        stored_database()
            .find_macro("greet")
            .expect("the Macros are read")
            .map(|stored| stored.template),
        Some("Hello {{1}}".to_owned())
    );
    assert!(
        rendered(&mut visual, "library-macro-row-greet").is_some(),
        "the list shows the imported Macro"
    );
}

#[gpui::test]
async fn import_in_themes_reads_a_json_file_as_a_theme_set(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let set = theme_set(&[OCEAN_THEME]);
    let (_files, paths) = files_to_import(&[("shared.json", &set)]);
    click(&mut visual, leak(rail_selector(Kind::Theme)));

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [(Some(ImportKind::Theme), "Ocean", "Dark", &RowState::Ready)]
    );
    commit_import(&view, &mut visual);
    assert_eq!(
        theme_files(),
        [("ocean.json".to_owned(), vec![theme_value(OCEAN_THEME)])]
    );
}

#[gpui::test]
async fn the_kind_select_reads_a_file_as_the_kind_chosen(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("Dana.txt", "A dancer.\nOf note.")]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    assert_eq!(import_rows(&view, &mut visual)[0].kind, None);

    pick(
        &mut visual,
        leak(kind_select_selector(0)),
        kind_option_selector(0, SYSTEM_PROMPT),
    );
    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [(Some(SYSTEM_PROMPT), "Dana", "A dancer.", &RowState::Ready)]
    );
    pick(
        &mut visual,
        leak(kind_select_selector(0)),
        kind_option_selector(0, PERSONA),
    );
    assert_eq!(import_rows(&view, &mut visual)[0].kind, Some(PERSONA));
}

const DROPPED_ADA: &str = r#"{"name": "Ada Lovelace", "description": "Another Ada."}"#;
const DROPPED_LOWERCASE_ADA: &str = r#"{"name": "ada lovelace", "description": "Yet another."}"#;

fn stored_character_names() -> Vec<String> {
    let mut names: Vec<String> = stored_database()
        .list_characters()
        .expect("the characters are listed")
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    names.sort();
    names
}

fn ready_count(view: &Entity<AppView>, visual: &VisualTestContext) -> usize {
    import_view(view, visual)
        .expect("the Import view is open")
        .read_with(visual, |import, _| import.ready_count())
}

#[gpui::test]
async fn rename_is_the_default_for_taken_names_and_skip_leaves_an_item_out(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("ada.json", DROPPED_ADA),
        ("ada-again.json", DROPPED_LOWERCASE_ADA),
        ("grace.json", DROPPED_CARD),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);

    let rows = import_rows(&view, &mut visual);
    let shown: Vec<(&str, Option<CollisionChoice>)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.collision))
        .collect();
    assert_eq!(
        shown,
        [
            ("Ada Lovelace (2)", Some(CollisionChoice::Rename)),
            ("ada lovelace (3)", Some(CollisionChoice::Rename)),
            ("Grace Hopper", None),
        ]
    );
    assert_eq!(ready_count(&view, &visual), 3);

    pick(
        &mut visual,
        leak(collision_select_selector(1, 0)),
        collision_option_selector(1, 0, CollisionChoice::Skip),
    );
    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        (rows[1].name.as_str(), rows[1].collision, &rows[1].state),
        (
            "ada lovelace",
            Some(CollisionChoice::Skip),
            &RowState::Skipped
        )
    );
    assert_eq!(ready_count(&view, &visual), 2);

    commit_import(&view, &mut visual);

    let states: Vec<RowState> = import_rows(&view, &mut visual)
        .into_iter()
        .map(|row| row.state)
        .collect();
    assert_eq!(
        states,
        [RowState::Imported, RowState::Skipped, RowState::Imported]
    );
    assert_eq!(
        stored_character_names(),
        [
            "Ada Lovelace",
            "Ada Lovelace (2)",
            "Bob Builder",
            "Grace Hopper"
        ]
    );
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 2 of 2")
    );
    assert!(
        !feedback
            .borrow()
            .iter()
            .any(|text| matches!(text, FeedbackText::Toast(text) if text.starts_with("Imported"))),
        "no toast while the Library shows the result"
    );
}

/// Stores Grace Hopper from another connection after the Import view has read the stored
/// names, so the row that brings her fails when it is stored.
fn store_grace_behind_the_import_view() {
    import_card(&stored_database(), DROPPED_CARD);
}

#[gpui::test]
async fn a_row_that_fails_to_store_shows_why_and_the_others_are_stored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("grace.json", DROPPED_CARD),
        (
            "dashed.json",
            r#"{"name": "ADA LOVELACE", "description": "d"}"#,
        ),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        (rows[1].name.as_str(), rows[1].collision),
        ("ADA LOVELACE (2)", Some(CollisionChoice::Rename)),
        "a name sharing the stored Ada's key is taken"
    );
    store_grace_behind_the_import_view();

    commit_import(&view, &mut visual);

    let rows = import_rows(&view, &mut visual);
    let RowState::Failed(reason) = &rows[0].state else {
        panic!("the first row fails: {:?}", rows[0]);
    };
    assert!(reason.contains("Grace Hopper"), "{reason}");
    assert!(reason.starts_with(char::is_uppercase), "{reason}");
    assert_eq!(rows[1].state, RowState::Imported);
    assert_eq!(
        stored_character_names(),
        [
            "ADA LOVELACE (2)",
            "Ada Lovelace",
            "Bob Builder",
            "Grace Hopper"
        ]
    );
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 2, 1 failed")
    );
}

#[gpui::test]
async fn a_macro_list_that_lands_while_the_drawer_is_open_leaves_the_highlight(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[(
        "greet.json",
        r#"{"kind": "macro", "name": "greet", "template": "Hello"}"#,
    )]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    let (release, holder) = hold_write_lock();
    click_unsettled(&mut visual, IMPORT_COMMIT_SELECTOR);
    press_unsettled(&mut visual, "escape");
    paste_into_composer(&mut visual, "/c");
    press_unsettled(&mut visual, "down");
    assert_eq!(highlighted_command(&view, &visual), Some("/clear"));

    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    settle_stored_work(&mut visual);

    assert_eq!(highlighted_command(&view, &visual), Some("/clear"));
    let before = stored_sessions().len();
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(stored_sessions().len(), before);
    assert_eq!(open_id(&view, &visual), None);
    paste_into_composer(&mut visual, "/macro ");
    assert_eq!(
        drawer_macros(&view, &visual).len(),
        1,
        "the list had changed"
    );
}

#[gpui::test]
async fn a_commit_that_ends_after_the_library_closed_is_a_toast_that_reopens_the_result(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("grace.json", DROPPED_CARD),
        (
            "dashed.json",
            r#"{"name": "ADA LOVELACE", "description": "d"}"#,
        ),
        (
            "greet.json",
            r#"{"kind": "macro", "name": "greet", "template": "Hello"}"#,
        ),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    assert_eq!(ready_count(&view, &visual), 3);
    store_grace_behind_the_import_view();
    // Another connection holds the write lock, so the commit waits on its first row.
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");

    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::ImportCommit)
    );
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_toast_text(&feedback, "Imported 2 of 3, 1 failed");
    assert_eq!(
        stored_character_names(),
        [
            "ADA LOVELACE (2)",
            "Ada Lovelace",
            "Bob Builder",
            "Grace Hopper"
        ]
    );
    settle_stored_work(&mut visual);
    paste_into_composer(&mut visual, "/macro ");
    assert_eq!(
        drawer_macros(&view, &visual),
        [("greet".to_owned(), "Hello".to_owned())]
    );
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    let states: Vec<RowState> = import_rows(&view, &mut visual)
        .into_iter()
        .map(|row| row.state)
        .collect();
    assert!(
        matches!(
            states.as_slice(),
            [RowState::Failed(_), RowState::Imported, RowState::Imported]
        ),
        "{states:?}"
    );
    assert!(rendered(&mut visual, IMPORT_VIEW_SELECTOR).is_some());
}

/// Commits the import that the Library shows and closes it, then lets `ask` open
/// something whose read is held until the commit has ended. That read found the cards as they
/// were before it: the cards come first in what it reads, and `config.toml`, which is held, later.
#[cfg(unix)]
fn import_behind_the_read_of(
    visual: &mut VisualTestContext,
    directory: &std::path::Path,
    ask: &'static str,
) {
    let config_path = adamantine_config::config_path();
    adamantine_config::save(&Config::default()).expect("the config is written");
    let write_lock = hold_write_lock();
    click_unsettled(visual, IMPORT_COMMIT_SELECTOR);
    press_unsettled(visual, "escape");
    let replacement = directory.join("config.toml.next");
    std::fs::copy(&config_path, &replacement).expect("the config is copied");
    let mut held_read = HeldFile::new(config_path.clone());

    click_unsettled(visual, ask);
    wait_until(visual, |_| held_read.has_reader());
    // Whatever reads the config from here on gets a file; the held read keeps the FIFO.
    std::fs::rename(&replacement, &config_path).expect("the config is back");
    let toasts = toast_count(visual);
    let (release, holder) = write_lock;
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    wait_until(visual, |visual| toast_count(visual) > toasts);

    held_read.release();
    settle_stored_work(visual);
}

#[cfg(unix)]
#[gpui::test]
async fn the_library_lists_what_an_import_stored_while_it_was_being_read(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);

    import_behind_the_read_of(&mut visual, data_dir.path(), LIBRARY_BUTTON_SELECTOR);

    assert_eq!(card_labels(&view, &visual).len(), 3);
}

#[cfg(unix)]
#[gpui::test]
async fn the_wizard_offers_what_an_import_stored_while_it_was_being_read(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    press_new_chat_button(&mut visual);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[
        ("grace.json", DROPPED_CARD),
        ("sampling.json", SAMPLING_FILE),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);

    import_behind_the_read_of(&mut visual, data_dir.path(), START_CHARACTER_SELECTOR);

    assert!(wizard_is_open(&view, &visual));
    click(&mut visual, leak(new_chat_card("Grace Hopper")));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, WIZARD_PRESET_SELECTOR);
    let imported = stored_database()
        .list_sampling_presets()
        .expect("the presets are read")
        .into_iter()
        .find(|preset| preset.name == "Fixture Creative")
        .expect("the preset is imported");
    let option = leak(new_chat_preset_selector(imported.id));
    assert!(rendered(&mut visual, option).is_some());
}

#[cfg(unix)]
#[gpui::test]
async fn a_library_read_during_an_import_leaves_the_wizard_under_it_the_new_card(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, startup_after(|_| {}));
    open_wizard(&view, &mut visual);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    click(&mut visual, WIZARD_IMPORT_SELECTOR);
    visual.simulate_path_prompt_response(|_| Some(paths));
    import_rows(&view, &mut visual);

    import_behind_the_read_of(&mut visual, data_dir.path(), WIZARD_CREATE_SELECTOR);

    assert!(!library_closed(&view, &visual));
    assert!(rendered(&mut visual, leak(new_chat_card("Grace Hopper"))).is_some());
}

#[gpui::test]
async fn a_toasts_details_leave_an_import_that_is_still_committing_in_place(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);
    let (_others, others) =
        files_to_import(&[("dana.json", r#"{"name": "Dana", "description": "d"}"#)]);
    drop_files(&mut visual, position, &others);
    import_rows(&view, &mut visual);
    let committing = import_view(&view, &visual).expect("the second Import view is open");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken again");
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::ImportCommit)
    );

    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);

    assert_eq!(import_view(&view, &visual), Some(committing.clone()));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_for_commit_end(&committing, &mut visual);
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );
}

#[cfg(unix)]
#[gpui::test]
async fn a_replace_aborted_after_the_library_closed_is_a_toast_whose_details_try_again(
    cx: &mut TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt;

    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("ada.json", DROPPED_ADA)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    // A backups directory that cannot be written makes the backup fail once it has read the
    // database, which waits on the write lock another connection holds until the Library is
    // closed.
    let backups = adamantine_config::data_dir().join("backups");
    std::fs::create_dir_all(&backups).expect("the backups directory is made");
    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o555))
        .expect("the backups directory is read-only");
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");

    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    assert_eq!(
        view.read_with(&visual, |view, _| view.data_operations().running()),
        Some(DataOperation::ImportCommit)
    );
    click(&mut visual, LIBRARY_CLOSE_SELECTOR);
    assert!(library_closed(&view, &visual));
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_toast_mentions(
        &feedback,
        &["The backup taken before replacing failed, so nothing was imported: "],
    );
    assert_eq!(stored_character_names(), ["Ada Lovelace", "Bob Builder"]);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    // Another import in the meantime takes nothing from the aborted one.
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    visual.simulate_resize(gpui::size(px(480.), px(360.)));
    visual.run_until_parked();
    let commit = bounds_of(&mut visual, IMPORT_COMMIT_SELECTOR);
    click(&mut visual, LIBRARY_CLOSE_SELECTOR);
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_eq!(bounds_of(&mut visual, IMPORT_COMMIT_SELECTOR), commit);
    let status = import_status(&view, &visual).expect("the abort is reported");
    assert!(
        status.starts_with("The backup taken before replacing failed, so nothing was imported: "),
        "{status}"
    );

    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o755))
        .expect("the backups directory is writable");
    // The toast lies over the Library, and over this button when its text is long enough.
    click(&mut visual, FEEDBACK_CLOSE_SELECTOR);
    wait_seconds(&visual, 1);
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    wait_until(&mut visual, |visual| {
        import_status(&view, visual).is_some_and(|now| now != status)
    });
}

#[gpui::test]
async fn an_import_dialog_that_fails_says_so_in_a_toast_and_a_cancelled_one_says_nothing(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, adamantine_gui::library::IMPORT_SELECTOR);
    visual.simulate_path_prompt_response(|_| None);
    settle_stored_work(&mut visual);
    assert_eq!(toast_count(&mut visual), 0);
    assert!(shown.borrow().is_empty(), "{:?}", shown.borrow());

    click(&mut visual, adamantine_gui::library::IMPORT_SELECTOR);
    fail_path_prompt(&mut visual);
    wait_until(&mut visual, |visual| toast_count(visual) == 1);
    assert_toast_text(&shown, "Could not open the file dialog");
}

#[gpui::test]
async fn an_import_is_chosen_and_committed_by_keyboard_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) =
        files_to_import(&[("ada.json", DROPPED_ADA), ("grace.json", DROPPED_CARD)]);

    // From the filter: Import….
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    visual.simulate_path_prompt_response(|_| Some(paths.clone()));
    settle_stored_work(&mut visual);
    assert_eq!(import_rows(&view, &mut visual)[0].name, "Ada Lovelace (2)");

    // The first file's kind, then its collision choice.
    keys(&mut visual, "tab tab");
    keys(&mut visual, "enter down enter");
    let rows = import_rows(&view, &mut visual);
    assert_eq!(rows[0].collision, Some(CollisionChoice::Skip));
    // The second file's kind, then "Import 1".
    keys(&mut visual, "tab tab");
    activate_focused(&mut visual);
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, _| view.data_operations().running().is_none())
            && import_status(&view, visual).as_deref() == Some("Imported 1 of 1")
    });

    assert_eq!(
        stored_character_names(),
        ["Ada Lovelace", "Bob Builder", "Grace Hopper"]
    );
}

/// The library start-up with a third chat of Ada's, so Replace has "Used by 3 sessions" to name.
fn library_startup_with_ada_in_three_chats() -> Startup {
    let (startup, _) = library_startup();
    let mut db = stored_database();
    sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: &character_id(ADA_NAME),
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .expect("a session is created");
    startup
}

const REPLACE_ADA_QUESTION: &str = "Replace the character card \"Ada Lovelace\" with the imported \
     one? Used by 3 sessions. Every field is overwritten, and a backup is taken before the import.";

/// Whether the open collision select of the `item`th item of the `file`th file offers Replace.
fn offers_replace(visual: &mut VisualTestContext, file: usize, item: usize) -> bool {
    click(visual, leak(collision_select_selector(file, item)));
    let offered = rendered(
        visual,
        leak(collision_option_selector(
            file,
            item,
            CollisionChoice::Replace,
        )),
    )
    .is_some();
    press(visual, "escape");
    offered
}

fn backup_point_count() -> usize {
    adamantine_app::backup_points::list_backup_points(&adamantine_config::data_dir(), None)
        .expect("the backup points are listed")
        .len()
}

#[gpui::test]
async fn replace_is_offered_against_a_stored_item_and_asks_naming_the_sessions_that_use_it(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = library_startup_with_ada_in_three_chats();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let grace_again = DROPPED_CARD.replace("Grace Hopper", "grace hopper");
    let (_files, paths) = files_to_import(&[
        ("ada.json", DROPPED_ADA),
        ("ada-again.json", DROPPED_LOWERCASE_ADA),
        ("grace.json", DROPPED_CARD),
        ("grace-again.json", &grace_again),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    assert!(
        offers_replace(&mut visual, 0, 0),
        "a stored item has the name"
    );
    assert!(
        !offers_replace(&mut visual, 3, 0),
        "only an earlier row has the name, so nothing stored would be replaced"
    );

    choose_replace(&mut visual, 0, 0);

    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Replace item",
            body: REPLACE_ADA_QUESTION.into(),
        })
    );
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        (rows[0].name.as_str(), rows[0].collision),
        ("Ada Lovelace (2)", Some(CollisionChoice::Rename)),
        "Cancel has the focus and keeps Rename"
    );

    choose_replace(&mut visual, 1, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(
        import_rows(&view, &mut visual)[1].collision,
        Some(CollisionChoice::Replace)
    );
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    let rows = import_rows(&view, &mut visual);
    let shown_rows: Vec<(&str, Option<CollisionChoice>, &RowState)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.collision, &row.state))
        .collect();
    assert_eq!(
        shown_rows[..2],
        [
            (
                "Ada Lovelace",
                Some(CollisionChoice::Replace),
                &RowState::Ready
            ),
            (
                "ada lovelace (2)",
                Some(CollisionChoice::Rename),
                &RowState::Ready
            ),
        ]
    );
    assert!(
        !offers_replace(&mut visual, 1, 0),
        "the first row replaces Ada, so the second cannot"
    );
    assert_eq!(ready_count(&view, &visual), 4);

    pick(
        &mut visual,
        leak(collision_select_selector(0, 0)),
        collision_option_selector(0, 0, CollisionChoice::Rename),
    );
    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        (rows[1].name.as_str(), rows[1].collision),
        ("ada lovelace (3)", Some(CollisionChoice::Rename)),
        "a Replace that stopped applying never comes back unconfirmed"
    );
}

fn startup_with_a_persona_named_like_the_built_in_system_prompt() -> Startup {
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_persona(&db, "Assistant", "A helper.");
    drop(db);
    launch::acquire(&Target::explicit(&dir))
}

#[gpui::test]
async fn a_replace_confirmed_after_the_kind_changed_leaves_the_new_item_as_it_was(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(
        cx,
        startup_with_a_persona_named_like_the_built_in_system_prompt(),
    );
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("Assistant.txt", "Be helpful.")]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    pick(
        &mut visual,
        leak(kind_select_selector(0)),
        kind_option_selector(0, PERSONA),
    );
    import_rows(&view, &mut visual);
    click(&mut visual, leak(collision_select_selector(0, 0)));
    // The question about the persona is still being read when the kind changes.
    click_without_running_tasks(
        &mut visual,
        leak(collision_option_selector(0, 0, CollisionChoice::Replace)),
    );
    click_without_running_tasks(&mut visual, leak(kind_select_selector(0)));
    click_without_running_tasks(&mut visual, leak(kind_option_selector(0, SYSTEM_PROMPT)));
    wait_until(&mut visual, |visual| {
        rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    import_rows(&view, &mut visual);

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        (rows[0].kind, rows[0].collision),
        (Some(SYSTEM_PROMPT), Some(CollisionChoice::Rename)),
        "the question was about the persona"
    );
}

#[gpui::test]
async fn a_confirmed_replace_backs_up_then_overwrites_the_stored_item_in_place(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ada_session) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("ada.json", DROPPED_ADA)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    let points_before = backup_point_count();

    commit_import(&view, &mut visual);

    let rows = import_rows(&view, &mut visual);
    assert_eq!(rows[0].state, RowState::Imported);
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );
    assert_eq!(backup_point_count(), points_before + 1);
    assert_eq!(stored_character_names(), ["Ada Lovelace", "Bob Builder"]);
    let ada = stored_database()
        .load_character(&character_id(ADA_NAME))
        .expect("Ada keeps her key");
    assert_eq!(ada.description, "Another Ada.");
    assert_eq!(stored_roles(&ada_session).0.as_deref(), Some(ADA_NAME));
}

/// A plaintext start-up whose one session is Ada's with the persona Charles.
fn startup_with_ada_and_charles() -> Startup {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ANNOTATED_ADA_CARD);
    import_persona(&db, "Charles", "An inventor of engines.");
    sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: &character_id(ADA_NAME),
            persona: Some(&persona_id(CHARLES_NAME)),
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .expect("a session is created");
    drop(db);
    launch::acquire(&Target::explicit(&dir))
}

#[gpui::test]
async fn replacing_the_open_chats_persona_recounts_its_prompt(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = probed_server(&runtime, PROBED_CONTEXT_SIZE, 10);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting_configured(
        cx,
        Config::default(),
        &mock_backend_url(&server),
        startup_with_ada_and_charles(),
    );
    allow_library_reads(&visual);
    wait_for_strip_reading(&view, &mut visual, "10 / 8,192 tokens");
    type_message(&mut visual, "Hello.");
    wait_for_strip_reading(&view, &mut visual, "10 / 8,192 tokens");
    let (_files, paths) = files_to_import(&[("Charles.txt", "A zebra and a zebra.")]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    pick(
        &mut visual,
        leak(kind_select_selector(0)),
        kind_option_selector(0, PERSONA),
    );
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    commit_import(&view, &mut visual);

    wait_for_strip_reading(&view, &mut visual, "12 / 8,192 tokens");
}

#[gpui::test]
async fn a_failed_backup_before_a_replace_stores_nothing_says_why_and_can_be_retried(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) =
        files_to_import(&[("ada.json", DROPPED_ADA), ("grace.json", DROPPED_CARD)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    // A file where the backups directory belongs makes the backup fail.
    std::fs::write(adamantine_config::data_dir().join("backups"), "").expect("the file is written");

    commit_import(&view, &mut visual);

    let status = import_status(&view, &visual).expect("the abort is reported");
    assert!(
        status.starts_with("The backup taken before replacing failed, so nothing was imported: "),
        "{status}"
    );
    let states: Vec<RowState> = import_rows(&view, &mut visual)
        .into_iter()
        .map(|row| row.state)
        .collect();
    assert_eq!(states, [RowState::Ready, RowState::Ready]);
    assert_eq!(stored_character_names(), ["Ada Lovelace", "Bob Builder"]);
    assert_eq!(
        stored_database()
            .load_character(&character_id(ADA_NAME))
            .expect("Ada is stored")
            .description,
        "The model-facing definition."
    );

    std::fs::remove_file(adamantine_config::data_dir().join("backups"))
        .expect("the file is removed");
    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 2 of 2"),
        "the same rows are tried again"
    );
    assert_eq!(
        stored_character_names(),
        ["Ada Lovelace", "Bob Builder", "Grace Hopper"]
    );
    assert_eq!(
        stored_database()
            .load_character(&character_id(ADA_NAME))
            .expect("Ada is stored")
            .description,
        "Another Ada."
    );
}

const OCEAN_THEME: &str =
    r##"{"name": "Ocean", "mode": "dark", "colors": {"background": "#102030"}}"##;
const PAPER_THEME: &str =
    r##"{"name": "Paper", "mode": "light", "colors": {"primary.background": "#aa5500"}}"##;

/// A theme set file holding `themes`, each a theme object's JSON.
fn theme_set(themes: &[&str]) -> String {
    format!(
        r#"{{"name": "Shared themes", "author": "Someone", "themes": [{}]}}"#,
        themes.join(", ")
    )
}

fn theme_value(theme: &str) -> serde_json::Value {
    serde_json::from_str(theme).expect("the test theme is JSON")
}

/// Each `.json` file of the themes folder, by file name, with the theme objects its `themes`
/// array holds.
fn theme_files() -> Vec<(String, Vec<serde_json::Value>)> {
    let folder = adamantine_config::data_dir().join("themes");
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };
    let mut files: Vec<(String, Vec<serde_json::Value>)> = entries
        .map(|entry| entry.expect("the themes folder is listed").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .map(|path| {
            let set: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).expect("the theme file is readable"))
                    .expect("the theme file is JSON");
            let themes = set["themes"]
                .as_array()
                .expect("the theme file is a theme set")
                .clone();
            let name = path
                .file_name()
                .expect("the file has a name")
                .to_string_lossy()
                .into_owned();
            (name, themes)
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

#[gpui::test]
async fn a_two_theme_set_shows_a_row_per_theme_and_commits_each_as_its_own_file(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let set = theme_set(&[OCEAN_THEME, PAPER_THEME]);
    let (_files, paths) = files_to_import(&[("shared.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);

    let rows = import_rows(&view, &mut visual);
    assert_eq!(
        row_summaries(&rows),
        [
            (Some(ImportKind::Theme), "Ocean", "Dark", &RowState::Ready),
            (Some(ImportKind::Theme), "Paper", "Light", &RowState::Ready),
        ]
    );

    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 2 of 2")
    );
    assert_eq!(
        theme_files(),
        [
            ("ocean.json".to_owned(), vec![theme_value(OCEAN_THEME)]),
            ("paper.json".to_owned(), vec![theme_value(PAPER_THEME)]),
        ],
        "each theme is its own single-theme file, named after the theme"
    );
    click(&mut visual, LIBRARY_CLOSE_SELECTOR);
    open_settings_at(&mut visual, Section::Appearance);
    let listed = settings_modal(&view, &visual)
        .read_with(&visual, |settings, _| settings.theme_names().to_vec());
    assert_eq!(listed, ["Ocean", "Paper"]);
}

#[gpui::test]
async fn a_theme_set_is_detected_ahead_of_the_character_card_detector(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let set =
        format!(r#"{{"name": "Ocean", "description": "A card field", "themes": [{OCEAN_THEME}]}}"#);
    let (_files, paths) = files_to_import(&[("ocean.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);

    let rows = import_rows(&view, &mut visual);

    assert_eq!(
        row_summaries(&rows),
        [(Some(ImportKind::Theme), "Ocean", "Dark", &RowState::Ready)],
        "a theme set with a Character card field is still a theme set"
    );
}

/// Writes `theme`, a theme object's JSON, to the themes folder as `file`, a theme set of its own.
fn write_theme_file(file: &str, theme: &str) {
    let folder = adamantine_config::data_dir().join("themes");
    std::fs::create_dir_all(&folder).expect("the themes folder is created");
    std::fs::write(folder.join(file), theme_set(&[theme])).expect("the theme file is written");
}

#[gpui::test]
async fn a_theme_named_after_a_built_in_is_renamed_or_skipped_but_never_replaces_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let set = theme_set(&[
        r##"{"name": "light", "mode": "light", "colors": {"background": "#fafafa"}}"##,
        r##"{"name": "DARK", "mode": "dark"}"##,
    ]);
    let (_files, paths) = files_to_import(&[("built-ins.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);

    let rows = import_rows(&view, &mut visual);
    let shown: Vec<(&str, Option<CollisionChoice>)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.collision))
        .collect();
    assert_eq!(
        shown,
        [
            ("light (2)", Some(CollisionChoice::Rename)),
            ("DARK (2)", Some(CollisionChoice::Rename)),
        ]
    );
    assert!(
        !offers_replace(&mut visual, 0, 0),
        "a built-in theme is read-only"
    );
    pick(
        &mut visual,
        leak(collision_select_selector(0, 1)),
        collision_option_selector(0, 1, CollisionChoice::Skip),
    );

    commit_import(&view, &mut visual);

    let states: Vec<RowState> = import_rows(&view, &mut visual)
        .into_iter()
        .map(|row| row.state)
        .collect();
    assert_eq!(states, [RowState::Imported, RowState::Skipped]);
    let [(file, themes)] = &theme_files()[..] else {
        panic!("one theme file is written: {:?}", theme_files());
    };
    assert_eq!(file, "light-2.json");
    assert_eq!(themes[0]["name"], "light (2)");
}

#[gpui::test]
async fn rename_stores_a_taken_theme_name_with_a_suffix_and_skip_writes_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    write_theme_file("my-ocean.json", OCEAN_THEME);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let set = theme_set(&[
        r##"{"name": "Ocean", "mode": "dark", "colors": {"background": "#203040"}}"##,
        r##"{"name": "OCEAN", "mode": "dark", "colors": {"background": "#304050"}}"##,
    ]);
    let (_files, paths) = files_to_import(&[("oceans.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    assert!(
        offers_replace(&mut visual, 0, 0),
        "a custom theme has the name"
    );
    pick(
        &mut visual,
        leak(collision_select_selector(0, 1)),
        collision_option_selector(0, 1, CollisionChoice::Skip),
    );

    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );
    assert_eq!(
        theme_files(),
        [
            ("my-ocean.json".to_owned(), vec![theme_value(OCEAN_THEME)]),
            (
                "ocean-2.json".to_owned(),
                vec![theme_value(
                    r##"{"name": "Ocean (2)", "mode": "dark", "colors": {"background": "#203040"}}"##
                )]
            ),
        ]
    );
}

const REPLACE_OCEAN_QUESTION: &str = "Replace the theme \"Ocean\" with the imported one? Every \
     colour and setting it has is overwritten, and backups do not cover themes.";

#[gpui::test]
async fn replace_overwrites_a_custom_themes_file_keeping_its_name_and_shows_it_at_once_when_applied(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    write_theme_file("my-ocean.json", OCEAN_THEME);
    let mut config = Config::default();
    config.appearance.theme = custom("Ocean");
    adamantine_config::save(&config).expect("config.toml is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    allow_library_reads(&visual);
    assert_eq!(active_background(&mut visual), gpui::rgb(0x102030).into());
    let deeper = r##"{"name": "ocean", "mode": "dark", "colors": {"background": "#405060"}}"##;
    let set = theme_set(&[deeper]);
    let (_files, paths) = files_to_import(&[("deeper.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    let points_before = backup_point_count();

    choose_replace(&mut visual, 0, 0);
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Replace item",
            body: REPLACE_OCEAN_QUESTION.into(),
        })
    );
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(
        import_rows(&view, &mut visual)[0].collision,
        Some(CollisionChoice::Replace)
    );
    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );
    assert_eq!(
        theme_files(),
        [(
            "my-ocean.json".to_owned(),
            vec![theme_value(
                r##"{"name": "Ocean", "mode": "dark", "colors": {"background": "#405060"}}"##
            )]
        )],
        "the stored file is overwritten and keeps the stored name"
    );
    assert_eq!(
        active_background(&mut visual),
        gpui::rgb(0x405060).into(),
        "the applied theme shows its new colours at once"
    );
    assert_eq!(
        backup_point_count(),
        points_before,
        "backups do not cover themes"
    );
    let appearance = adamantine_config::load()
        .expect("config.toml is readable")
        .appearance;
    assert_eq!(
        appearance.theme,
        custom("Ocean"),
        "the config still names the theme"
    );
}

fn active_background(visual: &mut VisualTestContext) -> gpui::Hsla {
    visual.update(|_, cx| gpui_component::Theme::global(cx).colors.background)
}

#[gpui::test]
async fn a_theme_row_that_fails_validation_shows_why_and_is_not_written(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let set = theme_set(&[
        OCEAN_THEME,
        r#"{"name": "Murky", "mode": "dark", "colors": {"background": "not-a-colour"}}"#,
        r#"{"name": "Odd", "mode": "sepia"}"#,
    ]);
    let (_files, paths) = files_to_import(&[("mixed.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);

    let rows = import_rows(&view, &mut visual);
    let shown: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.name.as_str(), row.preview.as_str()))
        .collect();
    assert_eq!(shown, [("Ocean", "Dark"), ("Murky", "Dark"), ("Odd", "")]);
    assert_eq!(rows[0].state, RowState::Ready);
    let reason = |row: &ImportRow| match &row.state {
        RowState::Unreadable(reason) => reason.clone(),
        state => panic!("{} is not refused: {state:?}", row.name),
    };
    let murky = reason(&rows[1]);
    assert!(
        murky.contains(r#"`background` is "not-a-colour""#),
        "the reason names the key and value: {murky}"
    );
    let odd = reason(&rows[2]);
    assert!(
        odd.contains(r#"`mode` "sepia""#),
        "the reason names the key and value: {odd}"
    );
    assert_eq!(ready_count(&view, &visual), 1);

    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 3, 2 failed")
    );
    assert_eq!(
        theme_files(),
        [("ocean.json".to_owned(), vec![theme_value(OCEAN_THEME)])]
    );
}

#[gpui::test]
async fn an_unnamed_theme_is_refused_on_its_own_row_and_its_siblings_still_import(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let set = theme_set(&[
        r#"{"name": 5, "mode": "dark"}"#,
        OCEAN_THEME,
        r#"{"mode": "light"}"#,
    ]);
    let (_files, paths) = files_to_import(&[("unnamed.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);

    let rows = import_rows(&view, &mut visual);
    let reason = |row: &ImportRow| match &row.state {
        RowState::Unreadable(reason) => reason.clone(),
        state => panic!("{:?} is not refused: {state:?}", row.name),
    };
    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("2 will not be imported"),
        "it counts the themes, not their one file"
    );
    let numbered = reason(&rows[0]);
    assert!(
        numbered.contains("`name` 5"),
        "the reason names the key and value: {numbered}"
    );
    assert_eq!(
        (rows[0].name.as_str(), rows[2].name.as_str()),
        ("unnamed.json", "unnamed.json"),
        "a theme without a name is titled by its file"
    );
    assert_eq!(
        (rows[1].name.as_str(), &rows[1].state),
        ("Ocean", &RowState::Ready)
    );
    let missing = reason(&rows[2]);
    assert!(
        missing.contains("`name` nothing"),
        "the reason names the key and its absence: {missing}"
    );
    assert_eq!(ready_count(&view, &visual), 1);

    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 3, 2 failed")
    );
    assert_eq!(
        theme_files(),
        [("ocean.json".to_owned(), vec![theme_value(OCEAN_THEME)])]
    );
}

#[gpui::test]
async fn a_new_theme_whose_file_name_is_in_use_takes_the_next_free_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let deep = r##"{"name": "Deep", "mode": "dark", "colors": {"background": "#000010"}}"##;
    write_theme_file("ocean.json", deep);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let set = theme_set(&[OCEAN_THEME]);
    let (_files, paths) = files_to_import(&[("ocean.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    assert_eq!(import_rows(&view, &mut visual)[0].collision, None);

    commit_import(&view, &mut visual);

    assert_eq!(
        theme_files(),
        [
            ("ocean-2.json".to_owned(), vec![theme_value(OCEAN_THEME)]),
            ("ocean.json".to_owned(), vec![theme_value(deep)]),
        ],
        "the file of another theme is never taken"
    );
}

#[gpui::test]
async fn an_entry_of_a_set_that_is_not_an_object_is_refused_on_its_own_row_naming_its_index(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let set = theme_set(&[OCEAN_THEME, "7", PAPER_THEME]);
    let (_files, paths) = files_to_import(&[("entries.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);

    let rows = import_rows(&view, &mut visual);
    let shown: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(shown, ["Ocean", "entries.json", "Paper"]);
    assert_eq!(
        (&rows[0].state, &rows[2].state),
        (&RowState::Ready, &RowState::Ready)
    );
    let RowState::Unreadable(reason) = &rows[1].state else {
        panic!(
            "the entry that is not an object is not refused: {:?}",
            rows[1]
        );
    };
    assert!(
        reason.contains("`themes[1]`") && reason.contains(" 7,"),
        "the reason names the entry and its value: {reason}"
    );

    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 2 of 3, 1 failed")
    );
    assert_eq!(
        theme_files(),
        [
            ("ocean.json".to_owned(), vec![theme_value(OCEAN_THEME)]),
            ("paper.json".to_owned(), vec![theme_value(PAPER_THEME)]),
        ]
    );
}

#[gpui::test]
async fn replace_against_a_name_two_files_hold_is_refused_on_its_row_and_writes_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    write_theme_file("a-ocean.json", OCEAN_THEME);
    write_theme_file(
        "b-ocean.json",
        r##"{"name": "ocean", "mode": "dark", "colors": {"background": "#000001"}}"##,
    );
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let stored = theme_files();
    let deeper = r##"{"name": "Ocean", "mode": "dark", "colors": {"background": "#405060"}}"##;
    let set = theme_set(&[deeper]);
    let (_files, paths) = files_to_import(&[("deeper.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    commit_import(&view, &mut visual);

    let rows = import_rows(&view, &mut visual);
    let RowState::Failed(reason) = &rows[0].state else {
        panic!("the replace is not refused: {:?}", rows[0]);
    };
    assert!(
        reason.contains("more than one file")
            && reason.contains("a-ocean.json")
            && reason.contains("b-ocean.json"),
        "the reason names the files that hold the name: {reason}"
    );
    assert_eq!(theme_files(), stored, "nothing is written");
}

#[gpui::test]
async fn an_unreadable_themes_folder_does_not_block_importing_other_kinds(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    // A file where the folder belongs cannot be listed.
    std::fs::write(adamantine_config::data_dir().join("themes"), "not a folder")
        .expect("the file is written");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("lore.json", DROPPED_BOOK)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);

    let rows = import_rows(&view, &mut visual);
    assert_eq!(row_summaries(&rows)[0].0, Some(WORLD_BOOK), "{rows:?}");
    assert_eq!(import_status(&view, &visual), None);

    commit_import(&view, &mut visual);

    assert_eq!(
        import_status(&view, &visual).as_deref(),
        Some("Imported 1 of 1")
    );
}

#[gpui::test]
async fn an_unreadable_themes_folder_holds_back_a_batch_with_a_theme_and_says_why(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    std::fs::write(adamantine_config::data_dir().join("themes"), "not a folder")
        .expect("the file is written");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let set = theme_set(&[OCEAN_THEME]);
    let (_files, paths) = files_to_import(&[("lore.json", DROPPED_BOOK), ("ocean.json", &set)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);

    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    settle_stored_work(&mut visual);

    let status = import_status(&view, &visual).expect("a status says why");
    assert!(
        status.contains("themes folder"),
        "the status names the themes folder: {status}"
    );
    assert!(
        import_rows(&view, &mut visual)
            .iter()
            .all(|row| row.state == RowState::Ready),
        "nothing is stored"
    );
}

const MASTER_EXPORT: &str = include_str!("../../../cli/tests/fixtures/preset-master-export.json");
const INSTRUCT_FILE: &str = include_str!("../../../cli/tests/fixtures/preset-instruct.json");

#[gpui::test]
async fn a_dropped_master_export_shows_a_row_per_preset_and_stores_each_one(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("master.json", MASTER_EXPORT)]);
    let position = somewhere_in_the_window(&mut visual);

    drop_files(&mut visual, position, &paths);
    let rows = import_rows(&view, &mut visual);

    assert!(
        rendered(&mut visual, leak(kind_select_selector(0))).is_none(),
        "no one kind can be forced on a master export"
    );
    assert_eq!(
        row_summaries(&rows),
        [
            (
                Some(INSTRUCT),
                "Master ChatML",
                "1 stop sequence",
                &RowState::Ready
            ),
            (
                Some(CONTEXT),
                "Master Story",
                "2 variables",
                &RowState::Ready
            ),
            (
                Some(SYSTEM_PROMPT),
                "Master Prompt",
                "28 characters",
                &RowState::Ready
            ),
            (
                Some(REASONING),
                "Master Think",
                "<think>\u{2026}</think>",
                &RowState::Ready
            ),
        ]
    );
    commit_import(&view, &mut visual);
    let db = stored_database();
    let has = |names: Vec<String>, name: &str| names.iter().any(|stored| stored == name);
    assert!(has(
        db.list_presets::<InstructPreset>()
            .unwrap()
            .into_iter()
            .map(|row| row.preset.name)
            .collect(),
        "Master ChatML"
    ));
    assert!(has(
        db.list_presets::<ContextPreset>()
            .unwrap()
            .into_iter()
            .map(|row| row.preset.name)
            .collect(),
        "Master Story"
    ));
    assert!(has(
        db.list_presets::<ReasoningPreset>()
            .unwrap()
            .into_iter()
            .map(|row| row.preset.name)
            .collect(),
        "Master Think"
    ));
    let prompt = db
        .list_system_prompts()
        .unwrap()
        .into_iter()
        .find(|prompt| prompt.name == "Master Prompt")
        .expect("the system prompt is stored");
    assert_eq!(prompt.content, "You are a careful assistant.");
}

#[gpui::test]
async fn replacing_a_stored_preset_with_a_dropped_file_keeps_its_identity(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let stored = InstructPreset {
        name: "fixture chatml".to_owned(),
        input_sequence: "OLD:".to_owned(),
        ..InstructPreset::default()
    };
    let id = preset_store::create(&stored_database(), &stored).unwrap();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    let (_files, paths) = files_to_import(&[("chatml.json", INSTRUCT_FILE)]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    assert!(offers_replace(&mut visual, 0, 0));

    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    commit_import(&view, &mut visual);

    let rows = stored_database().list_presets::<InstructPreset>().unwrap();
    let replaced = rows
        .iter()
        .find(|row| row.id == id)
        .expect("the stored preset keeps its identity");
    assert_eq!(replaced.preset.name, "Fixture ChatML");
    assert_eq!(replaced.preset.input_sequence, "<|im_start|>user\n");
    assert_eq!(
        rows.iter()
            .filter(|row| row.preset.name.eq_ignore_ascii_case("fixture chatml"))
            .count(),
        1
    );
}

#[gpui::test]
async fn the_open_chat_uses_the_presets_and_prompts_of_an_import_that_ends_after_the_library_closed(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &mock_backend_url(&server), &[]);
    let (_files, paths) = files_to_import(&[
        ("master.json", MASTER_EXPORT),
        ("sampling.json", SAMPLING_FILE),
    ]);
    let position = somewhere_in_the_window(&mut visual);
    drop_files(&mut visual, position, &paths);
    import_rows(&view, &mut visual);
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");
    let import = import_view(&view, &visual).expect("the Import view is open");
    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    settle_stored_work(&mut visual);

    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");
    wait_for_commit_end(&import, &mut visual);

    let db = stored_database();
    let sampling = db
        .list_sampling_presets()
        .expect("the sampling presets are listed")
        .into_iter()
        .find(|stored| stored.name == "Fixture Creative")
        .expect("the sampling preset is stored");
    let prompt = db
        .list_system_prompts()
        .expect("the system prompts are listed")
        .into_iter()
        .find(|prompt| prompt.name == "Master Prompt")
        .expect("the system prompt is stored");
    let instruct = db
        .list_presets::<InstructPreset>()
        .expect("the instruct presets are listed")
        .into_iter()
        .find(|stored| stored.preset.name == "Master ChatML")
        .expect("the instruct preset is stored");
    let offered = [
        (SAMPLING_CHIP_SELECTOR, sampling_option(sampling.id)),
        (
            PROMPT_CHIP_SELECTOR,
            leak(prompt_option_selector(prompt.id)),
        ),
    ]
    .map(|(chip, option)| {
        click(&mut visual, chip);
        let offered = rendered(&mut visual, option).is_some();
        keys(&mut visual, "escape");
        offered
    });
    adamantine_config::save(&Config {
        instruct_preset: Some(instruct.id.to_string()),
        ..saved_config()
    })
    .expect("config is saved");
    send_message(&view, &mut visual, "hello");

    let asked = completion_prompts(&runtime, &server).remove(0);
    assert_eq!(
        (offered, asked.contains("<|im_start|>")),
        ([true, true], true),
        "the Sampling preset chip, the Prompt chip, the next turn: {asked}"
    );
}

#[gpui::test]
async fn only_an_import_that_stored_a_preset_builds_the_chat_from_the_presets_again(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let config = Config {
        instruct_preset: Some("Nowhere".to_owned()),
        ..Config::default()
    };
    adamantine_config::save(&config).expect("config is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    allow_library_reads(&visual);

    for (name, contents, times) in [
        ("grace.json", DROPPED_CARD, 0),
        ("i.json", INSTRUCT_FILE, 1),
    ] {
        let (_files, paths) = files_to_import(&[(name, contents)]);
        let position = somewhere_in_the_window(&mut visual);
        drop_files(&mut visual, position, &paths);
        import_rows(&view, &mut visual);
        // The choice in config.toml is reported each time the presets are taken into use.
        let (logged, _guard) = capture_log_messages();
        commit_import(&view, &mut visual);
        let logged = logged.lock().expect("the log is read");
        let taken = logged
            .iter()
            .filter(|message| message.contains("app_view.preset_choice_unresolved"))
            .count();
        assert_eq!(taken, times, "{name}: {logged:?}");
        drop(logged);
        keys(&mut visual, "escape");
        keys(&mut visual, "escape");
    }
}

#[gpui::test]
async fn import_on_a_preset_list_detects_the_kind_and_expands_a_master_export(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::ContextPreset)));
    let (_files, paths) = files_to_import(&[
        ("master.json", MASTER_EXPORT),
        ("chatml.json", INSTRUCT_FILE),
    ]);

    import_through_the_dialog(&mut visual, &paths);
    let rows = import_rows(&view, &mut visual);

    let kinds: Vec<Option<ImportKind>> = rows.iter().map(|row| row.kind).collect();
    assert_eq!(
        kinds,
        [
            Some(INSTRUCT),
            Some(CONTEXT),
            Some(SYSTEM_PROMPT),
            Some(REASONING),
            Some(INSTRUCT),
        ],
        "a Context list takes every kind"
    );
    commit_import(&view, &mut visual);
    let names: Vec<String> = stored_database()
        .list_presets::<InstructPreset>()
        .unwrap()
        .into_iter()
        .map(|row| row.preset.name)
        .collect();
    assert!(names.contains(&"Master ChatML".to_owned()), "{names:?}");
    assert!(names.contains(&"Fixture ChatML".to_owned()), "{names:?}");
}

const CONTEXT_FILE: &str = include_str!("../../../cli/tests/fixtures/preset-context.json");
const REASONING_FILE: &str = include_str!("../../../cli/tests/fixtures/preset-reasoning.json");
const SAMPLING_FILE: &str = include_str!("../../../cli/tests/fixtures/preset-sampling.json");

#[gpui::test]
async fn an_import_lists_the_new_item_in_the_open_library_list_of_each_preset_and_prompt_kind(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let cases = [
        (Kind::SystemPrompt, "Muse.txt", "Be poetic.", "Muse"),
        (
            Kind::InstructPreset,
            "instruct.json",
            INSTRUCT_FILE,
            "Fixture ChatML",
        ),
        (
            Kind::ContextPreset,
            "context.json",
            CONTEXT_FILE,
            "Fixture Story",
        ),
        (
            Kind::ReasoningPreset,
            "reasoning.json",
            REASONING_FILE,
            "Fixture Think",
        ),
    ];

    for (kind, file, contents, name) in cases {
        let (_files, paths) = files_to_import(&[(file, contents)]);
        click(&mut visual, leak(rail_selector(kind)));
        import_through_the_dialog(&mut visual, &paths);
        import_rows(&view, &mut visual);
        commit_import(&view, &mut visual);
        click(&mut visual, IMPORT_BACK_SELECTOR);

        let library = library(&view, &visual);
        match kind {
            Kind::SystemPrompt => {
                let stored = stored_database()
                    .list_system_prompts()
                    .expect("the prompts are read")
                    .into_iter()
                    .find(|prompt| prompt.name == name)
                    .expect("the prompt is stored");
                let row = leak(format!("library-system-prompt-{}", stored.id));
                wait_until(&mut visual, |visual| rendered(visual, row).is_some());
            }
            _ => wait_until(&mut visual, |visual| {
                library.read_with(visual, |library, cx| {
                    library.row_labels(cx).iter().any(|row| row.contains(name))
                })
            }),
        }
    }
}

#[gpui::test]
async fn an_imported_sampling_preset_is_listed_without_reopening_the_library(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let (_files, paths) = files_to_import(&[("sampling.json", SAMPLING_FILE)]);
    click(&mut visual, leak(rail_selector(Kind::InstructPreset)));

    import_through_the_dialog(&mut visual, &paths);
    import_rows(&view, &mut visual);
    commit_import(&view, &mut visual);
    click(&mut visual, IMPORT_BACK_SELECTOR);
    click(&mut visual, leak(rail_selector(Kind::SamplingPreset)));

    let library = library(&view, &visual);
    wait_until(&mut visual, |visual| {
        library.read_with(visual, |library, cx| {
            library
                .row_labels(cx)
                .iter()
                .any(|name| name == "Fixture Creative")
        })
    });
}
