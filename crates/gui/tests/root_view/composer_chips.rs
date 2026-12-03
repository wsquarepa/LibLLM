//! The chips under the composer (character, persona, sampling preset and prompt) and the roles a
//! new chat starts with.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::sampling_parameters::Parameter;
use adamantine_app::sampling_presets;
use adamantine_app::sessions_store;
use adamantine_core::config::Config;
use adamantine_core::persona::PersonaId;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::session::Role;
use adamantine_core::system_prompt::{ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID};
use adamantine_gui::app_view::{AppView, FEEDBACK_REPORT_SELECTOR};
use adamantine_gui::chat_view::{
    COMPOSER_SELECTOR, DOCKED_BANNER_SELECTOR, REVIEW_SESSION_ROLES_SELECTOR, SEND_SELECTOR,
};
use adamantine_gui::composer_chips::{
    CHARACTER_CHIP_SELECTOR, CHECKED_CHOICE_SELECTOR, CHIP_MENU_SELECTOR, ChipEvent, ChipKind,
    Chosen, ChosenRole, PERSONA_CHIP_SELECTOR, PROMPT_CARD_LINE_SELECTOR,
    PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR, PROMPT_CARD_NOTE_SELECTOR, PROMPT_CHIP_SELECTOR,
    PROMPT_DEPTH_ERROR_SELECTOR, PROMPT_DEPTH_SELECTOR, PROMPT_DUPLICATE_SELECTOR,
    PROMPT_EACH_SPEAKER_NOTE, PROMPT_EDIT_CHARACTER_SELECTOR, PROMPT_EDIT_SELECTOR,
    PROMPT_FOOTER_SELECTOR, PROMPT_NEW_SELECTOR, PROMPT_NOTE_EXPAND_SELECTOR, PROMPT_NOTE_SELECTOR,
    PROMPT_PIN_SELECTOR, SAMPLING_CHIP_SELECTOR, WORLD_BOOKS_CHIP_SELECTOR, prompt_option_selector,
    sampling_option_selector,
};
use adamantine_gui::keyboard::{NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::{CHARACTER_EDITOR_CANCEL_SELECTOR, PERSONA_EDITOR_CANCEL_SELECTOR};
use adamantine_gui::panes::{CHAT_SELECTOR, SIDEBAR_SELECTOR};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, answer_quit_signal};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::support::*;

fn offered_characters(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    chips_value(view, visual, |chips| {
        chips
            .characters()
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    })
}

fn offered_personas(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    chips_value(view, visual, |chips| {
        chips
            .personas()
            .iter()
            .map(|entry| entry.name.clone())
            .collect()
    })
}

#[gpui::test]
async fn the_chips_sit_under_the_composer_and_list_the_stored_characters(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    assert_eq!(
        offered_characters(&view, &visual),
        ["Ada Lovelace", "Bob Builder"]
    );
    assert_eq!(offered_personas(&view, &visual), ["Charles"]);
    assert_eq!(chosen_roles(&view, &visual), Some(Chosen::default()));
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Character),
        "No character"
    );
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).expect("the composer renders");
    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    for selector in [
        CHARACTER_CHIP_SELECTOR,
        PERSONA_CHIP_SELECTOR,
        SAMPLING_CHIP_SELECTOR,
        WORLD_BOOKS_CHIP_SELECTOR,
        PROMPT_CHIP_SELECTOR,
    ] {
        let chip = rendered(&mut visual, selector).expect("the chip renders");
        assert!(chip.top() >= composer.bottom(), "{selector} {chip:?}");
        assert!(chip.right() <= chat.right(), "{selector} {chip:?}");
    }
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));

    click(&mut visual, CHARACTER_CHIP_SELECTOR);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));
    assert!(chevron_rendered(&mut visual, ChipKind::Character, true));
    assert!(!chevron_rendered(&mut visual, ChipKind::Character, false));
    for option in [None, Some("Ada Lovelace"), Some("Bob Builder")] {
        let selector = leak(character_option(option));
        assert!(rendered(&mut visual, selector).is_some(), "{selector}");
    }
}

#[gpui::test]
async fn a_chip_menu_closes_by_the_chip_by_escape_or_by_a_click_outside(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));

    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    press(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));

    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    click(&mut visual, SIDEBAR_SELECTOR);
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));
    assert!(rendered(&mut visual, leak(character_option(None))).is_none());
}

#[gpui::test]
async fn only_the_active_row_of_a_chip_menu_is_checked(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    for chosen in [None, Some("Bob Builder")] {
        click(&mut visual, CHARACTER_CHIP_SELECTOR);
        let checked = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("a row is checked");
        for option in [None, Some("Ada Lovelace"), Some("Bob Builder")] {
            let row =
                rendered(&mut visual, leak(character_option(option))).expect("the row renders");
            assert_eq!(
                row.contains(&checked.center()),
                option == chosen,
                "{option:?} while {chosen:?} is chosen"
            );
        }
        click(&mut visual, leak(character_option(Some("Bob Builder"))));
    }
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Character),
        "Bob Builder"
    );
}

#[gpui::test]
async fn the_character_and_persona_menus_have_a_heading_and_check_on_the_left(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );

    for (chip, heading, active) in [
        (
            CHARACTER_CHIP_SELECTOR,
            "CHARACTER",
            character_option(Some("Ada Lovelace")),
        ),
        (PERSONA_CHIP_SELECTOR, "PERSONA", persona_option(None)),
    ] {
        click(&mut visual, chip);

        let heading = rendered(&mut visual, heading).expect("the menu shows its heading");
        let row = rendered(&mut visual, leak(active)).expect("the active row renders");
        let check = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("a row is checked");
        assert_eq!(heading.size, size(px(310.), px(27.)), "{chip}");
        assert_eq!(row.size, size(px(310.), px(48.)), "{chip}");
        assert_eq!(check.size, size(px(14.), px(14.)), "{chip}");
        assert_eq!(check.left(), row.left() + px(8.), "{chip}");
        assert!(row.contains(&check.center()), "{chip}");
        press(&mut visual, "escape");
    }
}

#[gpui::test]
async fn the_chips_have_the_stored_pictures_of_characters_and_personas(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let picture = include_bytes!("../../../cli/tests/fixtures/ada-card.png");
    view.read_with(&visual, |view, _| {
        let db = view.database().expect("the database is open");
        adamantine_app::characters::set_character_picture(
            db,
            &character_id("Ada Lovelace"),
            picture,
        )
        .expect("the character picture is stored");
        adamantine_app::characters::set_persona_picture(db, &persona_id("Charles"), picture)
            .expect("the persona picture is stored");
    });

    new_blank_chat(&mut visual);

    for (kind, name, expected) in [
        (ChipKind::Character, "Ada Lovelace", true),
        (ChipKind::Character, "Bob Builder", false),
        (ChipKind::Persona, "Charles", true),
    ] {
        assert_eq!(
            chips_value(&view, &visual, |chips| chips
                .picture(&chip_portrait(kind, name))
                .is_some()),
            expected,
            "{name}"
        );
    }
}

#[gpui::test]
async fn an_unchanged_persona_picture_is_not_read_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let picture = include_bytes!("../../../cli/tests/fixtures/ada-card.png");
    view.read_with(&visual, |view, _| {
        let db = view.database().expect("the database is open");
        adamantine_app::characters::set_persona_picture(db, &persona_id("Charles"), picture)
            .expect("the persona picture is stored");
    });
    let shown = |view: &Entity<AppView>, visual: &VisualTestContext| {
        chips_value(view, visual, |chips| {
            chips
                .picture(&chip_portrait(ChipKind::Persona, "Charles"))
                .cloned()
        })
        .expect("the chips have the persona picture")
    };
    new_blank_chat(&mut visual);
    let first = shown(&view, &visual);
    // Bytes that change under the same content key show up only if they are read again.
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute("UPDATE personas SET picture_png = x'00'", [])
        .expect("the bytes are replaced");

    new_blank_chat(&mut visual);

    assert!(Arc::ptr_eq(&first, &shown(&view, &visual)));
}

#[gpui::test]
async fn the_chips_follow_the_attach_button_in_tab_order_and_choose_by_keyboard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    focus_composer(&mut visual);

    press(&mut visual, "tab tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    activate_focused(&mut visual);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));

    activate_focused(&mut visual);
    assert_eq!(
        stored_roles(&id),
        (None, None),
        "nothing is highlighted yet"
    );

    type_into_focus(&mut visual, "ada");
    assert!(
        rendered(&mut visual, leak(character_option(Some("Bob Builder")))).is_none(),
        "the menu is filtered by what is typed"
    );
    activate_focused(&mut visual);

    assert_eq!(stored_roles(&id).0.as_deref(), Some("Ada Lovelace"));
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));

    press(&mut visual, "tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Persona));
    activate_focused(&mut visual);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Persona));
    press(&mut visual, "down down");
    activate_focused(&mut visual);

    assert_eq!(stored_roles(&id).1.as_deref(), Some("Charles"));
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Persona));

    press(&mut visual, "shift-tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    press(&mut visual, "shift-tab shift-tab");
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn without_a_character_the_persona_chip_is_disabled_and_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    assert_eq!(
        chip_label(&view, &visual, ChipKind::Persona),
        "Choose a character first"
    );
    click(&mut visual, PERSONA_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), None);
    assert!(rendered(&mut visual, leak(persona_option(None))).is_none());
    submit(&mut visual, "/persona");
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Choose a character first")
    );

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );
    assert_eq!(chip_label(&view, &visual, ChipKind::Persona), "No persona");
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option(Some("Charles")),
    );
    assert_eq!(chip_label(&view, &visual, ChipKind::Persona), "Charles");

    pick(&mut visual, CHARACTER_CHIP_SELECTOR, character_option(None));
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Persona),
        "Choose a character first"
    );
    click(&mut visual, PERSONA_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(stored_roles(&id), (None, Some("Charles".to_owned())));
}

#[gpui::test]
async fn a_group_chat_has_characters_so_its_persona_chip_is_enabled(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ADA_CARD);
    import_card(&db, BOB_CARD);
    import_persona(&db, "Charles", "An inventor of engines.");
    let group = adamantine_core::session::Session {
        characters: ["Ada Lovelace", "Bob Builder"]
            .map(|name| adamantine_core::group_chat::CharacterAttachment::new(character_id(name)))
            .into(),
        ..adamantine_core::session::Session::default()
    };
    db.insert_session(&adamantine_core::session::generate_session_id(), &group)
        .expect("the group is stored");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    click(&mut visual, PERSONA_CHIP_SELECTOR);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Persona));
}

#[gpui::test]
async fn choosing_a_character_changes_the_session_and_the_next_prompt_carries_the_card(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );

    assert_eq!(stored_roles(&id), (Some("Ada Lovelace".to_owned()), None));
    assert_eq!(
        chosen_roles(&view, &visual),
        Some(Chosen {
            character: ChosenRole {
                id: Some(character_id("Ada Lovelace")),
                name: Some("Ada Lovelace".to_owned()),
            },
            persona: ChosenRole::default(),
            group: false,
            deleted: false,
        })
    );
    assert_eq!(
        stored_sessions()[0].character.as_deref(),
        Some("Ada Lovelace")
    );
    assert_eq!(chat_shows(&view, &visual), Some((CHAT_NAME.to_owned(), 0)));
    send_message(&view, &mut visual, "How are you?");
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].contains("Ada Lovelace is a mathematician who writes to User."),
        "{}",
        prompts[0]
    );
    assert!(prompts[0].contains("How are you?"), "{}", prompts[0]);
}

#[gpui::test]
async fn choosing_a_persona_changes_the_session_and_the_next_prompt_carries_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );

    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option(Some("Charles")),
    );

    assert_eq!(
        stored_roles(&id),
        (Some("Ada Lovelace".to_owned()), Some("Charles".to_owned()))
    );
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.persona.id),
        Some(Some(persona_id("Charles")))
    );
    send_message(&view, &mut visual, "Hello there");
    let prompts = completion_prompts(&runtime, &server);
    assert!(
        prompts[0].contains("\nAn inventor of engines.")
            && !prompts[0].contains("The user's name is"),
        "{}",
        prompts[0]
    );
    assert!(
        prompts[0].contains("Ada Lovelace is a mathematician who writes to Charles."),
        "{}",
        prompts[0]
    );
}

#[gpui::test]
async fn choosing_none_clears_the_character_and_the_persona(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Bob Builder")),
    );
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option(Some("Charles")),
    );
    assert_eq!(
        stored_roles(&id),
        (Some("Bob Builder".to_owned()), Some("Charles".to_owned()))
    );

    pick(&mut visual, PERSONA_CHIP_SELECTOR, persona_option(None));
    pick(&mut visual, CHARACTER_CHIP_SELECTOR, character_option(None));

    assert_eq!(stored_roles(&id), (None, None));
    assert_eq!(chosen_roles(&view, &visual), Some(Chosen::default()));
}

#[gpui::test]
async fn changing_the_character_of_a_session_with_messages_leaves_them_as_they_are(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[
        (Role::User, "Is anyone there?"),
        (Role::Assistant, "Yes, I am here."),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let before = shown_messages(&view, &visual);

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );

    assert_eq!(stored_roles(&id).0.as_deref(), Some("Ada Lovelace"));
    assert_eq!(shown_messages(&view, &visual), before);
    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Is anyone there?".to_owned()),
            (Role::Assistant, "Yes, I am here.".to_owned())
        ]
    );
}

#[gpui::test]
async fn the_chips_show_each_sessions_own_choice(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );

    new_blank_chat(&mut visual);

    assert_ne!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(chosen_roles(&view, &visual), Some(Chosen::default()));
    click_row(&mut visual, &first);
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.character.id),
        Some(Some(character_id("Ada Lovelace")))
    );
}

#[gpui::test]
async fn a_new_chat_with_a_character_starts_from_its_greeting_and_is_listed_under_its_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_chat_with(&view, &mut visual, ADA_NAME);

    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(created, first);
    assert_eq!(
        shown_messages(&view, &visual),
        [(
            Role::Assistant,
            "Good day, User. Shall we compute?".to_owned()
        )]
    );
    assert_eq!(
        chat_shows(&view, &visual),
        Some(("Ada Lovelace".to_owned(), 1))
    );
    assert!(listed_names(&view, &visual).contains(&"Ada Lovelace".to_owned()));
    let listed = stored_sessions();
    let summary = listed
        .iter()
        .find(|summary| summary.id == created)
        .expect("the session is stored");
    assert_eq!(summary.character.as_deref(), Some("Ada Lovelace"));
    assert_eq!(stored_roles(&created).0.as_deref(), Some("Ada Lovelace"));
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.character.id),
        Some(Some(character_id("Ada Lovelace")))
    );
}

#[gpui::test]
async fn slash_clear_starts_a_blank_session_without_the_wizard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_blank_chat(&mut visual);

    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(created, first);
    assert_eq!(shown_messages(&view, &visual), Vec::new());
    assert_eq!(stored_roles(&created), (None, None));
}

fn roles_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chips_value(view, visual, |chips| chips.error().map(str::to_owned))
}

#[gpui::test]
async fn new_chats_start_with_the_default_persona_and_the_prompt_carries_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    save_chat_config(&server, Some(&persona_id(CHARLES_NAME)));
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_blank_chat(&mut visual);

    let blank = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(blank, first);
    assert_eq!(stored_roles(&blank), (None, Some("Charles".to_owned())));
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.persona.id),
        Some(Some(persona_id("Charles")))
    );

    new_chat_with(&view, &mut visual, ADA_NAME);

    let with_character = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(with_character, blank);
    assert_eq!(
        stored_roles(&with_character),
        (Some("Ada Lovelace".to_owned()), Some("Charles".to_owned()))
    );
    assert_eq!(
        shown_messages(&view, &visual),
        [(
            Role::Assistant,
            "Good day, Charles. Shall we compute?".to_owned()
        )]
    );
    send_message(&view, &mut visual, "How are you?");
    let prompts = completion_prompts(&runtime, &server);
    assert!(
        prompts[0].contains("\nAn inventor of engines.")
            && !prompts[0].contains("The user's name is"),
        "{}",
        prompts[0]
    );
    assert!(prompts[0].contains("Good day, Charles."), "{}", prompts[0]);
}

#[gpui::test]
async fn a_default_persona_chosen_for_a_blank_chat_reaches_the_prompt_once_a_character_is_picked(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    save_chat_config(&server, Some(&persona_id(CHARLES_NAME)));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    new_blank_chat(&mut visual);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Bob Builder")),
    );

    send_message(&view, &mut visual, "Hello");

    let prompts = completion_prompts(&runtime, &server);
    assert!(
        prompts[0].contains("\nAn inventor of engines.")
            && !prompts[0].contains("The user's name is"),
        "{}",
        prompts[0]
    );
}

#[gpui::test]
async fn a_default_persona_that_is_not_stored_refuses_new_chats_and_says_so(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let ghost = PersonaId::generate();
    save_chat_config(&server, Some(&ghost));
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_blank_chat(&mut visual);
    let plain = sidebar_error(&view, &visual).expect("the refusal is shown");

    assert!(plain.contains(&ghost.to_string()), "{plain}");
    assert!(plain.contains("default_persona"), "{plain}");
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(open_id(&view, &visual), Some(first));
}

#[gpui::test]
async fn a_greeting_follows_the_persona_chosen_after_the_chat_was_created(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    save_chat_config(&server, None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    new_chat_with(&view, &mut visual, ADA_NAME);
    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_eq!(
        shown_messages(&view, &visual),
        [(
            Role::Assistant,
            "Good day, User. Shall we compute?".to_owned()
        )]
    );

    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option(Some("Charles")),
    );

    assert_eq!(
        shown_messages(&view, &visual),
        [(
            Role::Assistant,
            "Good day, Charles. Shall we compute?".to_owned()
        )]
    );
    assert_eq!(
        stored_messages(&created),
        [(
            Role::Assistant,
            "Good day, {{user}}. Shall we compute?".to_owned()
        )]
    );
    send_message(&view, &mut visual, "Splendid");
    let prompts = completion_prompts(&runtime, &server);
    assert!(
        prompts[0].contains("Good day, Charles. Shall we compute?"),
        "{}",
        prompts[0]
    );
    assert!(!prompts[0].contains("{{user}}"), "{}", prompts[0]);
}

#[gpui::test]
async fn an_unreadable_card_is_listed_but_cannot_be_chosen_and_the_others_still_can(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    corrupt_stored_card("Bob Builder");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    let listed = chips_value(&view, &visual, |chips| {
        chips
            .characters()
            .iter()
            .map(|entry| (entry.name.clone(), entry.problem.is_some()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        listed,
        [
            ("Ada Lovelace".to_owned(), false),
            ("Bob Builder".to_owned(), true)
        ]
    );
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    click(&mut visual, leak(character_option(Some("Bob Builder"))));
    assert_eq!(stored_roles(&id), (None, None));

    click(&mut visual, leak(character_option(Some("Ada Lovelace"))));

    assert_eq!(stored_roles(&id).0.as_deref(), Some("Ada Lovelace"));
}

#[gpui::test]
async fn f2_on_an_unreadable_card_row_keeps_the_menu_and_opens_no_editor(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    corrupt_stored_card("Bob Builder");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    // Past the row for no character and Ada's, to Bob's.
    press(&mut visual, "down down down f2");

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));
    assert!(library_closed(&view, &visual));
    press(&mut visual, "up f2");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / Ada Lovelace"),
        "the row above is Ada's, which F2 edits"
    );
}

#[gpui::test]
async fn when_the_characters_cannot_be_listed_the_chips_follow_the_open_session_and_are_disabled(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );
    new_blank_chat(&mut visual);
    let second = open_id(&view, &visual).expect("the new chat is open");
    let ada = character_id(ADA_NAME);
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch("ALTER TABLE characters RENAME TO characters_gone")
        .expect("the table is renamed");

    click_row(&mut visual, &first);

    assert_eq!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(
        chosen_roles(&view, &visual).map(|chosen| chosen.character.id),
        Some(Some(ada.clone()))
    );
    assert!(roles_error(&view, &visual).is_some());
    let banner = rendered(&mut visual, DOCKED_BANNER_SELECTOR).unwrap();
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).unwrap();
    assert!(banner.bottom() <= composer.top());
    let button = rendered(&mut visual, REVIEW_SESSION_ROLES_SELECTOR).unwrap();
    let viewport = visual.update(|window, _| window.viewport_size());
    assert!(
        button.right() <= viewport.width && button.bottom() <= viewport.height,
        "{button:?} falls outside {viewport:?}"
    );
    click(&mut visual, REVIEW_SESSION_ROLES_SELECTOR);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    assert_eq!(
        open_menu(&view, &visual),
        None,
        "the disabled chip does not open"
    );
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    assert!(
        rendered(&mut visual, leak(character_option(None))).is_none(),
        "the disabled chip does not open"
    );

    click_row(&mut visual, &second);
    assert_eq!(rendered(&mut visual, DOCKED_BANNER_SELECTOR), None);

    assert_eq!(
        chosen_roles(&view, &visual),
        Some(Chosen::default()),
        "the chip shows the open session's own choice, not the previous one"
    );
    assert!(roles_error(&view, &visual).is_some());
}

#[gpui::test]
async fn review_roles_opens_the_character_chips_menu(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some(ADA_NAME)),
    );
    pick(
        &mut visual,
        PERSONA_CHIP_SELECTOR,
        persona_option(Some(CHARLES_NAME)),
    );
    new_blank_chat(&mut visual);
    corrupt_stored_persona(CHARLES_NAME);
    click_row(&mut visual, &first);

    click(&mut visual, REVIEW_SESSION_ROLES_SELECTOR);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));
    assert!(rendered(&mut visual, leak(character_option(None))).is_some());
    press(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
}

#[gpui::test]
async fn escape_closes_a_chip_menu_without_stopping_the_reply(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Once"])]);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    adamantine_config::save(&Config {
        api_url: Some(stream.api_url.clone()),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    type_message(&mut visual, "Tell me a story");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Once");
    submit(&mut visual, "/character");
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));

    press(&mut visual, "escape");

    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
    assert!(chevron_rendered(&mut visual, ChipKind::Character, false));
    assert!(is_generating(&view, &visual));
    stream.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn choosing_a_sampling_preset_relinks_the_session_from_the_next_request(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id, creative) = startup_with_preset();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    send_message(&view, &mut visual, "first");

    submit(&mut visual, "/preset");
    click(&mut visual, sampling_option(creative));

    assert_eq!(linked_preset(&id), creative);
    send_message(&view, &mut visual, "second");
    assert_eq!(completion_temperatures(&runtime, &server), [0.8, 1.3]);
}

/// A retry asked for right after a preset is chosen, with nothing in between waiting for the
/// choice to be stored, is asked with that preset.
#[gpui::test]
async fn a_retry_asked_for_right_after_choosing_a_preset_is_asked_with_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id, creative) = startup_with_preset();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    send_message(&view, &mut visual, "first");
    submit(&mut visual, "/preset");

    let option = rendered(&mut visual, sampling_option(creative)).expect("the option renders");
    visual.simulate_click(option.center(), Modifiers::none());
    submit(&mut visual, "/retry");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(linked_preset(&id), creative);
    assert_eq!(completion_temperatures(&runtime, &server), [0.8, 1.3]);
}

#[gpui::test]
async fn the_sampling_chip_shows_the_sessions_preset_and_checks_only_its_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Default");

    for active in [DEFAULT_SAMPLING_PRESET_ID, creative] {
        click(&mut visual, SAMPLING_CHIP_SELECTOR);
        assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
        assert!(chevron_rendered(&mut visual, ChipKind::Sampling, true));
        let checked = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("a row is checked");
        for option in [DEFAULT_SAMPLING_PRESET_ID, creative] {
            let row = rendered(&mut visual, sampling_option(option)).expect("the row renders");
            assert_eq!(
                row.contains(&checked.center()),
                option == active,
                "{option} while {active} is active"
            );
        }
        click(&mut visual, sampling_option(creative));
        assert_eq!(open_menu(&view, &visual), None);
    }

    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Creative");
}

#[gpui::test]
async fn the_sampling_menu_fits_four_presets_and_opens_new_preset(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_preset();
    store_preset(&stored_database(), "Precise", 0.3);
    store_preset(&stored_database(), "Wild", 1.4);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    click(&mut visual, SAMPLING_CHIP_SELECTOR);

    let heading = rendered(&mut visual, "SAMPLING PRESET").expect("the menu shows its heading");
    let chip = rendered(&mut visual, SAMPLING_CHIP_SELECTOR).expect("the chip renders");
    let row = rendered(&mut visual, sampling_option(DEFAULT_SAMPLING_PRESET_ID))
        .expect("the active preset renders");
    let check =
        rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("the active preset is checked");
    let footer = rendered(&mut visual, "sampling-new").expect("New preset is visible");
    assert_eq!(heading.size, size(px(310.), px(27.)));
    assert_eq!(row.size.height, px(48.));
    assert!(row.contains(&check.center()));
    assert_eq!(check.left(), row.left() + px(8.));
    assert_eq!(footer.right() + px(5.), chip.right());
    assert_eq!(footer.bottom() + px(5.) + px(9.), chip.top());
    assert_eq!(footer.bottom() - heading.top() + px(10.), px(277.));

    click(&mut visual, "sampling-new");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
}

#[gpui::test]
async fn the_sampling_chip_follows_the_persona_chip_and_chooses_by_keyboard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_roles(&[]);
    let creative = store_preset(&stored_database(), "Creative", 1.3);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );
    focus_composer(&mut visual);

    press(&mut visual, "tab tab tab tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));
    activate_focused(&mut visual);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    press(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));

    activate_focused(&mut visual);
    activate_focused(&mut visual);
    assert_eq!(
        linked_preset(&id),
        DEFAULT_SAMPLING_PRESET_ID,
        "nothing is highlighted yet"
    );
    type_into_focus(&mut visual, "default");
    assert!(
        rendered(&mut visual, sampling_option(creative)).is_some(),
        "the menu has no filter"
    );
    press(&mut visual, "down");
    activate_focused(&mut visual);

    assert_eq!(linked_preset(&id), creative);
    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));
    press(&mut visual, "shift-tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Persona));
}

#[gpui::test]
async fn the_sampling_chip_shows_each_sessions_own_preset(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option_selector(creative),
    );

    new_blank_chat(&mut visual);

    assert_ne!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Default");
    click_row(&mut visual, &first);
    assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), "Creative");
}

#[gpui::test]
async fn the_sampling_chip_never_shows_the_last_sessions_preset_for_the_next(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first, creative) = startup_with_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option_selector(creative),
    );
    new_blank_chat(&mut visual);
    let second = open_id(&view, &visual).expect("the new chat is open");
    let labels = Rc::new(RefCell::new(Vec::new()));
    let seen = labels.clone();
    let chips = composer_chips(&view, &visual);
    let opened = view.clone();
    let _observed = visual.update(|_, cx| {
        cx.observe(&chips, move |chips, cx| {
            let open = opened.read(cx).open_session_id().map(str::to_owned);
            let label = chips.read(cx).label(ChipKind::Sampling).to_string();
            seen.borrow_mut().push((open, label));
        })
    });

    click_row(&mut visual, &first);
    click_row(&mut visual, &second);

    let labels = labels.borrow();
    assert!(
        !labels.contains(&(Some(first.clone()), "Default".to_owned()))
            && !labels.contains(&(Some(second.clone()), "Creative".to_owned())),
        "{labels:?}"
    );
    assert_eq!(
        labels.last(),
        Some(&(Some(second.clone()), "Default".to_owned()))
    );
}

#[gpui::test]
async fn the_composer_controls_stay_inside_the_chat_at_the_minimum_window_width(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    store_preset(
        &stored_database(),
        "A sampling preset with a very long name",
        1.3,
    );
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );

    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();

    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    for selector in [
        CHARACTER_CHIP_SELECTOR,
        PERSONA_CHIP_SELECTOR,
        SAMPLING_CHIP_SELECTOR,
        WORLD_BOOKS_CHIP_SELECTOR,
        SEND_SELECTOR,
    ] {
        let control = rendered(&mut visual, selector).expect("the control renders");
        assert!(
            control.left() >= chat.left() && control.right() <= chat.right(),
            "{selector} {control:?} leaves the chat {chat:?}"
        );
    }
}

#[gpui::test]
async fn a_preset_created_in_the_library_can_be_chosen_from_the_chip(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_preset();
    let (_window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_presets(&mut visual);

    press(&mut visual, NEW_ITEM_KEYS);
    type_into_focus(&mut visual, "Warm");
    set_parameter(&mut visual, Parameter::Temperature, "1.7");
    press(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        preset_names(&view, &visual),
        ["Creative", "Default", "Warm"]
    );
    press(&mut visual, "escape");

    let stored = sampling_presets::list(&stored_database()).expect("presets are listed");
    let warm = stored
        .iter()
        .find(|preset| preset.name == "Warm")
        .expect("the preset is stored");
    assert_eq!(warm.params.temperature, 1.7);
    assert!(view.read_with(&visual, |view, _| view.library().is_none()));
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option_selector(warm.id),
    );
    assert_eq!(linked_preset(&id), warm.id);
}

const MUSE_BODY: &str = "Be poetic.";
const GRACE_CARD: &str = r#"{"spec": "chara_card_v2", "data": {
    "name": "Grace Hopper",
    "description": "{{char}} wrote the first compiler.",
    "system_prompt": "Only Grace speaks."
}}"#;
const MARGARET_CARD: &str = r#"{"spec": "chara_card_v2", "data": {
    "name": "Margaret Hamilton",
    "description": "{{char}} wrote the flight software.",
    "system_prompt": "{{original}} Stay Margaret."
}}"#;
const NEW_PROMPT_BODY: &str = "Answer in rhyme.";

/// A plaintext start-up with the cards Ada (no system prompt), Grace (whose system prompt
/// overrides) and Margaret (whose system prompt extends), the prompt "Muse", and one blank
/// session. Returns the session and "Muse".
fn startup_with_prompts() -> (Startup, String, Uuid) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    for card in [ADA_CARD, GRACE_CARD, MARGARET_CARD] {
        import_card(&db, card);
    }
    let muse = Uuid::new_v4();
    db.insert_system_prompt(muse, "Muse", MUSE_BODY)
        .expect("the prompt is stored");
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &adamantine_core::session::Session::default())
        .expect("session is stored");
    sessions_store::rename_session(&db, &id, CHAT_NAME).expect("session is renamed");
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), id, muse)
}

fn linked_prompt(session_id: &str) -> adamantine_core::system_prompt::SystemPrompt {
    stored_database()
        .session_system_prompt(session_id)
        .expect("the session links a prompt")
}

fn prompt_option(id: Uuid) -> String {
    prompt_option_selector(id)
}

fn prompt_icon_only(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    chips_value(view, visual, |chips| chips.icon_only(ChipKind::Prompt))
}

fn stored_prompt_named(name: &str) -> adamantine_core::system_prompt::SystemPrompt {
    stored_database()
        .list_system_prompts()
        .expect("the prompts are listed")
        .into_iter()
        .find(|prompt| prompt.name == name)
        .unwrap_or_else(|| panic!("no prompt is named {name}"))
}

fn saved_and_back_in_the_chat(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    wait_until(visual, |visual| library_closed(view, visual));
    settle_stored_work(visual);
}

#[gpui::test]
async fn the_prompt_chip_checks_the_linked_prompt_and_names_it_unless_it_is_the_built_in(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).expect("the composer renders");
    let chip = rendered(&mut visual, PROMPT_CHIP_SELECTOR).expect("the chip renders");
    assert!(chip.top() >= composer.bottom(), "{chip:?}");
    assert!(prompt_icon_only(&view, &visual));
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Assistant");
    assert!(chevron_rendered(&mut visual, ChipKind::Prompt, false));

    click(&mut visual, PROMPT_CHIP_SELECTOR);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Prompt));
    assert!(chevron_rendered(&mut visual, ChipKind::Prompt, true));
    let tops: Vec<_> = [ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID, muse]
        .map(|prompt| {
            rendered(&mut visual, leak(prompt_option(prompt)))
                .expect("the row renders")
                .top()
        })
        .into();
    assert!(tops.is_sorted(), "built-ins first, then by name: {tops:?}");
    let checked = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("a row is checked");
    let assistant = rendered(&mut visual, leak(prompt_option(ASSISTANT_SYSTEM_PROMPT_ID)))
        .expect("the row renders");
    assert!(assistant.contains(&checked.center()));
    assert!(rendered(&mut visual, PROMPT_FOOTER_SELECTOR).is_some());
    assert!(rendered(&mut visual, "Changes apply from the next turn.").is_some());
    assert!(rendered(&mut visual, PROMPT_CARD_LINE_SELECTOR).is_none());

    click(&mut visual, leak(prompt_option(muse)));

    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(linked_prompt(&id).id, muse);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Muse");
    assert!(!prompt_icon_only(&view, &visual));
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    let checked = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("a row is checked");
    let row = rendered(&mut visual, leak(prompt_option(muse))).expect("the row renders");
    assert!(row.contains(&checked.center()));

    click(&mut visual, leak(prompt_option(ASSISTANT_SYSTEM_PROMPT_ID)));
    assert_eq!(linked_prompt(&id).id, ASSISTANT_SYSTEM_PROMPT_ID);
    assert!(prompt_icon_only(&view, &visual));
}

#[gpui::test]
async fn choosing_a_prompt_relinks_the_session_and_a_character_session_keeps_its_definition(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );

    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));
    send_message(&view, &mut visual, "How are you?");

    assert_eq!(linked_prompt(&id).id, muse);
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains(MUSE_BODY), "{}", prompts[0]);
    assert!(
        prompts[0].contains("Ada Lovelace is a mathematician who writes to User."),
        "{}",
        prompts[0]
    );
}

#[gpui::test]
async fn a_built_in_link_follows_a_character_change_and_a_custom_link_stays(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let ada = character_option(Some("Ada Lovelace"));
    let none = character_option(None);

    pick(&mut visual, CHARACTER_CHIP_SELECTOR, ada.clone());
    assert_eq!(linked_prompt(&id).id, ROLEPLAY_SYSTEM_PROMPT_ID);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Roleplay");
    assert!(prompt_icon_only(&view, &visual));
    pick(&mut visual, CHARACTER_CHIP_SELECTOR, none.clone());
    assert_eq!(linked_prompt(&id).id, ASSISTANT_SYSTEM_PROMPT_ID);
    assert!(prompt_icon_only(&view, &visual));

    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));
    pick(&mut visual, CHARACTER_CHIP_SELECTOR, ada);
    assert_eq!(linked_prompt(&id).id, muse);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Muse");
    pick(&mut visual, CHARACTER_CHIP_SELECTOR, none);
    assert_eq!(linked_prompt(&id).id, muse);
    assert!(!prompt_icon_only(&view, &visual));
}

#[gpui::test]
async fn new_from_the_chip_links_the_saved_prompt_and_returns_to_the_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    click(&mut visual, PROMPT_NEW_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, "system-prompt-editor").is_some()
    });
    assert_eq!(open_menu(&view, &visual), None);
    click(&mut visual, "system-prompt-editor-name");
    type_text(&mut visual, "Directions");
    click(&mut visual, "system-prompt-editor-body");
    type_text(&mut visual, NEW_PROMPT_BODY);
    keys(&mut visual, SAVE_DRAFT_KEYS);
    saved_and_back_in_the_chat(&view, &mut visual);

    let created = stored_prompt_named("Directions");
    assert_eq!(created.content, NEW_PROMPT_BODY);
    assert_eq!(linked_prompt(&id).id, created.id);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Directions");
}

#[gpui::test]
async fn duplicate_from_the_chip_links_a_copy_of_the_linked_prompt(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    click(&mut visual, PROMPT_DUPLICATE_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, "system-prompt-editor").is_some()
    });
    keys(&mut visual, SAVE_DRAFT_KEYS);
    saved_and_back_in_the_chat(&view, &mut visual);

    let copy = linked_prompt(&id);
    assert_ne!(copy.id, muse);
    assert!(copy.name.starts_with("Muse"), "{}", copy.name);
    assert_eq!(copy.content, MUSE_BODY);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), copy.name);
}

#[gpui::test]
async fn cancelling_an_editor_opened_from_the_chip_links_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    click(&mut visual, PROMPT_NEW_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, "system-prompt-editor").is_some()
    });
    keys(&mut visual, "escape");
    saved_and_back_in_the_chat(&view, &mut visual);

    assert_eq!(linked_prompt(&id).id, ASSISTANT_SYSTEM_PROMPT_ID);
    assert_eq!(stored_database().list_system_prompts().unwrap().len(), 3);
    assert!(prompt_icon_only(&view, &visual));
}

#[gpui::test]
async fn edit_from_the_chip_opens_the_linked_prompt_and_keeps_the_link(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    click(&mut visual, PROMPT_EDIT_SELECTOR);
    wait_until(&mut visual, |visual| {
        rendered(visual, "system-prompt-editor").is_some()
    });
    click(&mut visual, "system-prompt-editor-name");
    keys(
        &mut visual,
        if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        },
    );
    type_text(&mut visual, "Muse revised");
    keys(&mut visual, SAVE_DRAFT_KEYS);
    saved_and_back_in_the_chat(&view, &mut visual);

    assert_eq!(linked_prompt(&id).id, muse);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Muse revised");
}

#[gpui::test]
async fn the_chip_says_when_a_card_overrides_or_extends_the_prompt_or_a_group_may(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    for (name, line) in [
        ("Ada Lovelace", None),
        ("Grace Hopper", Some("Overridden by Grace Hopper's card")),
        (
            "Margaret Hamilton",
            Some("Extended by Margaret Hamilton's card"),
        ),
    ] {
        pick(
            &mut visual,
            CHARACTER_CHIP_SELECTOR,
            character_option(Some(name)),
        );
        click(&mut visual, PROMPT_CHIP_SELECTOR);
        assert_eq!(
            rendered(&mut visual, PROMPT_CARD_LINE_SELECTOR).is_some(),
            line.is_some(),
            "{name}"
        );
        assert_eq!(
            rendered(&mut visual, PROMPT_EDIT_CHARACTER_SELECTOR).is_some(),
            line.is_some(),
            "{name}"
        );
        if let Some(line) = line {
            assert!(
                rendered(&mut visual, leak(line.to_owned())).is_some(),
                "{line}"
            );
            let menu = rendered(&mut visual, CHIP_MENU_SELECTOR).expect("the menu renders");
            let edit = rendered(&mut visual, PROMPT_EDIT_CHARACTER_SELECTOR).expect("it renders");
            assert!(
                menu.contains(&edit.bottom_right()),
                "{name}: {edit:?} in {menu:?}"
            );
        }
        press(&mut visual, "escape");
    }

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Grace Hopper")),
    );
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    allow_library_reads(&visual);
    click(&mut visual, PROMPT_EDIT_CHARACTER_SELECTOR);
    wait_until(&mut visual, |visual| !library_closed(&view, visual));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / Grace Hopper"),
        "the editor of the session's own card opens, not the list"
    );
}

#[gpui::test]
async fn edit_character_in_the_prompt_menu_says_when_its_card_was_deleted_since(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_prompts();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Grace Hopper")),
    );
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute(
            "UPDATE characters SET deleted_at = 'then' WHERE id = ?1",
            [character_id("Grace Hopper").to_string()],
        )
        .expect("Grace is deleted");

    allow_library_reads(&visual);
    click(&mut visual, PROMPT_EDIT_CHARACTER_SELECTOR);
    wait_until(&mut visual, |_| !shown.borrow().is_empty());

    assert_toast_text(&shown, "Could not open the character");
    assert!(editor_breadcrumb(&view, &visual).is_none());
}

#[gpui::test]
async fn a_group_chat_says_each_speakers_card_may_override_the_prompt(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    for card in [ADA_CARD, GRACE_CARD] {
        import_card(&db, card);
    }
    let group = adamantine_core::session::Session {
        characters: ["Ada Lovelace", "Grace Hopper"]
            .map(|name| adamantine_core::group_chat::CharacterAttachment::new(character_id(name)))
            .into(),
        ..adamantine_core::session::Session::default()
    };
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &group).expect("the group is stored");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    click(&mut visual, PROMPT_CHIP_SELECTOR);

    assert_eq!(linked_prompt(&id).id, ROLEPLAY_SYSTEM_PROMPT_ID);
    assert!(prompt_icon_only(&view, &visual));
    assert!(rendered(&mut visual, "Each speaker's card may override this").is_some());
    assert!(rendered(&mut visual, PROMPT_EDIT_CHARACTER_SELECTOR).is_none());
}

#[gpui::test]
async fn slash_prompt_and_its_alias_open_the_prompt_chip_menu(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    for command in ["/prompt", "/system"] {
        submit(&mut visual, command);
        assert_eq!(
            open_menu(&view, &visual),
            Some(ChipKind::Prompt),
            "{command}"
        );
        press(&mut visual, "escape");
        assert_eq!(open_menu(&view, &visual), None);
        assert!(chip_focused(&view, &mut visual, ChipKind::Prompt));
    }
}

#[gpui::test]
async fn the_prompt_chip_follows_the_world_books_chip_in_tab_order(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );
    focus_composer(&mut visual);

    press(&mut visual, "tab tab tab tab tab tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::Prompt));
    activate_focused(&mut visual);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Prompt));
    press(&mut visual, "down");
    press(&mut visual, "down");
    press(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(
        chips_value(&view, &visual, |chips| chips.prompt().map(|p| p.linked)),
        Some(muse)
    );
    press(&mut visual, "shift-tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::WorldBooks));
}

#[gpui::test]
async fn the_prompt_chip_shows_each_sessions_own_prompt(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));

    new_blank_chat(&mut visual);

    assert_ne!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Assistant");
    assert!(prompt_icon_only(&view, &visual));
    click_row(&mut visual, &first);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Muse");
}

const CORA_CARD: &str = r#"{"spec": "chara_card_v2", "data": {
    "name": "Cora Card",
    "description": "{{char}} keeps a ledger.",
    "extensions": {"depth_prompt": {"prompt": "Cora never lies.", "depth": 3}}
}}"#;
const NOTE_TEXT: &str = "Keep replies brief.";

fn stored_note(session_id: &str) -> adamantine_core::author_note::AuthorNote {
    stored_database()
        .session_author_note(session_id)
        .expect("the session has a note")
}

fn note_has_focus(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let chips = composer_chips(view, visual);
    visual.update(|window, cx| chips.read(cx).note_focused(window, cx))
}

fn paste_into_focus(visual: &mut VisualTestContext, text: &str) {
    visual.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_owned()));
    press(visual, PASTE_KEYS);
}

fn select_all() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    }
}

/// Opens the Prompt menu, focuses the note field and puts `text` in it, replacing what it held.
fn write_note(visual: &mut VisualTestContext, text: &str) {
    click(visual, PROMPT_NOTE_SELECTOR);
    press(visual, select_all());
    paste_into_focus(visual, text);
}

#[gpui::test]
async fn the_note_is_stored_when_the_menu_closes_and_the_next_turn_carries_it(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );
    assert!(prompt_icon_only(&view, &visual));

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    let menu = rendered(&mut visual, CHIP_MENU_SELECTOR).expect("the menu renders");
    let chip = rendered(&mut visual, PROMPT_CHIP_SELECTOR).expect("the chip renders");
    assert!(menu.bottom() <= chip.top(), "{menu:?} over {chip:?}");
    for selector in [
        PROMPT_NOTE_SELECTOR,
        PROMPT_NOTE_EXPAND_SELECTOR,
        PROMPT_DEPTH_SELECTOR,
        PROMPT_PIN_SELECTOR,
        PROMPT_FOOTER_SELECTOR,
    ] {
        let part = rendered(&mut visual, selector).expect("the part renders");
        assert!(
            menu.contains(&part.bottom_right()),
            "{selector} {part:?} in {menu:?}"
        );
    }
    write_note(&mut visual, NOTE_TEXT);
    press(&mut visual, "escape");

    assert_eq!(open_menu(&view, &visual), None);
    let stored = stored_note(&id);
    assert_eq!(stored.text, NOTE_TEXT);
    assert_eq!(stored.depth, adamantine_core::author_note::DEFAULT_DEPTH);
    assert!(!stored.at_top);
    assert!(!prompt_icon_only(&view, &visual));
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Prompt),
        "Roleplay \u{b7} note at depth 4"
    );
    send_message(&view, &mut visual, "Hello");
    let prompts = completion_prompts(&runtime, &server);
    assert!(prompts[0].contains(NOTE_TEXT), "{}", prompts[0]);
}

#[gpui::test]
async fn the_note_is_stored_when_its_field_loses_focus_and_a_change_of_text_is_stored_once(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    // A window that is not active reports no focus changes.
    activate_window(&mut visual);

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    assert_eq!(stored_note(&id).text, "");
    click(&mut visual, PROMPT_DEPTH_SELECTOR);
    settle_stored_work(&mut visual);

    assert_eq!(stored_note(&id).text, NOTE_TEXT);
    let writes = Rc::new(RefCell::new(Vec::new()));
    let seen = writes.clone();
    let chips = composer_chips(&view, &visual);
    let _subscribed = visual.update(|_, cx| {
        cx.subscribe(&chips, move |_, event: &ChipEvent, _| {
            if let ChipEvent::AuthorNote { note, .. } = event {
                seen.borrow_mut().push(note.text.clone());
            }
        })
    });
    write_note(&mut visual, "Second thought.");
    click(&mut visual, PROMPT_DEPTH_SELECTOR);
    press(&mut visual, "escape");
    assert_eq!(stored_note(&id).text, "Second thought.");
    assert_eq!(*writes.borrow(), ["Second thought."]);
}

#[gpui::test]
async fn whitespace_only_text_clears_the_note_and_the_chip_goes_back_to_its_icon(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    press(&mut visual, "escape");
    assert!(!prompt_icon_only(&view, &visual));
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Prompt),
        "Assistant \u{b7} note at depth 4"
    );

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, " \n  ");
    press(&mut visual, "escape");

    assert_eq!(stored_note(&id).text, "");
    assert_eq!(
        stored_database().load_session(&id).unwrap().author_note,
        None
    );
    assert!(prompt_icon_only(&view, &visual));
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Assistant");
}

#[gpui::test]
async fn a_depth_outside_0_to_999_shows_an_error_and_is_not_stored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    assert!(rendered(&mut visual, PROMPT_DEPTH_ERROR_SELECTOR).is_none());

    for invalid in ["1000", "-1", "2.5", "many", ""] {
        click(&mut visual, PROMPT_DEPTH_SELECTOR);
        press(&mut visual, select_all());
        if invalid.is_empty() {
            press(&mut visual, "backspace");
        } else {
            paste_into_focus(&mut visual, invalid);
        }
        assert!(
            rendered(&mut visual, PROMPT_DEPTH_ERROR_SELECTOR).is_some(),
            "{invalid:?}"
        );
        assert_eq!(stored_note(&id).depth, 4, "{invalid:?}");
    }

    click(&mut visual, PROMPT_DEPTH_SELECTOR);
    press(&mut visual, select_all());
    paste_into_focus(&mut visual, "999");
    assert!(rendered(&mut visual, PROMPT_DEPTH_ERROR_SELECTOR).is_none());
    assert_eq!(stored_note(&id).depth, 999);
    press(&mut visual, select_all());
    paste_into_focus(&mut visual, "0");
    assert_eq!(stored_note(&id).depth, 0);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Prompt));
}

#[gpui::test]
async fn pinning_the_note_stores_it_and_disables_the_depth_field_until_it_is_unpinned(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);

    click(&mut visual, PROMPT_PIN_SELECTOR);
    settle_stored_work(&mut visual);

    let stored = stored_note(&id);
    assert!(stored.at_top);
    assert_eq!(stored.text, NOTE_TEXT);
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Prompt),
        "Assistant \u{b7} note at top"
    );
    click(&mut visual, PROMPT_DEPTH_SELECTOR);
    paste_into_focus(&mut visual, "9");
    assert_eq!(stored_note(&id).depth, 4);
    assert_eq!(
        composer_chips(&view, &visual).read_with(&visual, |chips, cx| chips.note_depth_text(cx)),
        Some("4".to_owned())
    );

    click(&mut visual, PROMPT_PIN_SELECTOR);
    settle_stored_work(&mut visual);
    assert!(!stored_note(&id).at_top);
    click(&mut visual, PROMPT_DEPTH_SELECTOR);
    press(&mut visual, select_all());
    paste_into_focus(&mut visual, "9");
    assert_eq!(stored_note(&id).depth, 9);
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Prompt),
        "Assistant \u{b7} note at depth 9"
    );
}

#[gpui::test]
async fn a_one_character_session_shows_its_cards_note_read_only(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    for card in [ADA_CARD, CORA_CARD] {
        import_card(&db, card);
    }
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &adamantine_core::session::Session::default())
        .expect("session is stored");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));
    allow_library_reads(&visual);

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    assert!(rendered(&mut visual, PROMPT_CARD_NOTE_SELECTOR).is_none());
    press(&mut visual, "escape");
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    assert!(rendered(&mut visual, PROMPT_CARD_NOTE_SELECTOR).is_none());
    press(&mut visual, "escape");

    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Cora Card")),
    );
    click(&mut visual, PROMPT_CHIP_SELECTOR);

    assert!(rendered(&mut visual, PROMPT_CARD_NOTE_SELECTOR).is_some());
    assert!(
        rendered(
            &mut visual,
            leak("Character's note \u{b7} depth 3".to_owned())
        )
        .is_some()
    );
    assert!(rendered(&mut visual, "Cora never lies.").is_some());
    assert!(rendered(&mut visual, PROMPT_EACH_SPEAKER_NOTE).is_none());
    assert_eq!(stored_note(&id).text, "");
    click(&mut visual, PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR);
    wait_until(&mut visual, |visual| !library_closed(&view, visual));
}

#[gpui::test]
async fn a_group_chat_says_each_speakers_card_note_is_added_on_their_turn(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    for card in [ADA_CARD, CORA_CARD] {
        import_card(&db, card);
    }
    let group = adamantine_core::session::Session {
        characters: ["Ada Lovelace", "Cora Card"]
            .map(|name| adamantine_core::group_chat::CharacterAttachment::new(character_id(name)))
            .into(),
        ..adamantine_core::session::Session::default()
    };
    let id = adamantine_core::session::generate_session_id();
    db.insert_session(&id, &group).expect("the group is stored");
    drop(db);
    let (_view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    click(&mut visual, PROMPT_CHIP_SELECTOR);

    assert!(rendered(&mut visual, leak(PROMPT_EACH_SPEAKER_NOTE.to_owned())).is_some());
    assert!(rendered(&mut visual, PROMPT_CARD_NOTE_SELECTOR).is_none());
}

#[gpui::test]
async fn slash_note_and_its_aliases_open_the_prompt_menu_with_the_keyboard_in_the_note(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);

    for command in ["/note", "/an", "/authornote"] {
        submit(&mut visual, command);
        assert_eq!(
            open_menu(&view, &visual),
            Some(ChipKind::Prompt),
            "{command}"
        );
        assert!(note_has_focus(&view, &mut visual), "{command}");
        press(&mut visual, select_all());
        paste_into_focus(&mut visual, command);
        press(&mut visual, "escape");
        assert_eq!(open_menu(&view, &visual), None);
        assert_eq!(stored_note(&id).text, command);
    }
}

#[gpui::test]
async fn expanding_the_note_shows_it_alone_and_escape_collapses_before_it_closes_the_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    assert!(rendered(&mut visual, leak(prompt_option(muse))).is_some());

    click(&mut visual, PROMPT_NOTE_EXPAND_SELECTOR);

    assert!(rendered(&mut visual, leak(prompt_option(muse))).is_none());
    assert!(rendered(&mut visual, PROMPT_NOTE_SELECTOR).is_some());
    assert!(note_has_focus(&view, &mut visual));
    press(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Prompt));
    assert!(rendered(&mut visual, leak(prompt_option(muse))).is_some());
    press(&mut visual, "escape");
    assert_eq!(open_menu(&view, &visual), None);
}

#[gpui::test]
async fn a_note_that_cannot_be_stored_says_so_on_the_chips(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    stored_database()
        .delete_session(&id)
        .expect("the session is deleted");

    press(&mut visual, "escape");

    let error = chips_value(&view, &visual, |chips| chips.error().map(str::to_owned));
    let error = error.expect("the failure is shown");
    assert!(
        error.starts_with("The author's note was not saved"),
        "{error}"
    );
}

fn run_command(view: &Entity<AppView>, visual: &mut VisualTestContext, name: &str) {
    let command = adamantine_core::commands::find(name).expect("a command");
    visual.update(|window, cx| {
        view.update(cx, |view, cx| view.run_command(command, window, cx));
    });
    settle_stored_work(visual);
}

#[gpui::test]
async fn a_note_open_when_another_session_opens_is_stored_for_its_own_session(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);

    run_command(&view, &mut visual, "/clear");

    let second = open_id(&view, &visual).expect("a session is open");
    assert_ne!(second, first);
    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(stored_note(&first).text, NOTE_TEXT);
    assert_eq!(stored_note(&second).text, "");
}

#[gpui::test]
async fn a_note_open_when_another_chip_menu_opens_is_stored_first(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);

    let chips = composer_chips(&view, &visual);
    visual
        .update(|window, cx| {
            chips.update(cx, |chips, cx| {
                chips.open_menu(ChipKind::Sampling, window, cx)
            })
        })
        .expect("the sampling menu opens");
    settle_stored_work(&mut visual);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    assert_eq!(stored_note(&id).text, NOTE_TEXT);
}

#[gpui::test]
async fn a_note_that_was_not_stored_is_stored_again_when_the_menu_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    stored_database()
        .execute_batch(
            "CREATE TRIGGER refuse_note BEFORE UPDATE OF author_note ON sessions
             BEGIN SELECT RAISE(ABORT, 'refused by test'); END;",
        )
        .expect("the trigger is created");
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    click(&mut visual, PROMPT_DEPTH_SELECTOR);
    press(&mut visual, select_all());
    paste_into_focus(&mut visual, "6");
    settle_stored_work(&mut visual);
    assert!(chips_value(&view, &visual, |chips| chips.error().is_some()));
    assert_eq!(stored_note(&id).text, "");
    stored_database()
        .execute_batch("DROP TRIGGER refuse_note")
        .expect("the trigger is dropped");

    press(&mut visual, "escape");
    settle_stored_work(&mut visual);

    let stored = stored_note(&id);
    assert_eq!((stored.text.as_str(), stored.depth), (NOTE_TEXT, 6));
}

#[gpui::test]
async fn the_prompt_chip_shows_its_icon_while_another_sessions_prompts_load(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));
    new_blank_chat(&mut visual);
    let chips = composer_chips(&view, &visual);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = seen.clone();
    let _watch = visual.update(|_, cx| {
        cx.observe(&chips, move |chips, cx| {
            let chips = chips.read(cx);
            record.borrow_mut().push((
                chips.icon_only(ChipKind::Prompt),
                chips.label(ChipKind::Prompt).to_string(),
            ));
        })
    });

    click_row(&mut visual, &first);

    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Muse");
    let seen = seen.borrow();
    assert!(
        seen.contains(&(true, "The system prompts are loading".to_owned())),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .all(|(icon_only, label)| *icon_only || label == "Muse"),
        "{seen:?}"
    );
}

#[gpui::test]
async fn with_no_session_open_the_prompt_chip_says_there_is_no_prompt_not_that_one_loads(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_window, view, visual) = open_visual_app(cx, Config::default());

    assert_eq!(chosen_roles(&view, &visual), None);
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Prompt),
        "No system prompt"
    );
}

#[gpui::test]
async fn a_prompt_menu_reopened_while_its_note_is_stored_starts_from_that_note(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    let (release, holder) = hold_write_lock();

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(open_menu(&view, &visual), None);
    let chip = rendered(&mut visual, PROMPT_CHIP_SELECTOR).expect("the chip renders");
    visual.simulate_click(chip.center(), Modifiers::none());
    visual.run_until_parked();

    let note = composer_chips(&view, &visual).read_with(&visual, |chips, cx| chips.note_text(cx));
    assert_eq!(note.as_deref(), Some(NOTE_TEXT));
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    assert_eq!(stored_note(&id).text, NOTE_TEXT);
}

#[gpui::test]
async fn the_prompt_menu_stays_inside_a_short_window_and_scrolls(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_prompts();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));

    click(&mut visual, PROMPT_CHIP_SELECTOR);

    let menu = rendered(&mut visual, CHIP_MENU_SELECTOR).expect("the menu renders");
    let chip = rendered(&mut visual, PROMPT_CHIP_SELECTOR).expect("the chip renders");
    assert!(menu.top() >= px(0.), "{menu:?}");
    assert!(menu.bottom() <= chip.top(), "{menu:?} over {chip:?}");
}

#[gpui::test]
async fn a_note_typed_when_the_window_is_closed_is_stored_before_the_window_goes(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    assert_eq!(stored_note(&id).text, "");

    assert!(!visual.simulate_close(), "the window waits for the backup");
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

    assert_eq!(stored_note(&id).text, NOTE_TEXT);
}

#[gpui::test]
async fn a_note_typed_when_a_quit_signal_arrives_is_stored_before_the_window_goes(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (window, _view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);

    let answered = cx.update(|cx| answer_quit_signal(window, cx));

    assert_eq!(answered, std::ops::ControlFlow::Continue(()));
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(stored_note(&id).text, NOTE_TEXT);
}

#[gpui::test]
async fn a_note_typed_after_the_close_backup_failed_is_stored_by_the_next_close(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    // A file where the backups directory belongs makes the close backup fail.
    std::fs::write(adamantine_config::data_dir().join("backups"), "").expect("file is written");
    assert!(!visual.simulate_close(), "the window waits for the backup");
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
    });
    press(&mut visual, "escape");
    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_none());

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    assert_eq!(stored_note(&id).text, "");

    assert!(
        !visual.simulate_close(),
        "the window waits for the note to be stored"
    );
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

    assert_eq!(stored_note(&id).text, NOTE_TEXT);
}

#[gpui::test]
async fn a_close_asked_for_again_while_the_note_is_stored_closes_at_once(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    // A file where the backups directory belongs makes the close backup fail.
    std::fs::write(adamantine_config::data_dir().join("backups"), "").expect("file is written");
    assert!(!visual.simulate_close(), "the window waits for the backup");
    wait_until(&mut visual, |visual| {
        rendered(visual, FEEDBACK_REPORT_SELECTOR).is_some()
    });
    press(&mut visual, "escape");
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);

    assert!(
        !visual.simulate_close(),
        "the window waits for the note to be stored"
    );
    assert!(visual.simulate_close(), "asking again closes at once");

    settle_stored_work(&mut visual);
    assert_eq!(stored_note(&id).text, NOTE_TEXT);
}

#[gpui::test]
async fn f2_edits_the_highlighted_row_and_new_item_keys_start_a_new_one_in_the_character_and_persona_menus(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    pick(
        &mut visual,
        CHARACTER_CHIP_SELECTOR,
        character_option(Some("Ada Lovelace")),
    );

    for (chip, kind, cancel, edited, new) in [
        (
            CHARACTER_CHIP_SELECTOR,
            ChipKind::Character,
            CHARACTER_EDITOR_CANCEL_SELECTOR,
            "Library / Characters / Ada Lovelace",
            "Library / Characters / New character",
        ),
        (
            PERSONA_CHIP_SELECTOR,
            ChipKind::Persona,
            PERSONA_EDITOR_CANCEL_SELECTOR,
            "Library / Personas / Charles",
            "Library / Personas / New persona",
        ),
    ] {
        click(&mut visual, chip);
        // The row for no choice has nothing to edit.
        press(&mut visual, "down f2");
        assert_eq!(open_menu(&view, &visual), Some(kind), "{kind:?}");
        assert!(library_closed(&view, &visual), "{kind:?}");

        press(&mut visual, "down f2");
        assert_eq!(
            editor_breadcrumb(&view, &visual).as_deref(),
            Some(edited),
            "{kind:?}"
        );
        assert_eq!(open_menu(&view, &visual), None, "{kind:?}");
        click(&mut visual, cancel);
        assert!(library_closed(&view, &visual), "{kind:?}");

        click(&mut visual, chip);
        press(&mut visual, NEW_ITEM_KEYS);
        assert_eq!(
            editor_breadcrumb(&view, &visual).as_deref(),
            Some(new),
            "{kind:?}"
        );
        click(&mut visual, cancel);
        assert!(library_closed(&view, &visual), "{kind:?}");
    }
}
