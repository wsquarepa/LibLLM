//! Personas in the Library: the editor, how it opens, what it refuses and what it stores.

use adamantine_core::persona::{PersonaFile, PersonaId};
use adamantine_gui::app_view::AppView;
use adamantine_gui::composer_chips::{
    CHIP_MENU_SELECTOR, ChipKind, PERSONA_CHIP_SELECTOR, PERSONA_NEW_SELECTOR,
    persona_edit_selector,
};
use adamantine_gui::confirm::UNSAVED_DISCARD_SELECTOR;
use adamantine_gui::keyboard::{DUPLICATE_ITEM_KEYS, EXPAND_FIELD_KEYS, NEW_ITEM_KEYS};
use adamantine_gui::library::{
    EMPTY_NEW_SELECTOR, Kind, NEW_SELECTOR, PERSONA_DUPLICATE_SELECTOR, PERSONA_EDIT_SELECTOR,
    PERSONA_EDITOR_CANCEL_SELECTOR, PERSONA_EDITOR_NAME_ERROR_SELECTOR,
    PERSONA_EDITOR_PICTURE_ERROR_SELECTOR, PERSONA_EDITOR_PICTURE_SELECTOR,
    PERSONA_EDITOR_SAVE_SELECTOR, PersonaEditor, rail_selector,
};
use adamantine_gui::portrait::PortraitId;
use adamantine_gui::row_menu::ROW_MENU_SELECTOR;
use gpui::{App, Entity, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;

use crate::support::*;

const DANA_NAME: &str = "Dana";

fn charles_card() -> &'static str {
    leak(library_card(Kind::Persona, CHARLES_NAME))
}

fn in_editor<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&PersonaEditor, &App) -> T,
) -> T {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library
            .persona_editor()
            .expect("the persona editor is open");
        read(editor.read(cx), cx)
    })
}

fn editor_open(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    library(view, visual).read_with(visual, |library, _| library.persona_editor().is_some())
}

fn stored_persona(id: &PersonaId) -> PersonaFile {
    stored_database()
        .load_persona(id)
        .expect("the persona is read")
}

fn stored_picture(id: &PersonaId) -> Option<Vec<u8>> {
    stored_database()
        .load_persona_picture(id)
        .expect("the picture is read")
}

fn stored_names() -> Vec<String> {
    stored_database()
        .list_personas()
        .expect("the personas are listed")
        .into_iter()
        .map(|(_, name)| name)
        .collect()
}

fn stored_named(name: &str) -> Option<PersonaId> {
    stored_database()
        .find_persona(name)
        .expect("the personas are read")
        .map(|(id, _)| id)
}

/// The Library's fixture with a second persona, Dana, and the Personas kind showing.
fn open_personas(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext) {
    let (startup, _) = library_startup();
    import_persona(&stored_database(), DANA_NAME, "A reader.");
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    (view, visual)
}

fn edit_charles(visual: &mut VisualTestContext) {
    click(visual, charles_card());
    click(visual, PERSONA_EDIT_SELECTOR);
}

#[gpui::test]
async fn a_persona_is_edited_and_saved_entirely_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_personas(cx);
    let charles = persona_id(CHARLES_NAME);

    // The grid's cursor starts on Charles, the first persona by name.
    click(&mut visual, charles_card());
    press(&mut visual, "f2");

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Personas / Charles")
    );
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor.description(cx)),
        "An inventor of engines."
    );
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "Charles Babbage");
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| editor.name(cx)),
        "Charles Babbage",
        "F2 puts the focus in Name"
    );

    press(&mut visual, "tab");
    let tokens_before = in_editor(&view, &visual, |editor, cx| editor.token_line(cx));
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(
        &mut visual,
        "Designed the Analytical Engine, and wrote {{user}} into it.",
    );
    assert_ne!(
        in_editor(&view, &visual, |editor, cx| editor.token_line(cx)),
        tokens_before,
        "the token count follows the text"
    );
    press(&mut visual, EXPAND_FIELD_KEYS);
    assert!(in_editor(&view, &visual, |editor, cx| editor.description_expanded(cx)));
    press(&mut visual, "escape");
    assert!(!in_editor(&view, &visual, |editor, cx| editor.description_expanded(cx)));
    assert!(editor_open(&view, &visual), "Esc returns to the form");
    save(&mut visual);

    assert!(!editor_open(&view, &visual));
    let stored = stored_persona(&charles);
    assert_eq!(stored.name, "Charles Babbage");
    assert_eq!(
        stored.persona,
        "Designed the Analytical Engine, and wrote {{user}} into it."
    );
    assert_eq!(
        card_labels(&view, &visual),
        ["Charles Babbage, In 1 session", "Dana, In 0 sessions"]
    );
    assert_eq!(
        library(&view, &visual).read_with(&visual, |library, _| library.about()),
        Some("Designed the Analytical Engine, and wrote {{user}} into it.".to_owned()),
        "the description is the persona's About"
    );
}

#[gpui::test]
async fn the_editor_opens_from_the_details_the_cards_menu_and_f2(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_personas(cx);
    let breadcrumb = Some("Library / Personas / Charles".to_owned());

    edit_charles(&mut visual);
    assert_eq!(editor_breadcrumb(&view, &visual), breadcrumb, "Edit…");
    press(&mut visual, "escape");
    assert!(!editor_open(&view, &visual));

    right_click(&mut visual, charles_card());
    assert!(rendered(&mut visual, ROW_MENU_SELECTOR).is_some());
    press(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual),
        breadcrumb,
        "the pointer's menu"
    );
    press(&mut visual, "escape");

    click(&mut visual, charles_card());
    press(&mut visual, "shift-f10");
    assert!(rendered(&mut visual, ROW_MENU_SELECTOR).is_some());
    press(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual),
        breadcrumb,
        "the keyboard's menu"
    );
    press(&mut visual, "escape");

    click(&mut visual, charles_card());
    press(&mut visual, "f2");
    assert_eq!(editor_breadcrumb(&view, &visual), breadcrumb, "F2");
}

#[gpui::test]
async fn an_empty_or_taken_name_is_refused_at_the_name_field(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_personas(cx);
    let charles = persona_id(CHARLES_NAME);
    let name_error = |view: &Entity<AppView>, visual: &VisualTestContext| {
        in_editor(view, visual, |editor, _| {
            editor.name_error().map(str::to_owned)
        })
    };
    edit_charles(&mut visual);

    press(&mut visual, SELECT_ALL_KEYS);
    press(&mut visual, "backspace");
    save(&mut visual);
    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("Name is required")
    );
    assert!(rendered(&mut visual, PERSONA_EDITOR_NAME_ERROR_SELECTOR).is_some());

    type_into_focus(&mut visual, "dANA");
    assert_eq!(name_error(&view, &visual), None, "typing clears the error");
    save(&mut visual);
    assert_eq!(
        name_error(&view, &visual).as_deref(),
        Some("A persona named Dana already exists")
    );
    assert!(editor_open(&view, &visual));
    assert_eq!(stored_persona(&charles).name, CHARLES_NAME);

    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "CHARLES");
    save(&mut visual);
    assert!(!editor_open(&view, &visual), "its own name in another case");
    assert_eq!(stored_persona(&charles).name, "CHARLES");
}

#[gpui::test]
async fn a_saved_persona_whose_library_cannot_be_reread_is_saved_and_the_list_says_why(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_personas(cx);
    let charles = persona_id(CHARLES_NAME);
    edit_charles(&mut visual);
    corrupt_stored_persona(DANA_NAME);

    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "Charles Babbage");
    save(&mut visual);

    assert!(
        !editor_open(&view, &visual),
        "the save is not reported as failed"
    );
    assert_eq!(stored_persona(&charles).name, "Charles Babbage");
    let error = library(&view, &visual).read_with(&visual, |library, _| {
        library.cards_error().map(str::to_owned)
    });
    assert!(
        error.is_some_and(|error| error.contains("failed to list Library personas")),
        "the list says why it could not be read"
    );
}

#[gpui::test]
async fn every_way_out_of_a_changed_persona_draft_asks_first(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_personas(cx);
    let charles = persona_id(CHARLES_NAME);

    for route in [
        Route::Back,
        Route::Cancel,
        Route::Escape,
        Route::CloseButton,
    ] {
        edit_charles(&mut visual);
        press(&mut visual, SELECT_ALL_KEYS);
        type_into_focus(&mut visual, "Changed");

        take_route(&mut visual, route, PERSONA_EDITOR_CANCEL_SELECTOR);
        assert!(guard_open(&mut visual), "{route:?}");
        press(&mut visual, "escape");
        assert!(!guard_open(&mut visual), "{route:?}");
        assert_eq!(
            in_editor(&view, &visual, |editor, cx| editor.name(cx)),
            "Changed",
            "{route:?}"
        );

        take_route(&mut visual, route, PERSONA_EDITOR_CANCEL_SELECTOR);
        click(&mut visual, UNSAVED_DISCARD_SELECTOR);
        assert_eq!(stored_persona(&charles).name, CHARLES_NAME, "{route:?}");
        if matches!(route, Route::CloseButton) {
            assert!(library_closed(&view, &visual));
            press_library_button(&mut visual);
            wait_until(&mut visual, |visual| {
                library(&view, visual).read_with(visual, |library, _| library.is_loaded())
            });
            click(&mut visual, leak(rail_selector(Kind::Persona)));
        } else {
            assert!(!editor_open(&view, &visual), "{route:?}");
        }
    }
}

#[gpui::test]
async fn a_picture_changed_in_the_editor_is_stored_only_by_a_save(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (view, mut visual) = open_personas(cx);
    let charles = persona_id(CHARLES_NAME);
    let picture = data_dir.path().join("charles.png");
    std::fs::write(&picture, ADA_PICTURE).expect("the picture file is written");
    let choose = |visual: &mut VisualTestContext, path: &std::path::Path| {
        click(visual, PERSONA_EDITOR_PICTURE_SELECTOR);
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
                .picture(&PortraitId::Persona(persona_id(CHARLES_NAME)))
                .map(|image| image.bytes.clone())
        })
    };

    edit_charles(&mut visual);
    choose(&mut visual, &picture);
    wait_until(&mut visual, |visual| draft_picture(&view, visual).is_some());
    assert_eq!(
        stored_picture(&charles),
        None,
        "nothing is stored before a save"
    );
    press(&mut visual, "escape");
    assert!(guard_open(&mut visual), "a new picture changes the draft");
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert_eq!(stored_picture(&charles), None, "Discard drops the picture");

    edit_charles(&mut visual);
    let rejected = data_dir.path().join("notes.png");
    std::fs::write(&rejected, b"not a picture").expect("the file is written");
    choose(&mut visual, &rejected);
    wait_until(&mut visual, |visual| {
        in_editor(&view, visual, |editor, _| editor.picture_error().is_some())
    });
    assert!(rendered(&mut visual, PERSONA_EDITOR_PICTURE_ERROR_SELECTOR).is_some());

    choose(&mut visual, &picture);
    wait_until(&mut visual, |visual| draft_picture(&view, visual).is_some());
    save(&mut visual);
    assert!(!editor_open(&view, &visual));
    let stored = stored_picture(&charles).expect("Save stores the picture");
    wait_until(&mut visual, |visual| grid_picture(&view, visual).is_some());
    assert_eq!(grid_picture(&view, &visual), Some(stored));
}

#[gpui::test]
async fn a_persona_is_created_and_saved_entirely_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_personas(cx);

    click(&mut visual, charles_card());
    press(&mut visual, NEW_ITEM_KEYS);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Personas / New persona")
    );
    assert_eq!(
        stored_names(),
        [CHARLES_NAME, DANA_NAME],
        "nothing is stored yet"
    );
    type_into_focus(&mut visual, "Grace Hopper");
    press(&mut visual, "tab");
    type_into_focus(&mut visual, "Admiral of the compiler.");
    save(&mut visual);

    assert!(!editor_open(&view, &visual));
    let grace = stored_named("Grace Hopper").expect("Save stores the persona");
    assert_eq!(stored_persona(&grace).persona, "Admiral of the compiler.");
    assert_eq!(stored_picture(&grace), None);
    assert_eq!(
        card_labels(&view, &visual),
        [
            "Charles, In 1 session",
            "Dana, In 0 sessions",
            "Grace Hopper, In 0 sessions"
        ]
    );
    assert_eq!(
        library(&view, &visual)
            .read_with(&visual, |library, _| library.selected_portrait().cloned()),
        Some(PortraitId::Persona(grace)),
        "the cursor is on the new card"
    );
}

#[gpui::test]
async fn new_is_offered_in_the_toolbar_and_an_abandoned_or_refused_draft_stores_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_personas(cx);

    click(&mut visual, NEW_SELECTOR);
    save(&mut visual);
    assert_eq!(
        in_editor(&view, &visual, |editor, _| editor
            .name_error()
            .map(str::to_owned))
        .as_deref(),
        Some("Name is required")
    );
    type_into_focus(&mut visual, "charles");
    save(&mut visual);
    assert_eq!(
        in_editor(&view, &visual, |editor, _| editor
            .name_error()
            .map(str::to_owned))
        .as_deref(),
        Some("A persona named Charles already exists")
    );
    assert!(editor_open(&view, &visual));
    click(&mut visual, PERSONA_EDITOR_CANCEL_SELECTOR);
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_names(), [CHARLES_NAME, DANA_NAME]);
}

#[gpui::test]
async fn new_in_an_empty_personas_list_opens_an_unsaved_draft(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, view, mut visual) = open_library(cx, plaintext_startup(), WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    assert!(rendered(&mut visual, EMPTY_NEW_SELECTOR).is_some());

    click(&mut visual, EMPTY_NEW_SELECTOR);
    assert!(editor_open(&view, &visual));
    type_into_focus(&mut visual, "Grace Hopper");
    save(&mut visual);

    assert!(!editor_open(&view, &visual));
    assert_eq!(stored_names(), ["Grace Hopper"]);
    assert_eq!(card_labels(&view, &visual), ["Grace Hopper, In 0 sessions"]);
}

#[gpui::test]
async fn a_duplicate_opens_as_an_unsaved_copy_with_the_picture(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = library_startup();
    let charles = persona_id(CHARLES_NAME);
    adamantine_app::characters::set_persona_picture(&stored_database(), &charles, ADA_PICTURE)
        .expect("the picture is stored");
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    click(&mut visual, leak(rail_selector(Kind::Persona)));
    let copy_breadcrumb = |name: &str| Some(format!("Library / Personas / {name}"));

    click(&mut visual, charles_card());
    click(&mut visual, PERSONA_DUPLICATE_SELECTOR);

    assert_eq!(
        editor_breadcrumb(&view, &visual),
        copy_breadcrumb("Charles (copy)")
    );
    assert_eq!(
        in_editor(&view, &visual, |editor, cx| (
            editor.name(cx),
            editor.description(cx),
            editor.picture().is_some(),
        )),
        (
            "Charles (copy)".to_owned(),
            "An inventor of engines.".to_owned(),
            true,
        )
    );
    assert_eq!(stored_names(), [CHARLES_NAME], "nothing is stored yet");
    press(&mut visual, "escape");
    assert!(
        !editor_open(&view, &visual),
        "an untouched copy closes at once"
    );

    click(&mut visual, charles_card());
    press(&mut visual, DUPLICATE_ITEM_KEYS);
    save(&mut visual);
    assert!(!editor_open(&view, &visual));
    let copy = stored_named("Charles (copy)").expect("the copy is stored");
    assert_ne!(copy, charles);
    assert_eq!(stored_persona(&copy).persona, "An inventor of engines.");
    assert_eq!(stored_picture(&copy), stored_picture(&charles));

    click(&mut visual, charles_card());
    right_click(&mut visual, charles_card());
    press(&mut visual, "down down");
    activate_focused(&mut visual);
    assert_eq!(
        editor_breadcrumb(&view, &visual),
        copy_breadcrumb("Charles (copy 2)"),
        "the card's menu offers Duplicate below Edit…"
    );
}

#[gpui::test]
async fn a_picture_chosen_for_a_closed_draft_reaches_no_other_draft(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (view, mut visual) = open_personas(cx);
    let picture = data_dir.path().join("charles.png");
    std::fs::write(&picture, ADA_PICTURE).expect("the picture file is written");

    edit_charles(&mut visual);
    click(&mut visual, PERSONA_EDITOR_PICTURE_SELECTOR);
    assert!(visual.did_prompt_for_paths(), "the file dialog opens");
    click(&mut visual, PERSONA_EDITOR_CANCEL_SELECTOR);
    assert!(!editor_open(&view, &visual), "a clean draft closes at once");
    click(&mut visual, leak(library_card(Kind::Persona, DANA_NAME)));
    click(&mut visual, PERSONA_EDIT_SELECTOR);
    assert!(editor_open(&view, &visual));

    visual.simulate_path_prompt_response(move |_| Some(vec![picture]));
    // A dropped picture leaves nothing to wait for, so this gives the read of the small fixture
    // far longer than it takes, as the other picture tests measure it.
    visual.executor().allow_parking();
    for _ in 0..STALE_PICTURE_POLLS {
        visual.run_until_parked();
        assert_eq!(
            in_editor(&view, &visual, |editor, cx| (
                editor.name(cx),
                editor.picture().is_some(),
                editor.picture_error().is_some(),
            )),
            (DANA_NAME.to_owned(), false, false),
            "Charles's picture stays out of Dana's draft"
        );
        std::thread::sleep(WAIT_STEP);
    }
    press(&mut visual, "escape");
    assert!(!editor_open(&view, &visual), "Dana's draft is unchanged");
}

fn back_in_the_chat(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    library_closed(view, visual)
        && !dialog_open(visual)
        && chip_focused(view, visual, ChipKind::Persona)
}

#[gpui::test]
async fn new_from_the_persona_chip_opens_an_unsaved_draft_and_save_returns_to_the_chat(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_with_ada(cx, &server);

    click(&mut visual, PERSONA_CHIP_SELECTOR);
    let new = rendered(&mut visual, PERSONA_NEW_SELECTOR).expect("New renders");
    let menu = rendered(&mut visual, CHIP_MENU_SELECTOR).expect("the menu renders");
    assert!(menu.contains(&new.bottom_right()), "{new:?} in {menu:?}");
    click(&mut visual, PERSONA_NEW_SELECTOR);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Personas / New persona")
    );
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(stored_names(), [CHARLES_NAME], "nothing is stored yet");
    type_into_focus(&mut visual, "Grace Hopper");
    press(&mut visual, "tab");
    type_into_focus(&mut visual, "Admiral of the compiler.");
    save(&mut visual);

    assert!(back_in_the_chat(&view, &mut visual));
    let grace = stored_named("Grace Hopper").expect("Save stores the persona");
    assert_eq!(stored_persona(&grace).persona, "Admiral of the compiler.");
    assert_eq!(stored_roles(&id).1, None, "New does not choose the persona");
    click(&mut visual, PERSONA_CHIP_SELECTOR);
    assert!(rendered(&mut visual, leak(persona_option(Some("Grace Hopper")))).is_some());
}

#[gpui::test]
async fn editing_from_the_persona_chip_and_cancelling_returns_to_the_chat(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat_with_ada(cx, &server);
    let charles = persona_id(CHARLES_NAME);

    click(&mut visual, PERSONA_CHIP_SELECTOR);
    // The row for no persona has nothing to edit, and Edit sits on the stored one.
    assert!(rendered(&mut visual, leak(persona_option(None))).is_some());
    click(&mut visual, leak(persona_edit_selector(charles.uuid())));

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Personas / Charles")
    );
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "Charles Babbage");
    click(&mut visual, PERSONA_EDITOR_SAVE_SELECTOR);
    assert!(back_in_the_chat(&view, &mut visual));
    assert_eq!(stored_persona(&charles).name, "Charles Babbage");

    click(&mut visual, PERSONA_CHIP_SELECTOR);
    click(&mut visual, leak(persona_edit_selector(charles.uuid())));
    click(&mut visual, PERSONA_EDITOR_CANCEL_SELECTOR);
    assert!(back_in_the_chat(&view, &mut visual), "Cancel returns too");
}
