//! The Library: browsing, details, layout and pictures.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::sessions_store::{self, NewChat};
use adamantine_core::config::{Config, ThemeChoice};
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::regex_rules::Target as RuleTarget;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::session::Session;
use adamantine_core::system_prompt::{ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID};
use adamantine_core::worldinfo::WorldBook;
use adamantine_gui::app_view::{
    AppView, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REVEAL_SELECTOR, FeedbackText,
    observe_path_reveals,
};
use adamantine_gui::composer_chips::{PROMPT_CHIP_SELECTOR, PROMPT_EDIT_CHARACTER_SELECTOR};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, UNSAVED_SAVE_SELECTOR};
use adamantine_gui::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::editing::{BREADCRUMB_SELECTOR, EDITOR_BACK_SELECTOR};
use adamantine_gui::library::editor::{
    EDITOR_CANCEL_SELECTOR, EDITOR_NAME_ERROR_SELECTOR, EDITOR_NAME_SELECTOR,
};
use adamantine_gui::library::macro_editor::MacroEditor;
use adamantine_gui::library::system_prompt_editor::SystemPromptEditorStart;
use adamantine_gui::library::{
    BACK_SELECTOR as LIBRARY_BACK_SELECTOR,
    CHANGE_PICTURE_SELECTOR as LIBRARY_CHANGE_PICTURE_SELECTOR,
    CLOSE_SELECTOR as LIBRARY_CLOSE_SELECTOR, DETAIL_SELECTOR as LIBRARY_DETAIL_SELECTOR,
    EMPTY_SELECTOR as LIBRARY_EMPTY_SELECTOR, FILTER_SELECTOR as LIBRARY_FILTER_SELECTOR,
    FIRST_MESSAGE_SELECTOR as LIBRARY_FIRST_MESSAGE_SELECTOR,
    IMPORT_SELECTOR as LIBRARY_IMPORT_SELECTOR, Kind, LIBRARY_SELECTOR,
    NEW_SELECTOR as LIBRARY_NEW_SELECTOR, PICTURE_ERROR_SELECTOR as LIBRARY_PICTURE_ERROR_SELECTOR,
    object_selector, rail_count_selector, rail_selector,
};
use adamantine_gui::portrait::PortraitId;
use adamantine_gui::sidebar::LIBRARY_BUTTON_SELECTOR;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{
    Bounds, Entity, Focusable as _, Image, Modifiers, Pixels, ScaledPixels, ScrollDelta,
    ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use gpui_component::Theme;
use uuid::Uuid;

use crate::composer_chips::GRACE_CARD;
use crate::support::*;

fn many_characters_startup(count: usize) -> Startup {
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    for index in 0..count {
        let card = adamantine_core::character::CharacterCard {
            name: format!("Card {index:03}"),
            ..Default::default()
        };
        db.insert_character(&card).expect("the card is stored");
    }
    drop(db);
    launch::acquire(&Target::explicit(&dir))
}

pub(crate) fn card_portrait(kind: Kind, name: &str) -> PortraitId {
    match kind {
        Kind::Character => PortraitId::Character(character_id(name)),
        Kind::Persona => PortraitId::Persona(persona_id(name)),
        other => panic!("{other:?} cards have no pictures"),
    }
}

fn character_card(name: &str) -> &'static str {
    leak(library_card(Kind::Character, name))
}

/// The name of the character or persona whose card is selected.
fn selected_card(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    let selected =
        library(view, visual).read_with(visual, |library, _| library.selected_portrait().cloned());
    let db = stored_database();
    selected.map(|portrait| match portrait {
        PortraitId::Character(id) => db.load_character_name(&id).expect("the name is read"),
        PortraitId::Persona(id) => db.load_persona(&id).expect("the persona is read").name,
    })
}

fn library_has_focus(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let library = library(view, visual);
    visual.update(|window, cx| {
        library
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    })
}

#[gpui::test]
async fn library_opens_on_its_filter_traps_tab_and_returns_focus_on_escape(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());

    type_text(&mut visual, "bob");
    assert_eq!(
        card_labels(&view, &visual),
        ["Bob Builder, Used by no sessions"]
    );

    press_enter(&mut visual);
    visual.run_until_parked();
    assert!(
        dialog_open(&mut visual),
        "Enter in the filter keeps the Library open"
    );

    for key in ["tab", "shift-tab"] {
        for press in 0..8 {
            keys(&mut visual, key);
            assert!(
                library_has_focus(&view, &mut visual),
                "{key} number {press} left the Library"
            );
        }
    }

    keys(&mut visual, "escape escape");
    assert!(
        !dialog_open(&mut visual),
        "the first one empties the filter"
    );
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    let composer = view.read_with(&visual, |view, cx| view.chat().read(cx).composer_focus(cx));
    assert!(visual.update(|window, _| composer.is_focused(window)));
}

#[gpui::test]
async fn the_first_frame_of_the_library_lists_everything(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    settle_stored_work(&mut visual);

    click_without_running_tasks(&mut visual, LIBRARY_BUTTON_SELECTOR);
    step_until_dialog(&mut visual);

    let labels = rail_labels(&view, &visual);
    assert!(
        labels.iter().all(|label| label.contains(", ")),
        "every kind is counted: {labels:?}"
    );
}

#[gpui::test]
async fn a_kind_that_cannot_be_read_hides_only_itself(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    stored_database()
        .execute_batch("UPDATE system_prompts SET name = x'ff';")
        .expect("the prompts are spoiled");

    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    assert!(!card_labels(&view, &visual).is_empty());
    show_presets(&mut visual);
    assert!(!row_labels(&view, &visual).is_empty());
    click(&mut visual, leak(rail_selector(Kind::SystemPrompt)));
    assert!(
        rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_some(),
        "the prompts say why they are not listed"
    );
}

#[gpui::test]
async fn library_rail_switches_kinds_with_arrows_and_shows_an_empty_kind(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, view, mut visual) = open_library(cx, many_characters_startup(1), WIDE_WINDOW);
    assert!(rendered(&mut visual, leak(rail_selector(Kind::Character))).is_some());
    assert!(rendered(&mut visual, leak(rail_selector(Kind::Persona))).is_some());
    type_text(&mut visual, "card");

    keys(&mut visual, "shift-tab down");
    assert!(
        rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_some(),
        "no personas are stored"
    );
    assert!(card_labels(&view, &visual).is_empty());

    keys(&mut visual, "down");
    assert!(
        rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_some(),
        "no World books are stored"
    );
    keys(&mut visual, "down down");
    assert_eq!(row_labels(&view, &visual), ["Default"]);
    keys(&mut visual, "down down up up up up up up");
    assert_eq!(
        card_labels(&view, &visual),
        ["Card 000, Used by no sessions"]
    );
    assert!(rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_none());
}

#[gpui::test]
async fn library_opens_with_the_cursor_on_the_first_card_and_shows_its_about(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let about = |view: &Entity<AppView>, visual: &VisualTestContext| {
        library(view, visual).read_with(visual, |library, _| library.about())
    };

    assert_eq!(selected_card(&view, &visual).as_deref(), Some(ADA_NAME));
    assert_eq!(
        about(&view, &visual),
        Some("A **pioneer** of computing.".to_owned())
    );
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    assert!(rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).is_some());

    type_text(&mut visual, "bob");
    assert_eq!(selected_card(&view, &visual).as_deref(), Some(BOB_NAME));
    type_text(&mut visual, "zzz");
    assert_eq!(selected_card(&view, &visual), None);
    assert_eq!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR), None);

    click(&mut visual, leak(rail_selector(Kind::Persona)));
    assert_eq!(selected_card(&view, &visual).as_deref(), Some(CHARLES_NAME));
    assert_eq!(
        about(&view, &visual),
        Some("An inventor of engines.".to_owned())
    );

    show_presets(&mut visual);
    assert_eq!(
        selected_row(&view, &visual),
        Some(DEFAULT_SAMPLING_PRESET_ID)
    );
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
}

#[gpui::test]
async fn library_rail_keeps_every_kind_name_on_one_line(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let heights = [
        Kind::Character,
        Kind::Persona,
        Kind::WorldBook,
        Kind::SystemPrompt,
        Kind::SamplingPreset,
        Kind::RegexRule,
    ]
    .map(|kind| {
        bounds_of(&mut visual, leak(rail_selector(kind)))
            .size
            .height
    });

    assert_eq!(heights, [heights[0]; 6]);
}

fn rail_labels(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    library(view, visual).read_with(visual, |library, _| library.rail_labels())
}

#[gpui::test]
async fn library_rail_shows_each_kinds_count(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    wait_until(&mut visual, |visual| {
        let labels = rail_labels(&view, visual);
        labels[3] == "System prompts, 2"
    });
    assert_eq!(
        rail_labels(&view, &visual),
        [
            "Characters, 2",
            "Personas, 1",
            "World books, 0",
            "System prompts, 2",
            "Sampling presets, 1",
            "Instruct presets, 6",
            "Context presets, 1",
            "Reasoning presets, 2",
            "Regex rules, 0",
            "Macros, 0",
            "Themes, 2"
        ]
    );
    for kind in [
        Kind::Character,
        Kind::Persona,
        Kind::WorldBook,
        Kind::SystemPrompt,
        Kind::SamplingPreset,
        Kind::RegexRule,
    ] {
        let entry = bounds_of(&mut visual, leak(rail_selector(kind)));
        let count = bounds_of(&mut visual, leak(rail_count_selector(kind)));
        assert!(entry.contains(&count.center()), "{kind:?}");
    }

    type_text(&mut visual, "bob");
    assert_eq!(rail_labels(&view, &visual)[0], "Characters, 2");

    show_presets(&mut visual);
    click(&mut visual, action(Kind::SamplingPreset, Act::Duplicate));
    assert_eq!(rail_labels(&view, &visual)[4], "Sampling presets, 2");

    // The cursor is on the copy.
    click(&mut visual, action(Kind::SamplingPreset, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(rail_labels(&view, &visual)[4], "Sampling presets, 1");
}

#[gpui::test]
async fn library_toolbar_names_the_kind_and_offers_import_for_cards_and_new_for_what_has_an_editor(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    for (kind, placeholder, creates, imports) in [
        (Kind::Character, "Filter characters", true, true),
        (Kind::Persona, "Filter personas", true, true),
        (Kind::SystemPrompt, "Filter system prompts", true, true),
        (Kind::SamplingPreset, "Filter sampling presets", true, false),
        (Kind::InstructPreset, "Filter instruct presets", true, true),
        (Kind::ContextPreset, "Filter context presets", true, true),
        (
            Kind::ReasoningPreset,
            "Filter reasoning presets",
            true,
            true,
        ),
        (Kind::Macro, "Filter macros", true, true),
        (Kind::Theme, "Filter themes", true, true),
    ] {
        click(&mut visual, leak(rail_selector(kind)));
        assert_eq!(
            library(&view, &visual).read_with(&visual, |library, _| library.filter_label()),
            placeholder
        );
        assert_eq!(
            rendered(&mut visual, LIBRARY_NEW_SELECTOR).is_some(),
            creates,
            "{kind:?}"
        );
        assert_eq!(
            rendered(&mut visual, LIBRARY_IMPORT_SELECTOR).is_some(),
            imports,
            "{kind:?}"
        );
    }
}

#[gpui::test]
async fn an_empty_library_kind_shows_its_message_and_keeps_toolbar_new(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_library(cx, many_characters_startup(1), WIDE_WINDOW);

    click(&mut visual, leak(rail_selector(Kind::Persona)));

    assert!(rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_some());
    assert!(rendered(&mut visual, LIBRARY_NEW_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR), None);
    // The filter, the toolbar's Import and New, the rail and Close.
    assert_eq!(tab_stop_count(&mut visual), 5);
}

#[gpui::test]
async fn toolbar_new_opens_an_editor_in_an_empty_library_kind(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    drop(set_up_plaintext(&dir).expect("plaintext database is created"));
    // An empty sampling list requires a fixture that bypasses the database invariant.
    rusqlite::Connection::open(dir.join("data.db"))
        .expect("the database opens")
        .execute_batch("DROP TRIGGER keep_default_sampling_preset; DELETE FROM sampling_presets;")
        .expect("the presets are removed");
    let startup = launch::acquire(&Target::explicit(&dir));
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    show_presets(&mut visual);
    wait_until(&mut visual, |visual| {
        rendered(visual, LIBRARY_EMPTY_SELECTOR).is_some()
    });

    // The filter, the toolbar's New, the rail and Close.
    assert_eq!(tab_stop_count(&mut visual), 4);
    click(&mut visual, LIBRARY_NEW_SELECTOR);
    assert!(editor_breadcrumb(&view, &visual).is_some());
}

#[gpui::test]
async fn a_library_filter_with_no_match_is_not_an_empty_kind(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_library(cx, many_characters_startup(1), WIDE_WINDOW);

    type_text(&mut visual, "zzz");

    assert!(rendered(&mut visual, LIBRARY_EMPTY_SELECTOR).is_some());
}

#[gpui::test]
async fn the_change_picture_button_stands_out_from_the_detail_panel_in_both_themes(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    for mode in [ThemeChoice::Light, ThemeChoice::Dark] {
        set_theme(cx, &view, mode.clone());
        draw_again(&mut visual);
        let panel = bounds_of(&mut visual, LIBRARY_DETAIL_SELECTOR);
        let button = bounds_of(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);
        let panel = fill_of(&mut visual, panel).expect("the panel is filled");
        let button = fill_of(&mut visual, button).expect("the button is filled");
        assert_ne!(button, panel, "{mode:?}");
    }
}

#[gpui::test]
async fn every_kind_draws_its_detail_actions_alike_with_delete_at_the_far_right(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    write_theme(serde_json::json!({ "name": "Paper", "mode": "light", "colors": {} }));
    let (_, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    set_theme(cx, &view, ThemeChoice::Dark);

    for (kind, row, acts) in [
        (
            Kind::Character,
            character_card(BOB_NAME),
            &[Act::Edit, Act::Duplicate, Act::Delete][..],
        ),
        (
            Kind::Theme,
            "library-theme-row-Paper",
            &[
                Act::Edit,
                Act::Duplicate,
                Act::Export,
                Act::ShowInFolder,
                Act::Delete,
            ],
        ),
    ] {
        click(&mut visual, leak(rail_selector(kind)));
        click(&mut visual, row);
        draw_again(&mut visual);
        let panel = bounds_of(&mut visual, LIBRARY_DETAIL_SELECTOR);
        let panel_fill = fill_of(&mut visual, panel).expect("the panel is filled");
        let top = bounds_of(&mut visual, action(kind, Act::Edit)).top();

        for &act in acts {
            let button = bounds_of(&mut visual, action(kind, act));
            assert_eq!(button.top(), top, "{kind:?} {act:?} is on the one line");
            match act {
                Act::Edit => assert!(button.size.width > px(32.), "{kind:?} {act:?}"),
                _ => assert_eq!(button.size.width, px(32.), "{kind:?} {act:?}"),
            }
            if act == Act::Delete {
                assert_eq!(button.right(), panel.right() - px(16.), "{kind:?}");
            } else {
                let fill = fill_of(&mut visual, button).expect("the button is filled");
                assert_ne!(fill, panel_fill, "{kind:?} {act:?}");
            }
        }
    }
}

/// The top-left corner radii of the focus ring drawn around the card of `name`.
fn ring_corners_around_card(visual: &mut VisualTestContext, name: &str) -> Vec<ScaledPixels> {
    let card = bounds_of(visual, leak(library_card(Kind::Character, name)));
    let ring = visual.update(|_, cx| Theme::global(cx).ring);
    visual.update(|window, _| {
        let card = card.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.border_color == ring && quad.bounds.union(&card) == quad.bounds)
            .map(|quad| quad.corner_radii.top_left)
            .collect()
    })
}

#[gpui::test]
async fn clicking_a_card_does_not_draw_the_grids_focus_ring(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, leak(library_card(Kind::Character, ADA_NAME)));

    assert_eq!(ring_corners_around_card(&mut visual, ADA_NAME), []);
}

#[gpui::test]
async fn the_card_grids_focus_ring_has_the_inputs_rounded_corners(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, leak(library_card(Kind::Character, ADA_NAME)));
    keys(&mut visual, "down");

    let corners = ring_corners_around_card(&mut visual, ADA_NAME);
    let radius = visual.update(|window, cx| Theme::global(cx).radius.scale(window.scale_factor()));
    assert!(!corners.is_empty(), "the focused grid draws its ring");
    assert!(
        corners.iter().all(|&corner| corner == radius),
        "{corners:?}"
    );
}

#[gpui::test]
async fn library_details_offer_preset_actions_only_for_sampling_presets(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let preset_actions = [
        action(Kind::SamplingPreset, Act::Edit),
        action(Kind::SamplingPreset, Act::Duplicate),
        action(Kind::SamplingPreset, Act::Delete),
    ];

    // The filter, Import, New, the rail, Close, the grid, Change picture, Edit…, Duplicate and
    // Delete, for a character and a persona alike.
    for (kind, tab_stops, edit, duplicate, delete) in [
        (
            Kind::Character,
            10,
            action(Kind::Character, Act::Edit),
            action(Kind::Character, Act::Duplicate),
            action(Kind::Character, Act::Delete),
        ),
        (
            Kind::Persona,
            10,
            action(Kind::Persona, Act::Edit),
            action(Kind::Persona, Act::Duplicate),
            action(Kind::Persona, Act::Delete),
        ),
    ] {
        click(&mut visual, leak(rail_selector(kind)));
        let detail = bounds_of(&mut visual, LIBRARY_DETAIL_SELECTOR);
        let change_picture = bounds_of(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);
        assert!(detail.contains(&change_picture.center()), "{kind:?}");
        for selector in preset_actions {
            assert_eq!(
                rendered(&mut visual, selector),
                None,
                "{selector} for {kind:?}"
            );
        }
        for selector in [edit, duplicate, delete] {
            assert!(rendered(&mut visual, selector).is_some(), "{selector}");
        }
        assert_eq!(tab_stop_count(&mut visual), tab_stops, "{kind:?}");
    }

    show_presets(&mut visual);
    let detail = bounds_of(&mut visual, LIBRARY_DETAIL_SELECTOR);
    // The cursor is on Default, which cannot be deleted, so no Delete is offered.
    assert_eq!(
        rendered(&mut visual, action(Kind::SamplingPreset, Act::Delete)),
        None
    );
    for selector in [
        action(Kind::SamplingPreset, Act::Edit),
        action(Kind::SamplingPreset, Act::Duplicate),
    ] {
        let action = bounds_of(&mut visual, selector);
        assert!(detail.contains(&action.center()), "{selector}");
        assert!(
            action.top() > detail.center().y,
            "{selector} ends the panel"
        );
    }
    assert_eq!(rendered(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR), None);
}

#[gpui::test]
async fn library_draws_objects_as_the_shared_card(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    let at_cursor = bounds_of(&mut visual, character_card(ADA_NAME));
    let at_rest = bounds_of(&mut visual, character_card(BOB_NAME));

    assert!(at_cursor.size.width >= px(92.), "{at_cursor:?}");
    assert_eq!(at_cursor.size.height, px(152.));
    assert_eq!(at_rest.size, at_cursor.size);
}

#[gpui::test]
async fn a_card_names_itself_in_a_tooltip_only_where_its_name_is_cut(cx: &mut TestAppContext) {
    const LONG: &str = "Bartholomew Ansel-Whittington the Younger";
    let _data_dir = isolated_data_dir();
    let startup = startup_after(|db| {
        import_card(db, r#"{"name": "Bo"}"#);
        import_card(db, &format!(r#"{{"name": "{LONG}"}}"#));
    });
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    // Whether a name was cut is known once a frame has drawn it.
    draw_next_frame(&mut visual);

    for (name, named) in [(LONG, true), ("Bo", false)] {
        hover(&mut visual, character_card(name));
        visual.executor().advance_clock(Duration::from_secs(1));
        visual.run_until_parked();

        assert_eq!(rendered(&mut visual, name).is_some(), named, "{name}");
    }
}

#[gpui::test]
async fn escape_in_the_library_filter_empties_it_before_it_closes_the_library(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let all = card_labels(&view, &visual);
    type_text(&mut visual, "zzz");
    assert!(card_labels(&view, &visual).is_empty());

    keys(&mut visual, "escape");

    assert!(dialog_open(&mut visual));
    assert_eq!(card_labels(&view, &visual), all);

    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
}

/// Where the focus ring's colour is painted as a border.
fn ringed(visual: &mut VisualTestContext) -> Vec<Bounds<ScaledPixels>> {
    draw_again(visual);
    let ring = visual.update(|_, cx| Theme::global(cx).ring);
    let mut ringed: Vec<_> = visual.update(|window, _| {
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.border_color == ring)
            .map(|quad| quad.bounds)
            .collect()
    });
    ringed.dedup();
    ringed
}

fn scaled(visual: &mut VisualTestContext, selector: &'static str) -> Bounds<ScaledPixels> {
    let bounds = bounds_of(visual, selector);
    visual.update(|window, _| bounds.scale(window.scale_factor()))
}

#[gpui::test]
async fn under_keyboard_focus_the_selected_entry_alone_wears_the_ring(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    store_rules(&[
        display_rule("one", "1", RuleTarget::User),
        display_rule("two", "2", RuleTarget::User),
    ]);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let sampling = leak(rail_selector(Kind::SamplingPreset));
    let instruct = leak(rail_selector(Kind::InstructPreset));

    click(&mut visual, sampling);
    assert_eq!(ringed(&mut visual), [], "the pointer shows no ring");
    let at_rest = bounds_of(&mut visual, instruct);
    press(&mut visual, "down");
    let chosen = scaled(&mut visual, instruct);
    assert_eq!(ringed(&mut visual), [chosen], "the rail's entry");
    assert_eq!(bounds_of(&mut visual, instruct), at_rest);
    press(&mut visual, "up");

    let creative_row = leak(object_selector(Kind::SamplingPreset, creative));
    let default_row = leak(object_selector(
        Kind::SamplingPreset,
        DEFAULT_SAMPLING_PRESET_ID,
    ));
    click(&mut visual, creative_row);
    assert_eq!(ringed(&mut visual), []);
    let rows = [creative_row, default_row].map(|row| bounds_of(&mut visual, row));
    press(&mut visual, "down");
    let selected = scaled(&mut visual, default_row);
    assert_eq!(ringed(&mut visual), [selected], "the selected row");
    assert_eq!(
        [creative_row, default_row].map(|row| bounds_of(&mut visual, row)),
        rows
    );

    hover(&mut visual, creative_row);
    let hovered = fill_of(&mut visual, rows[0]).expect("the hovered row is filled");
    let selected = fill_of(&mut visual, rows[1]).expect("the selected row is filled");
    assert_ne!(hovered, selected);

    click(&mut visual, leak(rail_selector(Kind::RegexRule)));
    let labels = row_labels(&view, &visual);
    let [first, second] =
        [0, 1].map(|at| leak(adamantine_gui::ordered_list::row_selector(&labels[at])));
    let first_id = stored_database().list_regex_rules().expect("the rules")[0].id;
    click(
        &mut visual,
        leak(object_selector(Kind::RegexRule, first_id)),
    );
    assert_eq!(ringed(&mut visual), []);
    let at_rest = bounds_of(&mut visual, first);
    press(&mut visual, "down");
    let selected = scaled(&mut visual, second);
    assert_eq!(ringed(&mut visual), [selected], "the selected rule");
    assert_eq!(bounds_of(&mut visual, first), at_rest);
}

#[gpui::test]
async fn the_cards_of_a_full_row_share_its_width(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_library(cx, many_characters_startup(20), WIDE_WINDOW);
    let first = bounds_of(&mut visual, character_card("Card 000"));

    let row_end = (1..20)
        .filter_map(|index| {
            rendered(
                &mut visual,
                character_card(leak(format!("Card {index:03}"))),
            )
        })
        .filter(|card| card.top() == first.top())
        .map(|card| card.right())
        .fold(first.right(), Pixels::max);

    let toolbar_end = bounds_of(&mut visual, LIBRARY_NEW_SELECTOR).right();
    // Widths are whole pixels, which leaves less than one for each column of the row.
    assert!(
        (row_end - toolbar_end).abs() < px(8.),
        "{row_end:?} against {toolbar_end:?}"
    );
}

#[gpui::test]
async fn library_details_show_the_chat_count_about_and_first_message(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    assert_eq!(
        card_labels(&view, &visual),
        [
            "Ada Lovelace, Used by 2 sessions",
            "Bob Builder, Used by no sessions"
        ]
    );

    let detail = rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).expect("the detail panel shows");
    let card = rendered(&mut visual, character_card(ADA_NAME)).expect("the grid stays beside it");
    assert!(detail.left() >= card.right());
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.about()),
        Some("A **pioneer** of computing.".to_owned())
    );
    assert!(rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).is_some());

    click(&mut visual, character_card(BOB_NAME));
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.about()),
        Some("No About text".to_owned())
    );
    assert!(rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).is_none());

    click(&mut visual, leak(rail_selector(Kind::Persona)));
    assert_eq!(card_labels(&view, &visual), ["Charles, Used by 1 session"]);
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.about()),
        Some("An inventor of engines.".to_owned())
    );
    assert!(rendered(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR).is_none());
}

/// A tag kept as written wraps in the Library's detail panel as the same text written out does,
/// where the toolkit would shrink it to the panel's width.
#[gpui::test]
async fn a_long_tag_kept_as_written_wraps_in_the_library_details(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let tag = r#"<custom-element data-attribute="a-rather-long-attribute-value" data-other="another-rather-long-attribute-value" data-third="yet-another-attribute-value">"#;
    let card = |name: &str, first_message: String| {
        serde_json::json!({"name": name, "description": "d", "first_mes": first_message})
            .to_string()
    };
    let db = stored_database();
    import_card(&db, &card("Kept", format!("Before {tag} after")));
    import_card(
        &db,
        &card(
            "Written",
            format!("Before {} after", tag.replace('<', "&lt;")),
        ),
    );
    drop(db);
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let first_message_height = |visual: &mut VisualTestContext, name: &str| {
        click(visual, character_card(name));
        rendered(visual, LIBRARY_FIRST_MESSAGE_SELECTOR)
            .expect("the first message shows")
            .size
            .height
    };

    let kept = first_message_height(&mut visual, "Kept");
    let written = first_message_height(&mut visual, "Written");

    assert_near(kept, written.as_f32(), "the tag wraps");
}

#[gpui::test]
async fn library_grid_is_virtualized_reflows_and_follows_the_arrow_keys(cx: &mut TestAppContext) {
    const CARDS: usize = 120;
    let _data_dir = isolated_data_dir();
    let (window, view, mut visual) = open_library(cx, many_characters_startup(CARDS), WIDE_WINDOW);
    let columns = |visual: &mut VisualTestContext| {
        let top = rendered(visual, character_card("Card 000"))
            .expect("the first card is drawn")
            .top();
        (0..10)
            .filter(|index| {
                rendered(visual, character_card(&format!("Card {index:03}")))
                    .is_some_and(|card| card.top() == top)
            })
            .count()
    };
    let last = character_card("Card 119");
    assert!(
        rendered(&mut visual, last).is_none(),
        "off-screen cards are not drawn"
    );

    let mut widths = Vec::new();
    for width in [WIDE_WINDOW, 900.] {
        visual.simulate_window_resize(window.into(), size(px(width), px(720.)));
        visual.run_until_parked();
        widths.push(columns(&mut visual));
    }
    assert!(widths[0] > widths[1], "columns reflow: {widths:?}");
    let per_row = widths[1];

    // From the filter, past Import… and New, to the grid.
    keys(&mut visual, "tab tab tab");
    assert_eq!(selected_card(&view, &visual).as_deref(), Some("Card 000"));
    keys(&mut visual, "right down");
    assert_eq!(
        selected_card(&view, &visual),
        Some(format!("Card {:03}", per_row + 1))
    );
    keys(&mut visual, "up left left up");
    assert_eq!(selected_card(&view, &visual).as_deref(), Some("Card 000"));

    for _ in 0..CARDS.div_ceil(per_row) {
        keys(&mut visual, "down");
    }
    for _ in 1..per_row {
        keys(&mut visual, "right");
    }
    assert_eq!(selected_card(&view, &visual).as_deref(), Some("Card 119"));
    assert!(
        rendered(&mut visual, last).is_some(),
        "the cursor stays in view"
    );
    assert!(rendered(&mut visual, character_card("Card 000")).is_none());
}

#[gpui::test]
async fn a_cards_editor_opens_on_a_double_click_or_enter_and_not_on_a_single_click(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let editor = Some(format!("Library / Characters / {ADA_NAME}"));

    click(&mut visual, character_card(ADA_NAME));
    settle_stored_work(&mut visual);
    assert_eq!(editor_breadcrumb(&view, &visual), None);

    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(editor_breadcrumb(&view, &visual), editor);

    keys(&mut visual, "escape");
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    double_click(&mut visual, character_card(ADA_NAME));
    assert_eq!(editor_breadcrumb(&view, &visual), editor);
}

#[gpui::test]
async fn the_library_filter_has_a_button_that_clears_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    type_text(&mut visual, "bob");
    assert!(rendered(&mut visual, character_card(ADA_NAME)).is_none());

    let filter = bounds_of(&mut visual, LIBRARY_FILTER_SELECTOR);
    let clear = point(filter.right() - px(20.), filter.center().y);
    click_at(&mut visual, clear, 1);

    assert!(rendered(&mut visual, character_card(ADA_NAME)).is_some());
}

#[gpui::test]
async fn library_narrow_details_keep_back_in_the_header_beside_the_breadcrumb(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, NARROW_WINDOW);
    let close = bounds_of(&mut visual, LIBRARY_CLOSE_SELECTOR);

    click(&mut visual, character_card(ADA_NAME));

    let back = bounds_of(&mut visual, LIBRARY_BACK_SELECTOR);
    let details = bounds_of(&mut visual, LIBRARY_DETAIL_SELECTOR);
    assert!(
        back.bottom() <= details.top(),
        "Back does not scroll with the details"
    );
    assert!(bounds_of(&mut visual, BREADCRUMB_SELECTOR).left() > back.right());
    assert_eq!(
        bounds_of(&mut visual, LIBRARY_CLOSE_SELECTOR),
        close,
        "the header keeps its height"
    );

    press(&mut visual, "escape");

    assert!(rendered(&mut visual, LIBRARY_BACK_SELECTOR).is_none());
}

#[gpui::test]
async fn library_narrow_layout_opens_details_with_enter_and_goes_back(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, NARROW_WINDOW);
    type_text(&mut visual, "bUiL");
    assert!(rendered(&mut visual, character_card(BOB_NAME)).is_some());
    assert!(rendered(&mut visual, character_card(ADA_NAME)).is_none());

    keys(&mut visual, "tab tab tab right");
    assert!(
        rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_none(),
        "moving the cursor keeps the grid"
    );
    press_enter(&mut visual);
    visual.run_until_parked();
    let detail = rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).expect("Enter opens the details");
    let modal = rendered(&mut visual, LIBRARY_SELECTOR).expect("the Library is open");
    assert!(detail.size.width > modal.size.width * 0.9);
    assert!(rendered(&mut visual, character_card(BOB_NAME)).is_none());

    activate_focused(&mut visual);
    visual.run_until_parked();
    assert!(
        rendered(&mut visual, character_card(BOB_NAME)).is_some(),
        "Back holds focus, so Enter activates it"
    );
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_none());

    press_enter(&mut visual);
    visual.run_until_parked();
    click(&mut visual, LIBRARY_BACK_SELECTOR);
    assert!(rendered(&mut visual, character_card(BOB_NAME)).is_some());

    press_enter(&mut visual);
    visual.run_until_parked();
    keys(&mut visual, "escape");
    assert!(
        dialog_open(&mut visual),
        "Escape closes the detail view first"
    );
    assert!(rendered(&mut visual, character_card(BOB_NAME)).is_some());
    assert_eq!(selected_card(&view, &visual).as_deref(), Some(BOB_NAME));

    press_enter(&mut visual);
    visual.run_until_parked();
    keys(&mut visual, filter_shortcut());
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_none());
    type_text(&mut visual, "x");
    assert!(
        card_labels(&view, &visual).is_empty(),
        "the filter has focus"
    );

    keys(&mut visual, "escape escape");
    assert!(
        !dialog_open(&mut visual),
        "the first one empties the filter"
    );
}

#[gpui::test]
async fn deleting_the_last_row_shown_from_its_details_in_a_narrow_window_goes_to_the_filter(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let prompt = Uuid::new_v4();
    let db = set_up_plaintext(&dir).unwrap().database;
    let book = db
        .insert_worldbook(&WorldBook {
            name: "Only".to_owned(),
            entries: Vec::new(),
        })
        .expect("the book is stored");
    let preset = store_preset(&db, "Only", 0.5);
    db.insert_system_prompt(prompt, "Only", "").unwrap();
    drop(db);
    store_rules(&[display_rule("Only", "", RuleTarget::User)]);
    let rule = stored_database().list_regex_rules().unwrap()[0].id;
    let startup = launch::acquire(&Target::explicit(&dir));
    let (_window, view, mut visual) = open_library(cx, startup, NARROW_WINDOW);

    for (kind, id, query) in [
        (Kind::WorldBook, book, ""),
        (Kind::RegexRule, rule, ""),
        (Kind::SamplingPreset, preset, "only"),
        (Kind::SystemPrompt, prompt, "only"),
    ] {
        click(&mut visual, leak(rail_selector(kind)));
        click(&mut visual, LIBRARY_FILTER_SELECTOR);
        type_text(&mut visual, query);
        click(&mut visual, leak(object_selector(kind, id)));
        assert!(rendered(&mut visual, LIBRARY_BACK_SELECTOR).is_some());

        click(&mut visual, action(kind, Act::Delete));
        click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

        assert!(
            rendered(&mut visual, LIBRARY_FILTER_SELECTOR).is_some(),
            "{kind:?}"
        );
        press(&mut visual, NEW_ITEM_KEYS);
        assert!(
            editor_breadcrumb(&view, &visual).is_some(),
            "the keys still reach the Library: {kind:?}"
        );
        press(&mut visual, "escape");
    }
}

#[gpui::test]
async fn library_filter_shortcut_works_from_the_grid_and_a_widened_detail_view(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (window, view, mut visual) = open_library(cx, startup, NARROW_WINDOW);
    keys(&mut visual, "tab right");
    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "ada");
    assert_eq!(
        card_labels(&view, &visual),
        ["Ada Lovelace, Used by 2 sessions"]
    );

    click(&mut visual, character_card(ADA_NAME));
    press_enter(&mut visual);
    visual.run_until_parked();
    assert!(
        rendered(&mut visual, LIBRARY_BACK_SELECTOR).is_some(),
        "the narrow window shows the detail view on its own"
    );
    visual.simulate_window_resize(window.into(), size(px(WIDE_WINDOW), px(720.)));
    visual.run_until_parked();
    assert!(rendered(&mut visual, character_card(ADA_NAME)).is_some());
    assert!(rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).is_some());
    assert!(rendered(&mut visual, LIBRARY_BACK_SELECTOR).is_none());
    assert!(
        library_has_focus(&view, &mut visual),
        "focus survives the removal of Back"
    );
    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "x");
    assert!(card_labels(&view, &visual).is_empty());
}

#[gpui::test]
async fn a_persona_card_asks_before_it_is_deleted_from_its_menu_or_the_delete_key(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    let cards = card_labels(&view, &visual);

    let charles = leak(library_card(Kind::Persona, CHARLES_NAME));
    right_click(&mut visual, charles);
    press(&mut visual, "down down down");
    activate_focused(&mut visual);
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    press(&mut visual, "escape");
    click(&mut visual, charles);
    press(&mut visual, "delete");
    settle_stored_work(&mut visual);

    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    press(&mut visual, "escape");
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(card_labels(&view, &visual), cards);
}

#[gpui::test]
async fn the_library_filter_keeps_its_room_in_the_smallest_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    for (kind, beside) in [
        (Kind::Character, LIBRARY_IMPORT_SELECTOR),
        (Kind::Persona, LIBRARY_IMPORT_SELECTOR),
        (Kind::SamplingPreset, LIBRARY_NEW_SELECTOR),
    ] {
        click(&mut visual, leak(rail_selector(kind)));
        let modal = bounds_of(&mut visual, LIBRARY_SELECTOR);
        let filter = bounds_of(&mut visual, LIBRARY_FILTER_SELECTOR);
        let button = bounds_of(&mut visual, beside);
        assert!(filter.size.width >= px(160.), "{kind:?}: {filter:?}");
        assert_eq!(button.left() - filter.right(), px(8.), "{kind:?}");
        assert!(modal.contains(&filter.origin), "{kind:?}");
        assert!(modal.contains(&button.bottom_right()), "{kind:?}");
    }

    click(&mut visual, leak(rail_selector(Kind::SystemPrompt)));
    let modal = bounds_of(&mut visual, LIBRARY_SELECTOR);
    let filter = bounds_of(&mut visual, LIBRARY_FILTER_SELECTOR);
    let import = bounds_of(&mut visual, LIBRARY_IMPORT_SELECTOR);
    let new = bounds_of(&mut visual, LIBRARY_NEW_SELECTOR);
    assert!(filter.size.width >= px(160.), "{filter:?}");
    assert_eq!(import.left() - filter.right(), px(8.));
    assert_eq!(new.left() - import.right(), px(8.));
    assert!(modal.contains(&new.bottom_right()), "{modal:?} {new:?}");
    assert_eq!(rendered(&mut visual, "New"), None);
    hover(&mut visual, LIBRARY_NEW_SELECTOR);
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(
        rendered(&mut visual, "New").is_some(),
        "the icon names itself"
    );

    click(&mut visual, leak(rail_selector(Kind::Character)));
    click(&mut visual, LIBRARY_FILTER_SELECTOR);
    type_text(&mut visual, "bob");
    assert_eq!(
        card_labels(&view, &visual),
        ["Bob Builder, Used by no sessions"]
    );
}

#[gpui::test]
async fn the_second_click_of_a_double_click_on_a_card_does_not_change_its_picture(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    resize(&mut visual, NARROWEST);
    click(&mut visual, character_card(ADA_NAME));
    let button = bounds_of(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR).center();

    click_at(&mut visual, button, 2);
    assert!(!visual.did_prompt_for_paths());

    click_at(&mut visual, button, 1);
    assert!(visual.did_prompt_for_paths());
}

#[gpui::test]
async fn a_picture_dialog_that_fails_says_so_in_the_library(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(library_card(Kind::Character, ADA_NAME)));

    click(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);
    fail_path_prompt(&mut visual);
    wait_until(&mut visual, |visual| picture_error(&view, visual).is_some());

    let error = picture_error(&view, &visual).expect("the failure is shown");
    assert!(
        error.starts_with("The file dialog could not be opened: "),
        "{error}"
    );
}

fn library_picture(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    kind: Kind,
    slug: &str,
) -> Option<Vec<u8>> {
    library(view, visual).read_with(visual, |library, _| {
        library
            .picture(&card_portrait(kind, slug))
            .map(|image| image.bytes.clone())
    })
}

/// The portrait the open session has of one of its messages' authors.
fn chat_picture(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    kind: Kind,
    slug: &str,
) -> Option<Arc<Image>> {
    chat_value(view, visual, |chat, _| {
        chat.shown()?
            .portraits
            .get(&card_portrait(kind, slug))
            .cloned()
    })
}

fn sidebar_picture(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    session_id: &str,
) -> Option<Vec<u8>> {
    view.read_with(visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .picture(session_id)
            .map(|image| image.bytes.clone())
    })
}

fn picture_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, _| {
        library.picture_error().map(str::to_owned)
    })
}

#[gpui::test]
async fn library_change_picture_updates_every_portrait_of_a_character(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, session_id) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, character_card(ADA_NAME));
    let stored = |view: &Entity<AppView>, visual: &VisualTestContext| {
        view.read_with(visual, |view, _| {
            view.database()
                .expect("the database is open")
                .load_character_picture(&character_id(ADA_NAME))
                .expect("the picture is read")
        })
    };

    choose_picture(&mut visual, None);
    assert_eq!(stored(&view, &visual), None, "cancelling stores nothing");

    let sources: [&[u8]; 2] = [
        include_bytes!("../../../cli/tests/fixtures/ada-card.png"),
        include_bytes!("../../../../packaging/icons/dev.wsquarepa.Adamantine-256.png"),
    ];
    let mut previous = None;
    for (index, source) in sources.into_iter().enumerate() {
        let path = data_dir.path().join(format!("picture-{index}.png"));
        std::fs::write(&path, source).expect("the picture file is written");
        choose_picture(&mut visual, Some(&path));
        wait_until(&mut visual, |visual| {
            let shown = library_picture(&view, visual, Kind::Character, ADA_NAME);
            shown.is_some() && shown != previous
        });

        let png = stored(&view, &visual).expect("a picture is stored");
        assert_eq!(
            library_picture(&view, &visual, Kind::Character, ADA_NAME).as_ref(),
            Some(&png)
        );
        assert_eq!(
            sidebar_picture(&view, &visual, &session_id).as_ref(),
            Some(&png)
        );
        assert_eq!(
            chat_picture(&view, &visual, Kind::Character, ADA_NAME).map(|it| it.bytes.clone()),
            Some(png.clone())
        );
        assert_eq!(selected_card(&view, &visual).as_deref(), Some(ADA_NAME));
        previous = Some(png);
    }

    let rejected: [(&str, &[u8], &str); 3] = [
        (
            "animation.gif",
            b"GIF89a",
            "Could not use animation.gif: this is not a PNG, JPEG, or WebP picture.",
        ),
        (
            "notes.png",
            b"not a picture",
            "Could not use notes.png: this is not a PNG, JPEG, or WebP picture.",
        ),
        (
            "torn.png",
            b"\x89PNG\r\n\x1a\n",
            "Could not use torn.png: the picture could not be read, as it may be damaged or too \
             large. Choose a PNG, JPEG, or WebP picture.",
        ),
    ];
    for (name, bytes, expected) in rejected {
        let path = data_dir.path().join(name);
        std::fs::write(&path, bytes).expect("the file is written");
        let below = bounds_of(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR);
        choose_picture(&mut visual, Some(&path));
        wait_until(&mut visual, |visual| {
            picture_error(&view, visual).is_some_and(|error| error.contains(name))
        });
        assert_eq!(
            bounds_of(&mut visual, LIBRARY_FIRST_MESSAGE_SELECTOR),
            below
        );
        assert_eq!(picture_error(&view, &visual).as_deref(), Some(expected));
        assert!(rendered(&mut visual, LIBRARY_PICTURE_ERROR_SELECTOR).is_some());
        assert_eq!(stored(&view, &visual), previous);
    }

    click(&mut visual, character_card(BOB_NAME));
    assert_eq!(picture_error(&view, &visual), None);

    keys(&mut visual, "escape");
    press_library_button(&mut visual);
    wait_until(&mut visual, |visual| {
        library(&view, visual).read_with(visual, |library, _| {
            library
                .picture(&card_portrait(Kind::Character, ADA_NAME))
                .is_some()
        })
    });
    assert_eq!(
        library_picture(&view, &visual, Kind::Character, ADA_NAME),
        previous,
        "a stored picture is shown when the Library opens again"
    );
}

#[gpui::test]
async fn library_change_picture_stores_a_persona_picture_that_is_shown_again(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();
    let (startup, _) = startup_with_chosen_roles(&[], Some(ADA_NAME), Some(CHARLES_NAME));
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    click(&mut visual, leak(library_card(Kind::Persona, CHARLES_NAME)));
    let path = data_dir.path().join("charles.png");
    std::fs::write(
        &path,
        include_bytes!("../../../../packaging/icons/dev.wsquarepa.Adamantine-256.png"),
    )
    .expect("the picture file is written");

    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    visual.run_until_parked();
    assert!(
        visual.did_prompt_for_paths(),
        "Change picture works from the keyboard"
    );
    visual.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    wait_until(&mut visual, |visual| {
        library_picture(&view, visual, Kind::Persona, CHARLES_NAME).is_some()
    });
    settle_stored_work(&mut visual);
    let stored = view.read_with(&visual, |view, _| {
        view.database()
            .expect("the database is open")
            .load_persona_picture(&persona_id(CHARLES_NAME))
            .expect("the picture is read")
    });
    assert_eq!(
        library_picture(&view, &visual, Kind::Persona, CHARLES_NAME),
        stored
    );
    assert_eq!(
        chat_picture(&view, &visual, Kind::Persona, CHARLES_NAME).map(|it| it.bytes.clone()),
        stored
    );

    keys(&mut visual, "escape");
    press_library_button(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    wait_until(&mut visual, |visual| {
        library_picture(&view, visual, Kind::Persona, CHARLES_NAME) == stored
    });
}

#[gpui::test]
async fn library_does_not_read_a_picture_that_is_already_shown(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_chosen_roles(&[], Some(ADA_NAME), Some(CHARLES_NAME));
    let picture = include_bytes!("../../../cli/tests/fixtures/ada-card.png");
    let db = stored_database();
    db.set_character_picture(&character_id(ADA_NAME), picture)
        .expect("the character picture is stored");
    db.set_persona_picture(&persona_id(CHARLES_NAME), picture)
        .expect("the persona picture is stored");
    let (window, view) = open_app_with(cx, Config::default(), startup);
    cx.simulate_window_resize(window.into(), size(px(WIDE_WINDOW), px(720.)));
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let chat_pictures =
        [(Kind::Character, ADA_NAME), (Kind::Persona, CHARLES_NAME)].map(|(kind, slug)| {
            wait_until(&mut visual, |visual| {
                chat_picture(&view, visual, kind, slug).is_some()
            });
            let shown =
                chat_picture(&view, &visual, kind, slug).expect("the open session has the picture");
            (kind, slug, shown)
        });
    // Bytes that change under the same content key show up only if they are read again.
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch(
            "UPDATE characters SET picture_png = x'00' WHERE picture_png IS NOT NULL;
             UPDATE personas SET picture_png = x'00' WHERE picture_png IS NOT NULL;",
        )
        .expect("the bytes are replaced");

    focus_composer(&mut visual);
    press_library_button(&mut visual);

    for (kind, slug, chat_picture) in chat_pictures {
        click(&mut visual, leak(rail_selector(kind)));
        wait_until(&mut visual, |visual| {
            library_picture(&view, visual, kind, slug).is_some()
        });
        let shown = library(&view, &visual).read_with(&visual, |library, _| {
            library.picture(&card_portrait(kind, slug)).cloned()
        });
        assert!(
            shown.is_some_and(|shown| Arc::ptr_eq(&shown, &chat_picture)),
            "{slug}"
        );
    }
}

/// Two personas in no session, so that only the Library reads the picture Grace has.
fn pictured_persona_startup() -> Startup {
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let grace = import_persona(&db, "Grace", "A compiler.");
    import_persona(&db, "Ida", "A countess.");
    db.set_persona_picture(
        &grace,
        include_bytes!("../../../cli/tests/fixtures/ada-card.png"),
    )
    .expect("the picture is stored");
    drop(db);
    launch::acquire(&Target::explicit(&dir))
}

/// Whether the portrait on `card` is filled in, as initials are: neither the empty tile nor a
/// picture paints a 2:3 fill.
fn card_shows_initials(visual: &mut VisualTestContext, card: &'static str) -> bool {
    draw_again(visual);
    let card = scaled(visual, card);
    visual.update(|window, _| {
        window.painted_quads().into_iter().any(|quad| {
            let size = quad.bounds.size;
            card.union(&quad.bounds) == card
                && size.height.as_f32() == size.width.as_f32() * 1.5
                && !quad.background.is_transparent()
        })
    })
}

#[gpui::test]
async fn a_card_shows_no_initials_while_its_picture_is_read(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, view, mut visual) = open_library(cx, pictured_persona_startup(), WIDE_WINDOW);
    let [grace, ida] = ["Grace", "Ida"].map(|name| leak(library_card(Kind::Persona, name)));
    let held = view.update(&mut visual, |view, cx| view.hold_writes(cx));

    click_unsettled(&mut visual, leak(rail_selector(Kind::Persona)));

    assert!(card_shows_initials(&mut visual, ida), "it has no picture");
    assert!(!card_shows_initials(&mut visual, grace));
    drop(held);
    settle_stored_work(&mut visual);
    assert!(library_picture(&view, &visual, Kind::Persona, "Grace").is_some());
}

#[gpui::test]
async fn a_card_whose_picture_cannot_be_read_ends_in_its_initials(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, view, mut visual) = open_library(cx, pictured_persona_startup(), WIDE_WINDOW);
    let grace = leak(library_card(Kind::Persona, "Grace"));
    let held = view.update(&mut visual, |view, cx| view.hold_writes(cx));
    click_unsettled(&mut visual, leak(rail_selector(Kind::Persona)));

    // The read opens the database anew, and refuses one that a newer version wrote.
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch("INSERT INTO schema_version (version) VALUES (999)")
        .expect("the version is raised");
    drop(held);
    settle_stored_work(&mut visual);

    assert!(card_shows_initials(&mut visual, grace));
}

/// An edit begun outside the Library ends in a list that does not scroll to the card it selects.
#[gpui::test]
async fn the_details_show_the_picture_of_a_card_the_grid_does_not_draw(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    drop(many_characters_startup(60));
    let grace = {
        let mut db = stored_database();
        let grace = import_card(&db, GRACE_CARD);
        db.set_character_picture(
            &grace,
            include_bytes!("../../../cli/tests/fixtures/ada-card.png"),
        )
        .expect("the picture is stored");
        sessions_store::create_chat(
            &mut db,
            &NewChat {
                character: &grace,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .expect("a session is created");
        grace
    };
    let startup = launch::acquire(&Target::explicit(&adamantine_config::data_dir()));
    let (window, view) = open_app_with(cx, Config::default(), startup);
    cx.simulate_window_resize(window.into(), size(px(WIDE_WINDOW), px(720.)));
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    allow_library_reads(&visual);

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    click(&mut visual, PROMPT_EDIT_CHARACTER_SELECTOR);
    settle_stored_work(&mut visual);
    keys(&mut visual, "ctrl-a");
    type_into_focus(&mut visual, "Grace Hopper II");
    click(&mut visual, EDITOR_BACK_SELECTOR);
    click(&mut visual, UNSAVED_SAVE_SELECTOR);
    settle_stored_work(&mut visual);

    assert_eq!(
        selected_card(&view, &visual).as_deref(),
        Some("Grace Hopper II")
    );
    let card = leak(object_selector(Kind::Character, grace.uuid()));
    assert_eq!(rendered(&mut visual, card), None, "the grid draws others");
    let shown = library(&view, &visual).read_with(&visual, |library, _| {
        library.picture(&PortraitId::Character(grace)).is_some()
    });
    assert!(shown);
}

#[gpui::test]
async fn library_picture_failure_after_closing_is_a_toast_with_details(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let shown = capture_feedback(cx);
    click(&mut visual, character_card(ADA_NAME));
    let path = data_dir.path().join("animation.gif");
    std::fs::write(&path, b"GIF89a").expect("the file is written");
    click(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR);

    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    visual.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_toast_text(&shown, "Could not change the picture");
    assert_eq!(chat_error(&view, &visual), None);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
    assert_report_text(&shown, "Could not change the picture", &["animation.gif"]);
}

#[gpui::test]
async fn library_details_of_another_card_start_at_the_top(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    for name in ["first", "second"] {
        let card = adamantine_core::character::CharacterCard {
            name: name.to_owned(),
            first_mes: "A paragraph of the greeting.\n\n".repeat(60),
            ..Default::default()
        };
        db.insert_character(&card).expect("the card is stored");
    }
    drop(db);
    let (_window, _view, mut visual) =
        open_library(cx, launch::acquire(&Target::explicit(&dir)), WIDE_WINDOW);
    click(&mut visual, character_card("first"));
    let top = rendered(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR)
        .expect("the details show")
        .top();

    let detail = rendered(&mut visual, LIBRARY_DETAIL_SELECTOR).expect("the details show");
    visual.simulate_event(ScrollEvent {
        position: point(detail.center().x, top),
        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
        ..Default::default()
    });
    visual.run_until_parked();
    assert!(
        rendered(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR)
            .is_some_and(|button| button.top() < top),
        "the details scroll"
    );

    click(&mut visual, character_card("second"));
    assert_eq!(
        rendered(&mut visual, LIBRARY_CHANGE_PICTURE_SELECTOR).map(|button| button.top()),
        Some(top)
    );
}

#[gpui::test]
async fn system_prompt_drafts_create_validate_and_rename_in_place(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    wait_until(&mut visual, |visual| {
        rail_labels(&view, visual)[3] == "System prompts, 2"
    });
    click(&mut visual, "library-rail-system-prompt");
    click(&mut visual, LIBRARY_NEW_SELECTOR);
    let body = bounds_of(&mut visual, "system-prompt-editor-body");
    keys(&mut visual, SAVE_DRAFT_KEYS);
    wait_until(&mut visual, |visual| {
        rendered(visual, EDITOR_NAME_ERROR_SELECTOR).is_some()
    });
    assert_eq!(bounds_of(&mut visual, "system-prompt-editor-body"), body);

    click(&mut visual, EDITOR_NAME_SELECTOR);
    type_text(&mut visual, "aSSIsTANT");
    keys(&mut visual, SAVE_DRAFT_KEYS);
    wait_until(&mut visual, |visual| {
        rendered(visual, EDITOR_NAME_ERROR_SELECTOR).is_some()
    });

    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "Directions");
    click(&mut visual, "system-prompt-editor-body");
    type_text(&mut visual, "**Speak plainly.**");
    keys(&mut visual, SAVE_DRAFT_KEYS);
    wait_until(&mut visual, |visual| {
        rendered(visual, "system-prompt-editor").is_none()
    });
    let created = stored_database()
        .list_system_prompts()
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(created.name, "Directions");
    assert_eq!(created.content, "**Speak plainly.**");

    let mut db = stored_database();
    db.insert_session("plain", &Session::default(), None)
        .unwrap();
    link_prompt_for_fixture(created.id);
    click(&mut visual, LIBRARY_CLOSE_SELECTOR);
    press_library_button(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::SystemPrompt)));
    let row = system_prompt_row(created.id);
    wait_until(&mut visual, |visual| rendered(visual, row).is_some());
    click(&mut visual, row);
    keys(&mut visual, "f2");
    assert!(rendered(&mut visual, PROMPT_USAGE).is_some());
    click(&mut visual, EDITOR_NAME_SELECTOR);
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "Directions revised");
    keys(&mut visual, SAVE_DRAFT_KEYS);
    wait_until(&mut visual, |visual| {
        rendered(visual, "system-prompt-editor").is_none()
    });
    assert_eq!(
        stored_database()
            .load_system_prompt(created.id)
            .unwrap()
            .name,
        "Directions revised"
    );
    assert_eq!(
        stored_database().session_system_prompt("plain").unwrap().id,
        created.id
    );
}

const PROMPT_EDITOR: &str = "system-prompt-editor";
const PROMPT_USAGE: &str = "system-prompt-editor-usage";
const PROMPT_DELETE: &str = "library-system-prompt-delete";

fn system_prompt_row(id: Uuid) -> &'static str {
    leak(format!("library-system-prompt-{id}"))
}

#[expect(clippy::unwrap_used, reason = "test fixture must seed the prompt link")]
fn link_prompt_for_fixture(id: Uuid) {
    // Session creation only accepts built-in system prompts on this ticket's base.
    let db = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db")).unwrap();
    db.execute(
        "UPDATE sessions SET system_prompt_id = ?1",
        [id.to_string()],
    )
    .unwrap();
}

#[gpui::test]
async fn a_built_in_prompts_editor_has_no_name_field_and_says_who_a_save_changes(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    stored_database()
        .insert_session("plain", &Session::default(), None)
        .unwrap();
    link_prompt_for_fixture(ASSISTANT_SYSTEM_PROMPT_ID);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::SystemPrompt)));
    let row = system_prompt_row(ASSISTANT_SYSTEM_PROMPT_ID);
    wait_until(&mut visual, |visual| rendered(visual, row).is_some());
    click(&mut visual, row);

    keys(&mut visual, "f2");

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / System prompts / Assistant")
    );
    assert_eq!(rendered(&mut visual, EDITOR_NAME_SELECTOR), None);
    let usage = bounds_of(&mut visual, PROMPT_USAGE);
    assert!(usage.bottom() <= bounds_of(&mut visual, "system-prompt-editor-body").top());
}

#[gpui::test]
async fn system_prompt_list_filters_and_delete_relinks_plain_and_group_sessions(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let id = Uuid::new_v4();
    let other = Uuid::new_v4();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir).unwrap().database;
    db.insert_system_prompt(id, "Alpha", "**Talk.**").unwrap();
    db.insert_system_prompt(other, "Zeta", "").unwrap();
    let ada = import_card(&db, ADA_CARD);
    let bob = import_card(&db, BOB_CARD);
    db.insert_session("plain", &Session::default(), None)
        .unwrap();
    let group = Session {
        characters: vec![CharacterAttachment::new(ada), CharacterAttachment::new(bob)],
        ..Session::default()
    };
    db.insert_session("group", &group, None).unwrap();
    link_prompt_for_fixture(id);
    drop(db);
    let startup = launch::acquire(&Target::explicit(&dir));
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, leak(rail_selector(Kind::SystemPrompt)));
    wait_until(&mut visual, |visual| {
        rail_labels(&view, visual)[3] == "System prompts, 4"
    });
    let order = [
        ASSISTANT_SYSTEM_PROMPT_ID,
        ROLEPLAY_SYSTEM_PROMPT_ID,
        id,
        other,
    ]
    .map(|id| bounds_of(&mut visual, system_prompt_row(id)).top());
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(rendered(&mut visual, PROMPT_DELETE).is_none());

    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "ALP");
    assert!(rendered(&mut visual, system_prompt_row(other)).is_none());
    click(&mut visual, system_prompt_row(id));
    keys(&mut visual, "shift-f10");
    assert!(rendered(&mut visual, "row-menu").is_some());
    keys(&mut visual, "escape delete");
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Delete system prompt",
            body:
                "Delete the system prompt \"Alpha\"? Used by 2 sessions; they move to Assistant or \
                   Roleplay. This cannot be undone."
                    .into(),
        })
    );
    activate_focused(&mut visual);
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_none());
    assert!(stored_database().load_system_prompt(id).is_ok());

    click(&mut visual, PROMPT_DELETE);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, system_prompt_row(id)).is_none()
    });
    let db = stored_database();
    assert!(db.load_system_prompt(id).is_err());
    assert_eq!(
        db.session_system_prompt("plain").unwrap().id,
        ASSISTANT_SYSTEM_PROMPT_ID
    );
    assert_eq!(
        db.session_system_prompt("group").unwrap().id,
        ROLEPLAY_SYSTEM_PROMPT_ID
    );
}

#[gpui::test]
async fn system_prompt_keyboard_drafts_and_expanded_body_preserve_the_unsaved_guard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::SystemPrompt)));
    let assistant = system_prompt_row(ASSISTANT_SYSTEM_PROMPT_ID);
    wait_until(&mut visual, |visual| rendered(visual, assistant).is_some());
    click(&mut visual, assistant);
    keys(&mut visual, "f2");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / System prompts / Assistant")
    );
    assert_eq!(rendered(&mut visual, EDITOR_BACK_SELECTOR), None);
    keys(&mut visual, "escape");
    keys(&mut visual, DUPLICATE_ITEM_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / System prompts / Assistant (copy)")
    );
    assert!(rendered(&mut visual, PROMPT_USAGE).is_none());
    keys(&mut visual, "escape");
    keys(&mut visual, NEW_ITEM_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / System prompts / New system prompt")
    );
    assert!(rendered(&mut visual, PROMPT_USAGE).is_none());
    click(&mut visual, "system-prompt-editor-body");
    type_text(&mut visual, "Keep this draft.");
    keys(
        &mut visual,
        if cfg!(target_os = "macos") {
            "cmd-shift-e"
        } else {
            "ctrl-shift-e"
        },
    );
    assert!(rendered(&mut visual, EDITOR_NAME_SELECTOR).is_none());
    keys(&mut visual, "escape");
    assert!(rendered(&mut visual, EDITOR_NAME_SELECTOR).is_some());
    assert!(!guard_open(&mut visual));
    keys(&mut visual, "escape");
    assert!(guard_open(&mut visual));
}

#[gpui::test]
async fn system_prompt_shortcuts_work_from_the_filter_and_cancel_returns_to_the_list(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::SystemPrompt)));
    let assistant = system_prompt_row(ASSISTANT_SYSTEM_PROMPT_ID);
    wait_until(&mut visual, |visual| rendered(visual, assistant).is_some());
    click(&mut visual, assistant);
    click(&mut visual, LIBRARY_FILTER_SELECTOR);
    keys(&mut visual, DUPLICATE_ITEM_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / System prompts / Assistant (copy)")
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert!(!library_closed(&view, &visual));

    click(&mut visual, LIBRARY_FILTER_SELECTOR);
    keys(&mut visual, NEW_ITEM_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / System prompts / New system prompt")
    );
}

#[gpui::test]
async fn a_system_prompt_editor_asked_for_while_the_library_edits_says_why_it_did_not_open(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let shown = capture_feedback(cx);
    click(&mut visual, leak(rail_selector(Kind::SystemPrompt)));
    click(&mut visual, LIBRARY_NEW_SELECTOR);
    assert!(rendered(&mut visual, PROMPT_EDITOR).is_some());

    view.update(&mut visual, |view, cx| {
        view.open_system_prompt_editor(
            SystemPromptEditorStart::Duplicate(ASSISTANT_SYSTEM_PROMPT_ID),
            Rc::new(|_, _, _, _| panic!("nothing is saved")),
            cx,
        );
    });
    wait_until(&mut visual, |_| !shown.borrow().is_empty());

    assert_toast_text(&shown, "Could not open the system prompt editor");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / System prompts / New system prompt")
    );
}

#[gpui::test]
async fn a_stored_system_prompt_editor_asked_from_outside_is_shown_only_with_the_library_at_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (window, view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    visual.executor().forbid_parking();

    view.update(&mut visual, |view, cx| {
        view.open_system_prompt_editor(
            SystemPromptEditorStart::Stored(ROLEPLAY_SYSTEM_PROMPT_ID),
            Rc::new(|_, _, _, _| panic!("nothing is saved")),
            cx,
        );
    });
    // Each step is one task of the executor, so every state a frame could be drawn from is seen.
    let mut steps_while_waiting = 0;
    for _ in 0..WAIT_STEPS {
        let at_editor = view.read_with(&visual, |view, cx| {
            let library = view.library()?.read(cx);
            Some(library.breadcrumb(cx).is_some())
        });
        assert!(
            at_editor != Some(false),
            "the Library was shown without its editor"
        );
        if at_editor.is_some() {
            break;
        }
        steps_while_waiting += 1;
        if !visual.executor().tick() {
            std::thread::sleep(WAIT_STEP);
        }
    }

    assert!(steps_while_waiting > 0, "the editor waited for its listing");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / System prompts / Roleplay")
    );
}

#[gpui::test]
async fn a_system_prompt_editor_asked_for_a_deleted_prompt_says_it_no_longer_exists(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (window, view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    allow_library_reads(&visual);
    visual.run_until_parked();
    let shown = capture_feedback(cx);
    let open_stale = |visual: &mut VisualTestContext| {
        view.update(visual, |view, cx| {
            view.open_system_prompt_editor(
                SystemPromptEditorStart::Stored(Uuid::new_v4()),
                Rc::new(|_, _, _, _| panic!("nothing is saved")),
                cx,
            );
        });
    };

    open_stale(&mut visual);
    wait_until(&mut visual, |_| !shown.borrow().is_empty());
    assert_toast_text(&shown, "The system prompt no longer exists");

    shown.borrow_mut().clear();
    open_stale(&mut visual);
    wait_until(&mut visual, |_| !shown.borrow().is_empty());
    assert_toast_text(&shown, "The system prompt no longer exists");
    assert!(rendered(&mut visual, PROMPT_EDITOR).is_none());
}

#[gpui::test]
async fn a_system_prompt_copy_opened_from_chat_returns_its_new_id_after_save(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    stored_database()
        .update_system_prompt(ASSISTANT_SYSTEM_PROMPT_ID, "Assistant", "Stay **brief**.")
        .unwrap();
    let (window, view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    allow_library_reads(&visual);
    visual.run_until_parked();
    let saved = Rc::new(Cell::new(None));
    let result = saved.clone();
    view.update(&mut visual, |view, cx| {
        view.open_system_prompt_editor(
            SystemPromptEditorStart::Duplicate(ASSISTANT_SYSTEM_PROMPT_ID),
            Rc::new(move |_, id, _, _| result.set(Some(id))),
            cx,
        );
    });
    wait_until(&mut visual, |visual| {
        rendered(visual, PROMPT_EDITOR).is_some()
    });
    keys(&mut visual, SAVE_DRAFT_KEYS);
    wait_until(&mut visual, |_| saved.get().is_some());

    let id = saved.get().unwrap();
    let prompt = stored_database().load_system_prompt(id).unwrap();
    assert_ne!(id, ASSISTANT_SYSTEM_PROMPT_ID);
    assert_eq!(prompt.name, "Assistant (copy)");
    assert_eq!(prompt.content, "Stay **brief**.");
}

#[gpui::test]
async fn macro_draft_creates_and_edits_a_stored_macro(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, "library-rail-macro");
    click(&mut visual, LIBRARY_NEW_SELECTOR);
    type_text(&mut visual, "welcome");
    click(&mut visual, "macro-editor-template");
    type_text(&mut visual, "Welcome {{}}!");
    keys(&mut visual, SAVE_DRAFT_KEYS);

    assert!(rendered(&mut visual, "library-macro-row-welcome").is_some());
    click(&mut visual, "library-macro-row-welcome");
    keys(&mut visual, "f2");
    assert!(rendered(&mut visual, EDITOR_NAME_SELECTOR).is_some());
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "Welcome");
    keys(&mut visual, SAVE_DRAFT_KEYS);
    assert!(rendered(&mut visual, "library-macro-row-Welcome").is_some());

    let stored = stored_database().find_macro("welcome").unwrap().unwrap();
    assert_eq!(stored.name, "Welcome");
    assert_eq!(stored.template, "Welcome {{}}!");

    click(&mut visual, "library-macro-row-Welcome");
    keys(&mut visual, "f2");
    click(&mut visual, "macro-editor-arguments");
    type_text(&mut visual, "sample");
    keys(&mut visual, "escape");
    assert!(!guard_open(&mut visual));
    assert!(rendered(&mut visual, "macro-editor").is_none());
}

#[gpui::test]
async fn renaming_a_macro_onto_another_macros_name_in_any_case_is_refused_at_the_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    for (name, template) in [("greet", "Hi {{}}"), ("Translate", "Original")] {
        stored_database()
            .insert_macro(&adamantine_core::macros::Macro {
                name: name.to_owned(),
                template: template.to_owned(),
            })
            .unwrap();
    }
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, "library-rail-macro");
    click(&mut visual, "library-macro-row-greet");
    keys(&mut visual, "f2");
    assert!(rendered(&mut visual, EDITOR_NAME_SELECTOR).is_some());
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "tRANSLATE");
    let below = bounds_of(&mut visual, "macro-editor-arguments");
    keys(&mut visual, SAVE_DRAFT_KEYS);

    assert_eq!(bounds_of(&mut visual, "macro-editor-arguments"), below);
    assert!(rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_some());
    assert!(rendered(&mut visual, "macro-editor").is_some());
    let stored = |name| {
        stored_database()
            .find_macro(name)
            .unwrap()
            .map(|stored| (stored.name, stored.template))
    };
    assert_eq!(
        stored("greet"),
        Some(("greet".to_owned(), "Hi {{}}".to_owned()))
    );
    assert_eq!(
        stored("translate"),
        Some(("Translate".to_owned(), "Original".to_owned()))
    );
}

#[gpui::test]
async fn macros_list_filters_marks_invalid_templates_and_offers_keyboard_actions(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    for (name, template) in [
        ("zeta", "Last"),
        ("Alpha", "First\nSecond"),
        ("broken", "{{0}}"),
    ] {
        stored_database()
            .insert_macro(&adamantine_core::macros::Macro {
                name: name.to_owned(),
                template: template.to_owned(),
            })
            .unwrap();
    }
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    keys(
        &mut visual,
        "shift-tab down down down down down down down down down",
    );
    assert!(rendered(&mut visual, "library-macro-row-Alpha").is_some());
    assert_eq!(
        row_labels(&view, &visual),
        ["Alpha, First", "broken, {{0}}, Invalid", "zeta, Last"]
    );
    click(&mut visual, LIBRARY_FILTER_SELECTOR);
    type_text(&mut visual, "BROK");
    assert_eq!(row_labels(&view, &visual), ["broken, {{0}}, Invalid"]);
    assert!(rendered(&mut visual, "library-macro-template-error").is_some());
    click(&mut visual, "library-macro-row-broken");
    keys(&mut visual, "shift-f10");
    assert!(rendered(&mut visual, "row-menu").is_some());
    keys(&mut visual, "escape");
    assert!(rendered(&mut visual, "library-macro-row-broken").is_some());
    keys(&mut visual, "delete");
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    activate_focused(&mut visual);
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_none());
    assert!(stored_database().find_macro("broken").unwrap().is_some());
    keys(&mut visual, "delete");
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert!(rendered(&mut visual, "library-macro-row-broken").is_none());
    assert!(stored_database().find_macro("broken").unwrap().is_none());
}

#[gpui::test]
async fn macro_duplicate_opens_an_unsaved_copy_under_the_first_free_name(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let db = stored_database();
    db.insert_macro(&adamantine_core::macros::Macro {
        name: "greet".to_owned(),
        template: "Hello {{}}".to_owned(),
    })
    .unwrap();
    drop(db);
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, "library-rail-macro");
    assert!(rendered(&mut visual, "library-macro-row-greet").is_some());
    click(&mut visual, "library-macro-row-greet");
    keys(&mut visual, DUPLICATE_ITEM_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Macros / greet-copy")
    );
    assert!(
        stored_database()
            .find_macro("greet-copy")
            .unwrap()
            .is_none()
    );
    keys(&mut visual, SAVE_DRAFT_KEYS);
    assert!(rendered(&mut visual, "library-macro-row-greet-copy").is_some());

    click(&mut visual, "library-macro-row-greet");
    click(&mut visual, "library-macro-duplicate");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Macros / greet-copy-2")
    );
    keys(&mut visual, SAVE_DRAFT_KEYS);
    assert!(rendered(&mut visual, "library-macro-row-greet-copy-2").is_some());
    let stored = stored_database()
        .find_macro("greet-copy-2")
        .unwrap()
        .unwrap();
    assert_eq!(stored.template, "Hello {{}}");
}

#[gpui::test]
async fn macro_editor_refuses_invalid_values_and_previews_sample_arguments(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    stored_database()
        .insert_macro(&adamantine_core::macros::Macro {
            name: "Translate".to_owned(),
            template: "Original".to_owned(),
        })
        .unwrap();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, "library-rail-macro");
    click(&mut visual, LIBRARY_NEW_SELECTOR);
    keys(&mut visual, SAVE_DRAFT_KEYS);
    assert!(rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_some());
    type_text(&mut visual, "two words");
    keys(&mut visual, SAVE_DRAFT_KEYS);
    assert!(rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_some());
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "new-macro");

    click(&mut visual, "macro-editor-template");
    type_text(&mut visual, "Translate {{0}}.");
    assert!(rendered(&mut visual, "macro-editor-template-error").is_some());
    keys(&mut visual, SAVE_DRAFT_KEYS);
    assert!(rendered(&mut visual, "macro-editor").is_some());
    assert!(stored_database().find_macro("new-macro").unwrap().is_none());
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "# Translate *{{}}*\nfor {{char}}.");
    assert!(rendered(&mut visual, "macro-editor-template-error").is_none());

    click(&mut visual, "macro-editor-arguments");
    type_text(&mut visual, "one  two");
    let sent = "# Translate *one  two*\nfor {{char}}.";
    let preview = library(&view, &visual).read_with(&visual, |library, cx| {
        let editor = library.editor::<MacroEditor>()?;
        editor.read(cx).preview(cx)
    });
    assert_eq!(preview.as_deref(), Some(sent));
    assert!(!outlined(&mut visual, "macro-editor-preview"));
    click(&mut visual, "macro-editor-preview");
    assert!(outlined(&mut visual, "macro-editor-preview"));
    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, COPY_KEYS);
    assert_eq!(
        visual
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some(sent),
        "the preview is selectable plain text, not Markdown, with its spaces and line break"
    );

    click(&mut visual, EDITOR_NAME_SELECTOR);
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "tRANSLATE");
    keys(&mut visual, SAVE_DRAFT_KEYS);
    assert!(rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_some());
    assert_eq!(
        stored_database()
            .find_macro("Translate")
            .unwrap()
            .unwrap()
            .template,
        "Original",
    );

    click(&mut visual, "macro-editor-template");
    keys(
        &mut visual,
        if cfg!(target_os = "macos") {
            "cmd-shift-e"
        } else {
            "ctrl-shift-e"
        },
    );
    assert!(rendered(&mut visual, "macro-editor-arguments").is_none());
    keys(&mut visual, "escape");
    assert!(rendered(&mut visual, "macro-editor-arguments").is_some());
    assert!(!guard_open(&mut visual));
    keys(&mut visual, "escape");
    assert!(guard_open(&mut visual));
}

#[gpui::test]
async fn macro_detail_opens_only_allowed_links_and_the_preview_none(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    stored_database()
        .insert_macro(&adamantine_core::macros::Macro {
            name: "edit".to_owned(),
            template: "[Open](test-app://documentation)".to_owned(),
        })
        .unwrap();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let click_link = |visual: &mut VisualTestContext, selector| {
        let origin = bounds_of(visual, selector).origin;
        visual.simulate_click(origin + point(px(9.), px(9.)), Modifiers::none());
        visual.run_until_parked();
    };

    click(&mut visual, "library-rail-macro");
    assert!(rendered(&mut visual, "library-macro-row-edit").is_some());
    click_link(&mut visual, "library-macro-template");
    assert_eq!(
        visual.opened_url(),
        None,
        "the detail blocks custom schemes"
    );

    click(&mut visual, "library-macro-edit");
    click(&mut visual, "macro-editor-template");
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "[Open]({{}})");
    click(&mut visual, "macro-editor-arguments");
    type_text(&mut visual, "https://example.com/preview");
    click_link(&mut visual, "macro-editor-preview");
    assert_eq!(
        visual.opened_url(),
        None,
        "the preview is plain text, with no links"
    );
}

#[expect(clippy::unwrap_used, reason = "test fixture must seed the Macro")]
fn store_greet_macro() {
    let db = stored_database();
    db.insert_macro(&adamantine_core::macros::Macro {
        name: "Greet".to_owned(),
        template: "Hi {{1}}\nsecond line".to_owned(),
    })
    .unwrap();
}

/// Answers the save dialog Export… opened with `path`, or cancels it.
fn answer_macro_save_dialog(visual: &mut VisualTestContext, path: Option<PathBuf>) {
    assert!(visual.did_prompt_for_new_path(), "the save dialog opens");
    visual.simulate_new_path_selection(|_| path);
    settle_stored_work(visual);
}

fn assert_exported_greet(file: &std::path::Path) {
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file).expect("the file is written"))
            .expect("the file is JSON");
    assert_eq!(
        written,
        serde_json::json!({"kind": "macro", "name": "Greet", "template": "Hi {{1}}\nsecond line"})
    );
}

#[gpui::test]
async fn macro_export_in_the_detail_panel_writes_the_macro_file_and_toasts_the_path(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let revealed = Rc::new(RefCell::new(Vec::<PathBuf>::new()));
    let captured = revealed.clone();
    cx.update(|cx| {
        observe_path_reveals(cx, move |path| captured.borrow_mut().push(path.to_owned()))
    });
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    store_greet_macro();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, "library-rail-macro");
    click(&mut visual, "library-macro-row-Greet");
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = out.path().join("Greet.json");

    click(&mut visual, "library-macro-export");
    answer_macro_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_exported_greet(&file);
    assert_toast_mentions(&shown, &["Greet", &file.display().to_string()]);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, FEEDBACK_REVEAL_SELECTOR);
    assert_eq!(*revealed.borrow(), [file]);
}

#[gpui::test]
async fn exporting_a_macro_with_an_invalid_template_says_importing_the_file_is_refused(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    stored_database()
        .insert_macro(&adamantine_core::macros::Macro {
            name: "broken".to_owned(),
            template: "{{0}}".to_owned(),
        })
        .expect("the Macro is stored");
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, "library-rail-macro");
    click(&mut visual, "library-macro-row-broken");
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = out.path().join("broken.json");

    click(&mut visual, "library-macro-export");
    answer_macro_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("the file is written"))
            .expect("the file is JSON");
    assert_eq!(
        written["template"], "{{0}}",
        "the template is written as stored"
    );
    assert_toast_mentions(
        &shown,
        &[
            &file.display().to_string(),
            "importing the file is refused until the template is fixed",
        ],
    );
}

#[gpui::test]
async fn macro_export_in_the_row_menu_saves_the_macro_and_a_cancelled_dialog_writes_nothing(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    store_greet_macro();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, "library-rail-macro");
    assert!(rendered(&mut visual, "library-macro-row-Greet").is_some());
    let out = tempfile::tempdir().expect("a directory to save in");
    let file = out.path().join("Greet.json");

    right_click(&mut visual, "library-macro-row-Greet");
    press(&mut visual, "down down down");
    activate_focused(&mut visual);
    answer_macro_save_dialog(&mut visual, None);
    visual.run_until_parked();
    assert_eq!(toast_count(&mut visual), 0);
    assert!(!file.exists());

    right_click(&mut visual, "library-macro-row-Greet");
    press(&mut visual, "down down down");
    activate_focused(&mut visual);
    answer_macro_save_dialog(&mut visual, Some(file.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert_exported_greet(&file);
    assert_toast_mentions(&shown, &["Greet", &file.display().to_string()]);
}

#[gpui::test]
async fn why_a_template_cannot_be_expanded_takes_the_place_of_its_help(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, "library-rail-macro");
    click(&mut visual, LIBRARY_NEW_SELECTOR);
    let below = ["macro-editor-arguments", "macro-editor-preview"];

    for window in [(1200., 720.), (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)] {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        draw_again(&mut visual);
        replace_template(&mut visual, "Hi.");
        let places = below.map(|field| bounds_of(&mut visual, field));
        let help = bounds_of(&mut visual, "macro-editor-template-help");
        // Details appears a frame after the line that was found to be cut.
        draw_next_frame(&mut visual);
        assert_eq!(
            rendered(&mut visual, "macro-editor-template-help-details"),
            None,
            "{window:?}: the help shows whole"
        );

        replace_template(&mut visual, "Hi {{0}}.");

        let error = bounds_of(&mut visual, "macro-editor-template-error");
        assert_eq!(error.origin, help.origin, "{window:?}");
        assert!(error.top() >= bounds_of(&mut visual, "macro-editor-template").bottom());
        assert!(
            error.bottom() < places[0].top() - px(16.),
            "{window:?}: above the next field's label"
        );
        assert_eq!(rendered(&mut visual, "macro-editor-template-help"), None);
        assert_eq!(
            below.map(|field| bounds_of(&mut visual, field)),
            places,
            "{window:?}"
        );
    }
}

fn replace_template(visual: &mut VisualTestContext, text: &str) {
    click(visual, "macro-editor-template");
    keys(visual, SELECT_ALL_KEYS);
    type_text(visual, text);
}
