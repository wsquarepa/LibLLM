//! Characters and personas in the Library: the editor, how it opens, what it refuses and what
//! it stores, and deleting them with what that leaves in the chats that used them.

use std::cell::RefCell;

use adamantine_app::sessions_store;
use adamantine_core::author_note::AuthorNote;
use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::config::Config;
use adamantine_core::session::Role;
use adamantine_gui::app_view::{AppView, FeedbackText};
use adamantine_gui::chat_view::{CHOOSE_CHARACTER_SELECTOR, DOCKED_BANNER_SELECTOR};
use adamantine_gui::composer_chips::{
    CHARACTER_NEW_SELECTOR, CHIP_MENU_SELECTOR, character_edit_selector, character_option_selector,
};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, UNSAVED_DISCARD_SELECTOR};
use adamantine_gui::keyboard::{
    DUPLICATE_ITEM_KEYS, EXPAND_FIELD_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS,
};
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::character_editor::{
    CHARACTER_EDITOR_ADD_GREETING_SELECTOR, CHARACTER_EDITOR_DEPTH_ERROR_SELECTOR,
    CHARACTER_EDITOR_DEPTH_HINT_SELECTOR, CHARACTER_EDITOR_DEPTH_SELECTOR,
    CHARACTER_EDITOR_FIELDS_SELECTOR, CHARACTER_EDITOR_PICTURE_ERROR_SELECTOR,
    CHARACTER_EDITOR_PICTURE_SELECTOR, CharacterEditor, CharacterField,
    alternate_greeting_selector, remove_greeting_selector,
};
use adamantine_gui::library::editor::{
    EDITOR_CANCEL_SELECTOR, EDITOR_NAME_ERROR_SELECTOR, EDITOR_NAME_SELECTOR,
};
use adamantine_gui::library::{
    BACK_SELECTOR, CLOSE_SELECTOR, DETAIL_SELECTOR, Kind, NEW_SELECTOR, rail_selector,
};
use adamantine_gui::portrait::PortraitId;
use adamantine_gui::row_menu::ROW_MENU_SELECTOR;
use adamantine_gui::settings_modal::{DEFAULT_PERSONA_MARKER_SELECTOR, Section, section_selector};
use adamantine_gui::sidebar::SETTINGS_BUTTON_SELECTOR;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::size;
use gpui::{
    App, Entity, Focusable as _, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point, px,
};
use tokio::runtime::Runtime;

use crate::support::*;

fn ada_card() -> &'static str {
    leak(library_card(Kind::Character, ADA_NAME))
}

fn in_editor<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&CharacterEditor, &App) -> T,
) -> T {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library
            .editor::<CharacterEditor>()
            .expect("the character editor is open");
        read(editor.read(cx), cx)
    })
}

fn editor_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    library(view, visual).read_with(visual, |library, _| {
        library.editor::<CharacterEditor>().is_some()
    })
}

fn stored_card(id: &CharacterId) -> CharacterCard {
    stored_database()
        .load_character(id)
        .expect("the card is read")
}

fn stored_picture(id: &CharacterId) -> Option<Vec<u8>> {
    stored_database()
        .load_character_picture(id)
        .expect("the picture is read")
}

/// Opens the editor on Ada from her card's Edit… in the details.
fn edit_ada(visual: &mut VisualTestContext) {
    click(visual, ada_card());
    click(visual, action(Kind::Character, Act::Edit));
}

/// Scrolls the editor's page until the field named `selector` is in view, then clicks it.
fn click_in_page(visual: &mut VisualTestContext, selector: &'static str) {
    for _ in 0..40 {
        let page = bounds_of(visual, CHARACTER_EDITOR_FIELDS_SELECTOR);
        let field = bounds_of(visual, selector);
        if page.contains(&field.center()) {
            click(visual, selector);
            return;
        }
        let delta = if field.center().y > page.center().y {
            px(-80.)
        } else {
            px(80.)
        };
        visual.simulate_event(ScrollEvent {
            position: page.center(),
            delta: ScrollDelta::Pixels(point(px(0.), delta)),
            ..Default::default()
        });
        visual.run_until_parked();
    }
    panic!("{selector} never scrolled into view");
}

/// Replaces the text of the long-text field `field` with `text`.
fn write_field(visual: &mut VisualTestContext, field: CharacterField, text: &str) {
    click_in_page(visual, field.selector());
    press(visual, SELECT_ALL_KEYS);
    press(visual, "backspace");
    type_into_focus(visual, text);
}

#[gpui::test]
async fn a_character_is_edited_and_saved_entirely_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ada = character_id(ADA_NAME);

    // From the filter, past Import… and New, to the grid, whose cursor starts on Ada.
    press(&mut visual, "tab tab tab f2");

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / Ada Lovelace")
    );
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor
            .value(CharacterField::About, cx)),
        "A **pioneer** of computing."
    );
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor
            .value(CharacterField::FirstMessage, cx)),
        "Good day. Shall we *compute*?"
    );
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "Ada King");
    assert_eq!(
        editor_name(&view, &visual),
        "Ada King",
        "F2 puts the focus in Name"
    );

    press(&mut visual, "tab");
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(
        &mut visual,
        "Countess of Lovelace, who wrote the first program.",
    );
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor
            .value(CharacterField::About, cx)),
        "Countess of Lovelace, who wrote the first program."
    );

    press(&mut visual, EXPAND_FIELD_KEYS);
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor.expanded_field(cx)),
        Some(CharacterField::About)
    );
    press(&mut visual, "escape");
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor.expanded_field(cx)),
        None
    );
    assert!(editor_open(&view, &visual), "Esc returns to the form");

    // Past About's Expand, to Description.
    press(&mut visual, "tab tab");
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "{{char}} writes programs.");
    save(&mut visual);

    assert!(!editor_open(&view, &visual));
    let stored = stored_card(&ada);
    assert_eq!(stored.name, "Ada King");
    assert_eq!(
        stored.about(),
        Some("Countess of Lovelace, who wrote the first program.")
    );
    assert_eq!(stored.description, "{{char}} writes programs.");
    assert_eq!(stored.first_mes, "Good day. Shall we *compute*?");
    assert_eq!(
        card_labels(&view, &visual),
        [
            "Ada King, Used by 2 sessions",
            "Bob Builder, Used by no sessions"
        ]
    );
}

#[gpui::test]
async fn saving_a_character_deleted_meanwhile_says_so_without_its_id(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ada = character_id(ADA_NAME);
    edit_ada(&mut visual);
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute(
            "UPDATE characters SET deleted_at = 'then' WHERE id = ?1",
            [ada.to_string()],
        )
        .expect("Ada is deleted");

    write_field(&mut visual, CharacterField::Description, "Changed.");
    save(&mut visual);

    assert!(editor_open(&view, &visual), "the draft is kept");
    assert_eq!(
        editor_error(&view, &visual).as_deref(),
        Some("this character no longer exists, so the changes cannot be saved to it")
    );
}

#[gpui::test]
async fn a_renamed_character_keeps_its_sessions_whose_rows_show_the_new_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, session) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ada = character_id(ADA_NAME);
    assert_eq!(listed_names(&view, &visual), [ADA_NAME, ADA_NAME]);

    edit_ada(&mut visual);
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "Countess Ada");
    save(&mut visual);

    wait_until(&mut visual, |visual| {
        listed_names(&view, visual) == ["Countess Ada", "Countess Ada"]
    });
    let sessions = stored_sessions();
    assert!(
        sessions
            .iter()
            .all(|summary| summary.character_id.as_ref() == Some(&ada)),
        "{sessions:?}"
    );
    assert!(sessions.iter().any(|summary| summary.id == session));
}

#[gpui::test]
async fn the_editor_opens_from_the_details_and_from_the_cards_menu(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let breadcrumb = Some("Library / Characters / Ada Lovelace".to_owned());

    edit_ada(&mut visual);
    assert_eq!(editor_breadcrumb(&view, &visual), breadcrumb, "Edit…");
    press(&mut visual, "escape");
    assert!(!editor_open(&view, &visual));

    right_click(&mut visual, ada_card());
    assert!(rendered(&mut visual, ROW_MENU_SELECTOR).is_some());
    press(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual),
        breadcrumb,
        "the pointer's menu"
    );
    press(&mut visual, "escape");

    click(&mut visual, ada_card());
    press(&mut visual, "shift-f10");
    assert!(rendered(&mut visual, ROW_MENU_SELECTOR).is_some());
    press(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual),
        breadcrumb,
        "the keyboard's menu"
    );
}

#[gpui::test]
async fn a_cards_menu_opened_by_key_opens_at_the_cards_corner(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let bob_card = leak(library_card(Kind::Character, BOB_NAME));
    click(&mut visual, bob_card);
    let card = rendered(&mut visual, bob_card).expect("Bob's card is drawn");

    press(&mut visual, "shift-f10");

    let menu = rendered(&mut visual, ROW_MENU_SELECTOR).expect("the menu opens");
    assert_eq!(
        (menu.origin.x, menu.origin.y),
        (card.origin.x, card.origin.y),
        "card {card:?}, menu {menu:?}"
    );
}

/// A menu drawn under the Library would still take clicks, so what is painted is checked.
#[gpui::test]
async fn a_cards_menu_is_painted_over_the_library(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    right_click(&mut visual, ada_card());

    let menu = bounds_of(&mut visual, ROW_MENU_SELECTOR);
    let (menu, covering) = visual.update(|window, _| {
        let menu = menu.scale(window.scale_factor());
        let quads = window.painted_quads().into_iter().map(|quad| quad.bounds);
        let covering: Vec<_> = quads.filter(|quad| quad.union(&menu) == *quad).collect();
        (menu, covering)
    });
    assert_eq!(covering.last(), Some(&menu), "{covering:?}");
}

#[gpui::test]
async fn an_empty_or_taken_name_is_refused_at_the_name_field(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ada = character_id(ADA_NAME);
    edit_ada(&mut visual);

    press(&mut visual, SELECT_ALL_KEYS);
    press(&mut visual, "backspace");
    save(&mut visual);
    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("Name is required")
    );
    assert!(rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_some());

    type_into_focus(&mut visual, "bob builder");
    assert_eq!(name_error(&view, &visual), None, "typing clears the error");
    save(&mut visual);
    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("A character named Bob Builder already exists")
    );
    assert!(editor_open(&view, &visual));
    assert_eq!(stored_card(&ada).name, ADA_NAME);

    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "ADA LOVELACE");
    save(&mut visual);
    assert!(!editor_open(&view, &visual), "its own name in another case");
    assert_eq!(stored_card(&ada).name, "ADA LOVELACE");
}

#[gpui::test]
async fn every_way_out_of_a_changed_character_draft_asks_first(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ada = character_id(ADA_NAME);

    for route in [Route::Cancel, Route::Escape, Route::CloseButton] {
        edit_ada(&mut visual);
        write_field(&mut visual, CharacterField::Personality, "Curious.");

        take_route(&mut visual, route, EDITOR_CANCEL_SELECTOR);
        assert!(guard_open(&mut visual), "{route:?}");
        press(&mut visual, "escape");
        assert!(!guard_open(&mut visual), "{route:?}");
        assert_eq!(
            in_editor(&view, &visual, |editor, cx| editor
                .value(CharacterField::Personality, cx)),
            "Curious.",
            "{route:?}"
        );

        take_route(&mut visual, route, EDITOR_CANCEL_SELECTOR);
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert_eq!(stored_card(&ada).personality, "", "{route:?}");
        if matches!(route, Route::CloseButton) {
            assert!(library_closed(&view, &visual));
            press_library_button(&mut visual);
        } else {
            assert!(!editor_open(&view, &visual), "{route:?}");
        }
    }
}

#[gpui::test]
async fn a_picture_changed_in_the_editor_is_stored_only_by_a_save(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ada = character_id(ADA_NAME);
    let picture = data_dir.path().join("ada.png");
    std::fs::write(
        &picture,
        include_bytes!("../../../cli/tests/fixtures/ada-card.png"),
    )
    .expect("the picture file is written");
    let choose = |visual: &mut VisualTestContext, path: &std::path::Path| {
        click(visual, CHARACTER_EDITOR_PICTURE_SELECTOR);
        assert!(visual.did_prompt_for_paths(), "the file dialog opens");
        let path = path.to_path_buf();
        visual.simulate_path_prompt_response(move |_| Some(vec![path]));
        settle_stored_work(visual);
    };
    let draft_picture = |view: &Entity<AppView>, visual: &VisualTestContext| {
        in_editor(view, visual, |editor, _| {
            editor.picture().map(|image| image.bytes.clone())
        })
    };
    let grid_picture = |view: &Entity<AppView>, visual: &VisualTestContext| {
        library(view, visual).read_with(visual, |library, _| {
            library
                .picture(&PortraitId::Character(character_id(ADA_NAME)))
                .map(|image| image.bytes.clone())
        })
    };

    edit_ada(&mut visual);
    choose(&mut visual, &picture);
    wait_until(&mut visual, |visual| draft_picture(&view, visual).is_some());
    assert_eq!(
        stored_picture(&ada),
        None,
        "nothing is stored before a save"
    );

    press(&mut visual, "escape");
    assert!(guard_open(&mut visual), "a new picture changes the draft");
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert_eq!(stored_picture(&ada), None, "Discard drops the picture");
    assert_eq!(grid_picture(&view, &visual), None);

    edit_ada(&mut visual);
    let rejected = data_dir.path().join("notes.png");
    std::fs::write(&rejected, b"not a picture").expect("the file is written");
    choose(&mut visual, &rejected);
    wait_until(&mut visual, |visual| {
        in_editor(&view, visual, |editor, _| editor.picture_error().is_some())
    });
    assert_eq!(
        in_editor(&view, &visual, |editor, _| editor
            .picture_error()
            .map(str::to_owned))
        .as_deref(),
        Some("Could not use notes.png: this is not a PNG, JPEG, or WebP picture.")
    );
    assert!(rendered(&mut visual, CHARACTER_EDITOR_PICTURE_ERROR_SELECTOR).is_some());

    choose(&mut visual, &picture);
    wait_until(&mut visual, |visual| draft_picture(&view, visual).is_some());
    save(&mut visual);
    assert!(!editor_open(&view, &visual));
    let stored = stored_picture(&ada).expect("Save stores the picture");
    wait_until(&mut visual, |visual| grid_picture(&view, visual).is_some());
    assert_eq!(grid_picture(&view, &visual), Some(stored));
}

#[gpui::test]
async fn a_picture_chosen_for_a_closed_draft_reaches_no_other_draft(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let picture = data_dir.path().join("ada.png");
    std::fs::write(
        &picture,
        include_bytes!("../../../cli/tests/fixtures/ada-card.png"),
    )
    .expect("the picture file is written");

    edit_ada(&mut visual);
    click(&mut visual, CHARACTER_EDITOR_PICTURE_SELECTOR);
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert!(!editor_open(&view, &visual));
    click(&mut visual, leak(library_card(Kind::Character, BOB_NAME)));
    click(&mut visual, action(Kind::Character, Act::Edit));
    assert!(editor_open(&view, &visual));

    visual.simulate_path_prompt_response(move |_| Some(vec![picture]));
    // A dropped picture leaves nothing to wait for, so this gives the read of the small fixture
    // far longer than it takes, as the other picture tests measure it.
    visual.executor().allow_parking();
    for _ in 0..STALE_PICTURE_POLLS {
        visual.run_until_parked();
        assert_eq!(editor_name(&view, &visual), BOB_NAME);
        assert_eq!(
            in_editor(&view, &visual, |editor, _| (
                editor.picture().is_some(),
                editor.picture_error().is_some(),
            )),
            (false, false),
            "Ada's picture stays out of Bob's draft"
        );
        std::thread::sleep(WAIT_STEP);
    }
    press(&mut visual, "escape");
    assert!(!editor_open(&view, &visual), "Bob's draft is unchanged");
}

#[gpui::test]
async fn the_authors_note_keeps_its_depth_and_blank_text_is_no_note(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ada = character_id(ADA_NAME);
    let depth_error = |view: &Entity<AppView>, visual: &VisualTestContext| {
        in_editor(view, visual, |editor, cx| editor.depth_error(cx))
    };

    edit_ada(&mut visual);
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor.depth(cx)),
        "4",
        "a card without a note starts at the default depth"
    );
    write_field(&mut visual, CharacterField::AuthorsNote, "Stay formal.");
    click_in_page(&mut visual, CHARACTER_EDITOR_DEPTH_SELECTOR);
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "1000");
    assert_eq!(
        depth_error(&view, &visual).as_deref(),
        Some("Enter a whole number from 0 to 999")
    );
    save(&mut visual);
    assert!(
        editor_open(&view, &visual),
        "a depth out of range is not saved"
    );
    assert_eq!(stored_card(&ada).author_note, None);

    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "0");
    assert_eq!(depth_error(&view, &visual), None);
    save(&mut visual);
    assert!(!editor_open(&view, &visual));
    assert_eq!(
        stored_card(&ada).author_note,
        Some(AuthorNote {
            text: "Stay formal.".to_owned(),
            depth: 0,
        })
    );

    edit_ada(&mut visual);
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor.depth(cx)),
        "0"
    );
    write_field(&mut visual, CharacterField::AuthorsNote, "  ");
    save(&mut visual);
    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_card(&ada).author_note, None, "blank text is no note");
}

fn alternate_greetings(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    in_editor(view, visual, |editor, cx| editor.alternate_greetings(cx))
}

/// Adds an alternate greeting with Add alternate greeting, which puts the focus in it, and types `text`.
fn add_greeting(visual: &mut VisualTestContext, text: &str) {
    click_in_page(visual, CHARACTER_EDITOR_ADD_GREETING_SELECTOR);
    type_into_focus(visual, text);
}

#[gpui::test]
async fn alternate_greetings_are_added_reordered_by_keyboard_removed_and_saved_without_blank_rows(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ada = character_id(ADA_NAME);

    edit_ada(&mut visual);
    assert!(alternate_greetings(&view, &visual).is_empty());
    let add = bounds_of(&mut visual, CHARACTER_EDITOR_ADD_GREETING_SELECTOR);
    let field = bounds_of(&mut visual, CharacterField::FirstMessage.selector());
    assert!(
        add.size.width < field.size.width / 2.,
        "the add button is as wide as its own label: {add:?}"
    );
    add_greeting(&mut visual, "Hello.");
    add_greeting(&mut visual, "Welcome back.");
    add_greeting(&mut visual, " ");
    add_greeting(&mut visual, "Hi.");
    assert_eq!(
        alternate_greetings(&view, &visual),
        ["Hello.", "Welcome back.", " ", "Hi."]
    );

    click_in_page(&mut visual, leak(alternate_greeting_selector(1)));
    press(&mut visual, "alt-up");
    assert_eq!(
        alternate_greetings(&view, &visual),
        ["Welcome back.", "Hello.", " ", "Hi."]
    );
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor
            .alternate_greeting_labels(cx)),
        [
            "Alternate greeting 1",
            "Alternate greeting 2",
            "Alternate greeting 3",
            "Alternate greeting 4"
        ]
    );
    assert!(rendered(&mut visual, "Moved to position 1 of 4").is_some());
    press(&mut visual, "alt-down alt-down");
    assert_eq!(
        alternate_greetings(&view, &visual),
        ["Hello.", " ", "Welcome back.", "Hi."],
        "the focus follows the moved greeting"
    );
    assert!(rendered(&mut visual, "Moved to position 3 of 4").is_some());

    press(&mut visual, EXPAND_FIELD_KEYS);
    assert!(
        rendered(&mut visual, CHARACTER_EDITOR_FIELDS_SELECTOR).is_none(),
        "the expanded greeting fills the editor"
    );
    press(&mut visual, "escape");
    assert!(rendered(&mut visual, CHARACTER_EDITOR_FIELDS_SELECTOR).is_some());

    click_in_page(&mut visual, leak(remove_greeting_selector(0)));
    assert_eq!(
        alternate_greetings(&view, &visual),
        [" ", "Welcome back.", "Hi."]
    );
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor
            .alternate_greeting_labels(cx)),
        [
            "Alternate greeting 1",
            "Alternate greeting 2",
            "Alternate greeting 3"
        ],
        "every row is labelled with its position, which follows a removal"
    );
    assert!(rendered(&mut visual, "character-editor-alternate-greeting-2-text").is_some());
    assert!(rendered(&mut visual, "character-editor-alternate-greeting-3-text").is_none());
    save(&mut visual);

    assert!(!editor_open(&view, &visual));
    assert_eq!(
        stored_card(&ada).alternate_greetings,
        ["Welcome back.", "Hi."],
        "the blank greeting is dropped"
    );
}

#[gpui::test]
async fn removing_a_greeting_puts_the_focus_in_the_next_row_else_the_one_before_else_add(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    edit_ada(&mut visual);
    for text in ["A", "B", "C"] {
        add_greeting(&mut visual, text);
    }

    click_in_page(&mut visual, leak(remove_greeting_selector(1)));
    type_into_focus(&mut visual, "x");
    let greetings = alternate_greetings(&view, &visual);
    assert_eq!(greetings[0], "A");
    assert!(
        greetings[1].contains('x'),
        "C took B's place: {greetings:?}"
    );

    click_in_page(&mut visual, leak(remove_greeting_selector(1)));
    type_into_focus(&mut visual, "y");
    let greetings = alternate_greetings(&view, &visual);
    assert_eq!(greetings.len(), 1);
    assert!(
        greetings[0].contains('y'),
        "the last row's removal goes back: {greetings:?}"
    );

    click_in_page(&mut visual, leak(remove_greeting_selector(0)));
    activate_focused(&mut visual);
    assert_eq!(
        alternate_greetings(&view, &visual),
        [""],
        "the focus is on Add alternate greeting"
    );
}

fn stored_names() -> Vec<String> {
    stored_database()
        .list_characters()
        .expect("the cards are listed")
        .into_iter()
        .map(|(_, name)| name)
        .collect()
}

fn stored_named(name: &str) -> Option<CharacterId> {
    stored_database()
        .find_character(name)
        .expect("the cards are read")
        .map(|(id, _)| id)
}

#[gpui::test]
async fn a_character_is_created_and_saved_entirely_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    // From the filter, past Import… and New, to the grid.
    press(&mut visual, "tab tab tab");
    press(&mut visual, NEW_ITEM_KEYS);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / New character")
    );
    assert_eq!(
        stored_names(),
        [ADA_NAME, BOB_NAME],
        "nothing is stored yet"
    );
    type_into_focus(&mut visual, "Grace Hopper");
    assert_eq!(
        editor_name(&view, &visual),
        "Grace Hopper",
        "New puts the focus in Name"
    );
    press(&mut visual, "tab");
    type_into_focus(&mut visual, "Admiral of the compiler.");
    save(&mut visual);

    assert!(!editor_open(&view, &visual));
    let grace = stored_named("Grace Hopper").expect("Save stores the character");
    let stored = stored_card(&grace);
    assert_eq!(stored.about(), Some("Admiral of the compiler."));
    assert_eq!(stored_picture(&grace), None);
    assert_eq!(
        card_labels(&view, &visual),
        [
            "Ada Lovelace, Used by 2 sessions",
            "Bob Builder, Used by no sessions",
            "Grace Hopper, Used by no sessions"
        ]
    );
    assert_eq!(
        library(&view, &visual)
            .read_with(&visual, |library, _| library.selected_portrait().cloned()),
        Some(PortraitId::Character(grace)),
        "the cursor is on the new card"
    );
}

#[gpui::test]
async fn abandoning_a_new_character_draft_stores_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, NEW_SELECTOR);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / New character")
    );
    press(&mut visual, "escape");
    assert!(
        !editor_open(&view, &visual),
        "an untouched draft closes at once"
    );

    for route in [Route::Cancel, Route::Escape] {
        click(&mut visual, NEW_SELECTOR);
        type_into_focus(&mut visual, "Grace Hopper");
        take_route(&mut visual, route, EDITOR_CANCEL_SELECTOR);
        assert!(guard_open(&mut visual), "{route:?}");
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert!(!editor_open(&view, &visual), "{route:?}");
        assert_eq!(stored_names(), [ADA_NAME, BOB_NAME], "{route:?}");
    }
    assert_eq!(card_labels(&view, &visual).len(), 2);
}

#[gpui::test]
async fn new_in_an_empty_characters_list_opens_an_unsaved_draft(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, view, mut visual) = open_library(cx, plaintext_startup(), WIDE_WINDOW);

    click(&mut visual, NEW_SELECTOR);
    assert!(editor_open(&view, &visual));
    type_into_focus(&mut visual, "Grace Hopper");
    save(&mut visual);

    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_names(), ["Grace Hopper"]);
    assert_eq!(
        card_labels(&view, &visual),
        ["Grace Hopper, Used by no sessions"]
    );
}

#[gpui::test]
async fn a_new_character_is_refused_an_empty_or_taken_name(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);

    click(&mut visual, NEW_SELECTOR);
    save(&mut visual);
    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("Name is required")
    );
    type_into_focus(&mut visual, "ada lovelace");
    save(&mut visual);
    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("A character named Ada Lovelace already exists")
    );
    assert!(editor_open(&view, &visual));
    assert_eq!(stored_names(), [ADA_NAME, BOB_NAME]);
}

#[gpui::test]
async fn a_duplicate_opens_as_an_unsaved_copy_of_every_field_and_the_picture(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let ada = {
        let db = stored_database();
        let ada = db
            .find_character(ADA_NAME)
            .expect("read")
            .expect("stored")
            .0;
        db.set_character_picture(&ada, ADA_PICTURE)
            .expect("the picture is stored");
        ada
    };
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let copy_breadcrumb = |name: &str| Some(format!("Library / Characters / {name}"));

    click(&mut visual, ada_card());
    click(&mut visual, action(Kind::Character, Act::Duplicate));

    assert_eq!(
        editor_breadcrumb(&view, &visual),
        copy_breadcrumb("Ada Lovelace (copy)")
    );
    assert_eq!(editor_name(&view, &visual), "Ada Lovelace (copy)");
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| (
            editor.value(CharacterField::About, cx),
            editor.value(CharacterField::Description, cx),
            editor.value(CharacterField::FirstMessage, cx),
            editor.picture().is_some(),
        )),
        (
            "A **pioneer** of computing.".to_owned(),
            "The model-facing definition.".to_owned(),
            "Good day. Shall we *compute*?".to_owned(),
            true,
        )
    );
    assert_eq!(
        stored_names(),
        [ADA_NAME, BOB_NAME],
        "nothing is stored yet"
    );
    press(&mut visual, "escape");
    assert!(
        !editor_open(&view, &visual),
        "an untouched copy closes at once"
    );
    assert_eq!(stored_names(), [ADA_NAME, BOB_NAME]);

    // Ctrl/Cmd+D from the grid, then the cursor's card is copied again under the next free name.
    click(&mut visual, ada_card());
    press(&mut visual, DUPLICATE_ITEM_KEYS);
    save(&mut visual);
    assert!(!editor_open(&view, &visual));
    let first = stored_named("Ada Lovelace (copy)").expect("the copy is stored");
    assert_ne!(first, ada);
    assert_eq!(
        stored_card(&first).description,
        "The model-facing definition."
    );
    assert_eq!(
        stored_picture(&first),
        stored_picture(&ada),
        "the copy has the picture"
    );

    click(&mut visual, ada_card());
    press(&mut visual, DUPLICATE_ITEM_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual),
        copy_breadcrumb("Ada Lovelace (copy 2)")
    );
    press(&mut visual, "escape");

    // The card's menu offers it too, below Edit….
    right_click(&mut visual, leak(library_card(Kind::Character, BOB_NAME)));
    press(&mut visual, "down down");
    activate_focused(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual),
        copy_breadcrumb("Bob Builder (copy)")
    );
    assert_eq!(stored_names().len(), 3);
}

fn questions(shown: &RefCell<Vec<FeedbackText>>) -> Vec<(&'static str, String)> {
    shown
        .borrow()
        .iter()
        .filter_map(|text| match text {
            FeedbackText::Question { title, body } => Some((*title, body.to_string())),
            _ => None,
        })
        .collect()
}

#[gpui::test]
async fn deleting_a_character_asks_with_its_chats_and_enter_answers_cancel(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    let ada = character_id(ADA_NAME);
    let question = (
        "Delete character",
        "Delete the character \"Ada Lovelace\" and its picture? 2 sessions use it and keep their \
         messages. This cannot be undone."
            .to_owned(),
    );
    click(&mut visual, ada_card());

    press(&mut visual, "delete");

    assert_eq!(questions(&shown), std::slice::from_ref(&question));
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        stored_card(&ada).description,
        "The model-facing definition.",
        "Cancel has the focus"
    );

    right_click(&mut visual, ada_card());
    press(&mut visual, "down down down");
    activate_focused(&mut visual);
    assert_eq!(questions(&shown), [question.clone(), question.clone()]);
    press(&mut visual, "escape");

    click(&mut visual, action(Kind::Character, Act::Delete));
    assert_eq!(questions(&shown).len(), 3);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(
        card_labels(&view, &visual),
        ["Bob Builder, Used by no sessions"]
    );
    assert_eq!(stored_card(&ada).name, ADA_NAME);
    assert_eq!(stored_card(&ada).description, "");
    assert_eq!(stored_picture(&ada), None);
    assert_eq!(
        stored_database()
            .find_character(ADA_NAME)
            .expect("looked up"),
        None
    );
    assert!(!library_closed(&view, &visual));
}

#[gpui::test]
async fn deleting_from_the_narrow_card_details_returns_to_the_grid_or_the_emptied_library(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, NARROW_WINDOW);
    let shown = library(&view, &visual);
    click(&mut visual, ada_card());
    press_enter(&mut visual);
    visual.run_until_parked();
    assert!(rendered(&mut visual, BACK_SELECTOR).is_some());

    click(&mut visual, action(Kind::Character, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    settle_stored_work(&mut visual);

    assert_eq!(rendered(&mut visual, DETAIL_SELECTOR), None);
    assert_eq!(
        card_labels(&view, &visual),
        ["Bob Builder, Used by no sessions"]
    );
    press_enter(&mut visual);
    visual.run_until_parked();
    assert!(
        rendered(&mut visual, BACK_SELECTOR).is_some(),
        "the grid has the focus, so Enter opens the details of the card left"
    );
    assert_eq!(
        shown.read_with(&visual, |library, _| library.selected_portrait().cloned()),
        Some(PortraitId::Character(character_id(BOB_NAME)))
    );

    click(&mut visual, BACK_SELECTOR);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    click(&mut visual, leak(library_card(Kind::Persona, CHARLES_NAME)));
    press_enter(&mut visual);
    visual.run_until_parked();
    assert!(rendered(&mut visual, BACK_SELECTOR).is_some());
    click(&mut visual, action(Kind::Persona, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    settle_stored_work(&mut visual);

    assert_eq!(rendered(&mut visual, DETAIL_SELECTOR), None);
    assert!(card_labels(&view, &visual).is_empty());
    assert!(
        visual.update(|window, cx| shown.read(cx).focus_handle(cx).is_focused(window)),
        "the emptied kind leaves the focus on the Library"
    );
}

#[gpui::test]
async fn deleting_the_default_persona_keeps_its_chat_link_and_clears_the_config(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, _) = library_startup();
    let charles = persona_id(CHARLES_NAME);
    adamantine_config::save(&Config {
        default_persona: Some(charles.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    click(&mut visual, leak(library_card(Kind::Persona, CHARLES_NAME)));

    press(&mut visual, "delete");

    assert_eq!(
        questions(&shown),
        [(
            "Delete persona",
            "Delete the persona \"Charles\" and its picture? 1 session uses it and keeps the name. \
             It is also the default persona for new sessions. This cannot be undone."
                .to_owned()
        )]
    );
    activate_focused(&mut visual);
    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert!(
        stored_database()
            .find_persona(CHARLES_NAME)
            .expect("read")
            .is_some()
    );

    click(&mut visual, action(Kind::Persona, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert!(card_labels(&view, &visual).is_empty());
    assert!(
        stored_database()
            .find_persona(CHARLES_NAME)
            .expect("read")
            .is_none()
    );
    assert!(stored_sessions().iter().any(|summary| {
        sessions_store::open_session(&stored_database(), &summary.id)
            .expect("opens")
            .persona
            .as_ref()
            == Some(&charles)
    }));
    assert_eq!(saved_config().default_persona, None);
}

#[gpui::test]
async fn settings_shows_no_default_persona_once_the_default_is_deleted(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let charles = persona_id(CHARLES_NAME);
    adamantine_config::save(&Config {
        default_persona: Some(charles.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    open_settings_at(&mut visual, Section::General);
    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.chosen_default_persona(cx)),
        Some(Some(charles))
    );
    press(&mut visual, "escape");

    press_library_button(&mut visual);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    click(&mut visual, leak(library_card(Kind::Persona, CHARLES_NAME)));
    click(&mut visual, action(Kind::Persona, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    settle_stored_work(&mut visual);
    click(&mut visual, CLOSE_SELECTOR);
    assert!(library_closed(&view, &visual));
    click(&mut visual, SETTINGS_BUTTON_SELECTOR);
    click(&mut visual, section_selector(Section::General));

    assert!(rendered(&mut visual, DEFAULT_PERSONA_MARKER_SELECTOR).is_none());
    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.chosen_default_persona(cx)),
        Some(None)
    );
}

#[gpui::test]
async fn a_chat_whose_character_is_deleted_refuses_to_send_until_another_is_chosen(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    assert_eq!(rendered(&mut visual, CHOOSE_CHARACTER_SELECTOR), None);
    press_library_button(&mut visual);
    click(&mut visual, ada_card());
    click(&mut visual, action(Kind::Character, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    click(&mut visual, CLOSE_SELECTOR);
    assert!(library_closed(&view, &visual));

    assert!(rendered(&mut visual, DOCKED_BANNER_SELECTOR).is_some());
    assert!(rendered(&mut visual, CHOOSE_CHARACTER_SELECTOR).is_some());
    let greeter = chat_value(&view, &visual, |chat, _| {
        chat.shown()
            .map(|shown| shown.authors.author(Role::Assistant, None).name.to_owned())
    });
    assert_eq!(
        greeter.as_deref(),
        Some(ADA_NAME),
        "the messages keep her name"
    );
    type_message(&mut visual, "Still there?");
    press_enter(&mut visual);
    assert!(completion_prompts(&runtime, &server).is_empty());
    assert_eq!(composer_text(&view, &visual), "Still there?");

    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);
    assert!(replacement_open(&view, &visual));
    click(&mut visual, leak(character_option(BOB_NAME)));

    assert_eq!(rendered(&mut visual, CHOOSE_CHARACTER_SELECTOR), None);
    focus_composer(&mut visual);
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(completion_prompts(&runtime, &server).len(), 1);
}

#[gpui::test]
async fn a_character_edited_in_the_library_applies_to_the_open_chat_from_the_next_turn(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_chosen_roles(&[], Some(ADA_NAME), None);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    let ada = character_id(ADA_NAME);
    send_message(&view, &mut visual, "Hello");

    allow_library_reads(&visual);
    press_library_button(&mut visual);
    edit_ada(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / Ada Lovelace")
    );
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "Ada King");
    save(&mut visual);
    click(&mut visual, CLOSE_SELECTOR);

    assert!(library_closed(&view, &visual));
    assert_eq!(stored_card(&ada).name, "Ada King");
    assert_eq!(
        chat_value(&view, &visual, |chat, cx| chat.message_header(1, cx))
            .map(|header| header.name)
            .as_deref(),
        Some("Ada King"),
        "the open chat's reply header follows the rename"
    );
    send_message(&view, &mut visual, "Again");
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 2);
    assert!(!prompts[0].contains("Ada King"), "{}", prompts[0]);
    assert!(
        prompts[1].contains("Ada King is a mathematician"),
        "the saved card is read for the next turn: {}",
        prompts[1]
    );
}

#[gpui::test]
async fn a_character_menu_row_has_edit_and_the_menu_ends_in_new_both_reached_by_keyboard(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_deleted_character(&[], None);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    allow_library_reads(&visual);
    let bob = character_id(BOB_NAME);

    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);
    assert!(rendered(&mut visual, leak(character_edit_selector(bob.uuid()))).is_some());
    let new = rendered(&mut visual, CHARACTER_NEW_SELECTOR).expect("New renders");
    let menu = rendered(&mut visual, CHIP_MENU_SELECTOR).expect("the menu renders");
    assert!(menu.contains(&new.bottom_right()), "{new:?} in {menu:?}");

    // Past Edit of Bob, the filter having the focus first.
    press(&mut visual, "tab tab");
    activate_focused(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / New character")
    );
    type_into_focus(&mut visual, "Grace Hopper");
    save(&mut visual);

    assert!(library_closed(&view, &visual));
    let grace = stored_named("Grace Hopper").expect("Save stores the character");
    assert_eq!(stored_card(&grace).name, "Grace Hopper");
    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);
    assert!(rendered(&mut visual, leak(character_option("Grace Hopper"))).is_some());
}

#[gpui::test]
async fn editing_a_character_from_the_replacement_menu_opens_on_its_stored_picture(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_deleted_character(&[], None);
    let bob = character_id(BOB_NAME);
    stored_database()
        .set_character_picture(&bob, ADA_PICTURE)
        .expect("the picture is stored");
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    allow_library_reads(&visual);

    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);
    click(&mut visual, leak(character_edit_selector(bob.uuid())));

    assert!(
        in_editor(&view, &visual, |editor, _| editor.picture().is_some()),
        "the Library was closed, so the editor must read the picture itself"
    );
}

#[gpui::test]
async fn a_deleted_character_is_no_row_to_edit_and_the_banners_menu_keeps_edit_and_new(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    let (ada, bob) = (character_id(ADA_NAME), character_id(BOB_NAME));
    press_library_button(&mut visual);
    click(&mut visual, ada_card());
    click(&mut visual, action(Kind::Character, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    click(&mut visual, CLOSE_SELECTOR);
    assert!(library_closed(&view, &visual));

    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);

    assert!(replacement_open(&view, &visual));
    assert!(rendered(&mut visual, CHARACTER_NEW_SELECTOR).is_some());
    assert!(rendered(&mut visual, leak(character_edit_selector(bob.uuid()))).is_some());
    assert!(
        rendered(&mut visual, leak(character_edit_selector(ada.uuid()))).is_none(),
        "a deleted card is not offered Edit"
    );
    assert!(rendered(&mut visual, leak(character_option_selector(ada.uuid()))).is_none());
}

#[gpui::test]
async fn a_depth_that_cannot_be_read_takes_the_place_of_its_hint_and_save_goes_to_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    edit_ada(&mut visual);

    for window in [(1200., 720.), (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)] {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        draw_again(&mut visual);
        click_in_page(&mut visual, CHARACTER_EDITOR_DEPTH_SELECTOR);
        press(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, "4");
        let field = bounds_of(&mut visual, CHARACTER_EDITOR_DEPTH_SELECTOR);
        let hint = bounds_of(&mut visual, CHARACTER_EDITOR_DEPTH_HINT_SELECTOR);

        press(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, "abc");

        assert!(rendered(&mut visual, CHARACTER_EDITOR_DEPTH_HINT_SELECTOR).is_none());
        let error = bounds_of(&mut visual, CHARACTER_EDITOR_DEPTH_ERROR_SELECTOR);
        assert_eq!(error.left(), hint.left(), "{window:?}");
        assert_eq!(error.size.height, hint.size.height, "{window:?}: one line");
        assert!(error.right() <= px(window.0), "{window:?}: {error:?}");
        assert_eq!(
            bounds_of(&mut visual, CHARACTER_EDITOR_DEPTH_SELECTOR),
            field,
            "{window:?}: nothing moves"
        );

        let page = bounds_of(&mut visual, CHARACTER_EDITOR_FIELDS_SELECTOR);
        visual.simulate_event(ScrollEvent {
            position: page.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(10000.))),
            ..Default::default()
        });
        visual.run_until_parked();
        click(&mut visual, EDITOR_NAME_SELECTOR);
        press(&mut visual, SAVE_DRAFT_KEYS);

        assert_eq!(
            editor_error(&view, &visual).as_deref(),
            Some("Insert at depth: Enter a whole number from 0 to 999")
        );
        draw_again(&mut visual);
        let page = bounds_of(&mut visual, CHARACTER_EDITOR_FIELDS_SELECTOR);
        let shown = bounds_of(&mut visual, CHARACTER_EDITOR_DEPTH_SELECTOR);
        assert!(
            shown.top() >= page.top() && shown.bottom() <= page.bottom(),
            "{window:?}: {shown:?} in {page:?}"
        );
        press(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, "7");
        assert_eq!(
            in_editor(&view, &visual, |editor, cx| editor.depth(cx)),
            "7",
            "{window:?}: the depth field has the focus"
        );
    }

    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "abc");
    click_in_page(&mut visual, CharacterField::AuthorsNote.selector());
    press(&mut visual, EXPAND_FIELD_KEYS);
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor.expanded_field(cx)),
        None,
        "the field that filled the editor is left"
    );
}
