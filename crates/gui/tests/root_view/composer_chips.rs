//! The composer controls, the replacement character picker and the roles a new chat starts with.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::data_operation::DataOperation;
use adamantine_app::sampling_parameters::Parameter;
use adamantine_app::sessions_store;
use adamantine_core::config::Config;
use adamantine_core::persona::PersonaId;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::session::Role;
use adamantine_core::system_prompt::{ASSISTANT_SYSTEM_PROMPT_ID, ROLEPLAY_SYSTEM_PROMPT_ID};
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    CHOOSE_CHARACTER_SELECTOR, COMPOSER_CARD_SELECTOR, COMPOSER_SELECTOR, DOCKED_BANNER_SELECTOR,
    MESSAGE_LIST_SELECTOR, REVIEW_SESSION_ROLES_SELECTOR, SEND_SELECTOR,
};
use adamantine_gui::composer_chips::{
    CHECKED_CHOICE_SELECTOR, CHIP_MENU_SELECTOR, ChipEvent, ChipKind, PROMPT_CARD_LINE_SELECTOR,
    PROMPT_CARD_NOTE_EDIT_CHARACTER_SELECTOR, PROMPT_CARD_NOTE_SELECTOR, PROMPT_CHIP_SELECTOR,
    PROMPT_DEPTH_ERROR_SELECTOR, PROMPT_DEPTH_SELECTOR, PROMPT_EACH_SPEAKER_NOTE,
    PROMPT_EDIT_CHARACTER_SELECTOR, PROMPT_NEW_SELECTOR, PROMPT_NOTE_EXPAND_SELECTOR,
    PROMPT_NOTE_MARK_SELECTOR, PROMPT_NOTE_SELECTOR, SAMPLING_CHIP_SELECTOR,
    WORLD_BOOKS_CHIP_SELECTOR, prompt_duplicate_selector, prompt_edit_selector,
    prompt_option_selector, sampling_option_selector,
};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR};
use adamantine_gui::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::editor::{EDITOR_CANCEL_SELECTOR, EDITOR_NAME_SELECTOR};
use adamantine_gui::panes::CHAT_SELECTOR;
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, answer_quit_signal};
use gpui::{
    Decorations, Entity, Keystroke, Modifiers, Pixels, ScrollDelta, ScrollEvent, TestAppContext,
    Tiling, VisualTestContext, WindowHandle, point, px, size,
};
use gpui_component::{Root, window_paddings};
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::message_edits::two_chats;
use crate::support::*;

#[gpui::test]
async fn message_headers_have_the_stored_pictures_of_the_sessions_authors(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    // Bob is no longer among the session's characters.
    let (startup, _) = store_cast_session(
        &[ADA_NAME],
        Some(CHARLES_NAME),
        &[
            (Role::User, None),
            (Role::Assistant, None),
            (Role::Assistant, Some(BOB_NAME)),
        ],
    );
    let db = stored_database();
    // Ada and Charles share one picture, whose bytes are read once.
    db.set_persona_picture(&persona_id(CHARLES_NAME), b"shared")
        .expect("the persona picture is stored");
    for (name, picture) in [(ADA_NAME, b"shared"), (BOB_NAME, b"builds")] {
        db.set_character_picture(&character_id(name), picture)
            .expect("the character picture is stored");
    }

    let (view, visual) = open_visual_app_with(cx, startup);

    let pictures = [0, 1, 2].map(|index| {
        chat_value(&view, &visual, |chat, cx| chat.message_header(index, cx))
            .and_then(|header| header.picture)
            .map(|picture| picture.bytes.clone())
    });
    assert_eq!(
        pictures,
        [b"shared", b"shared", b"builds"].map(|bytes| Some(bytes.to_vec()))
    );
}

#[gpui::test]
async fn an_unchanged_persona_picture_is_not_read_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id) =
        startup_with_chosen_roles(&[(Role::User, "Hello")], None, Some(CHARLES_NAME));
    let picture = include_bytes!("../../../cli/tests/fixtures/ada-card.png");
    stored_database()
        .set_persona_picture(&persona_id(CHARLES_NAME), picture)
        .expect("the persona picture is stored");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let shown = |visual: &VisualTestContext| {
        chat_value(&view, visual, |chat, cx| chat.message_header(0, cx))
            .and_then(|header| header.picture)
            .expect("the message has the persona picture")
    };
    let first = shown(&visual);
    // Bytes that change under the same content key show up only if they are read again.
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute("UPDATE personas SET picture_png = x'00'", [])
        .expect("the bytes are replaced");

    click_row(&mut visual, &id);

    assert!(Arc::ptr_eq(&first, &shown(&visual)));
}

#[gpui::test]
async fn the_characters_are_listed_only_while_a_deleted_one_can_be_replaced(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_deleted_character(&[], None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let listed = |visual: &VisualTestContext| {
        chips_value(&view, visual, |chips| {
            let names = chips.characters().iter().map(|entry| entry.name.clone());
            names.collect::<Vec<_>>()
        })
    };
    assert_eq!(listed(&visual), [BOB_NAME]);

    new_blank_chat(&view, &mut visual);
    assert_eq!(listed(&visual), [""; 0]);

    click_row(&mut visual, &id);
    assert_eq!(listed(&visual), [BOB_NAME]);
}

#[gpui::test]
async fn replacing_a_deleted_character_changes_the_session_and_the_next_prompt_carries_the_card(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_deleted_character(&[], Some("Charles"));
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);

    pick(
        &mut visual,
        CHOOSE_CHARACTER_SELECTOR,
        character_option("Bob Builder"),
    );

    assert_eq!(
        stored_roles(&id),
        (Some("Bob Builder".to_owned()), Some("Charles".to_owned()))
    );
    assert_eq!(
        stored_sessions()[0].character.as_deref(),
        Some("Bob Builder")
    );
    assert_eq!(chat_shows(&view, &visual), Some((CHAT_NAME.to_owned(), 0)));
    send_message(&view, &mut visual, "How are you?");
    let prompts = completion_prompts(&runtime, &server);
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("A builder."), "{}", prompts[0]);
    assert!(
        prompts[0].contains("\nAn inventor of engines.")
            && !prompts[0].contains("The user's name is"),
        "{}",
        prompts[0]
    );
    assert!(prompts[0].contains("How are you?"), "{}", prompts[0]);
}

#[gpui::test]
async fn replacing_the_deleted_character_of_a_session_with_messages_leaves_them_as_they_are(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_deleted_character(
        &[
            (Role::User, "Is anyone there?"),
            (Role::Assistant, "Yes, I am here."),
        ],
        None,
    );
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let before = shown_messages(&view, &visual);

    pick(
        &mut visual,
        CHOOSE_CHARACTER_SELECTOR,
        character_option("Bob Builder"),
    );

    assert_eq!(stored_roles(&id).0.as_deref(), Some("Bob Builder"));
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
}

#[gpui::test]
async fn sending_from_the_start_screen_links_the_assistant_prompt(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);

    submit(&mut visual, "/clear");
    assert_eq!(open_id(&view, &visual), None);
    submit(&mut visual, "Hello");
    wait_for_idle_chat(&view, &mut visual);

    let created = open_id(&view, &visual).expect("the new session is open");
    assert_ne!(created, first);
    assert_eq!(stored_roles(&created), (None, None));
    assert_eq!(linked_prompt(&created).id, ASSISTANT_SYSTEM_PROMPT_ID);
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

    new_blank_chat(&view, &mut visual);

    let blank = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(blank, first);
    assert_eq!(stored_roles(&blank), (None, Some("Charles".to_owned())));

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
async fn a_default_persona_that_is_not_stored_refuses_new_chats_and_says_so(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_roles(&[]);
    save_chat_config(&server, Some(&PersonaId::generate()));
    let (view, mut visual) = open_visual_app_with(cx, startup);

    submit(&mut visual, "/clear");
    submit(&mut visual, "Hello");
    let plain = chat_error(&view, &visual).expect("the refusal is shown");

    assert!(
        plain.contains("Default persona in Settings › General"),
        "{plain}"
    );
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(stored_sessions()[0].id, first);
    assert_eq!(open_id(&view, &visual), None);
}

#[gpui::test]
async fn an_unreadable_card_is_listed_but_cannot_be_chosen_and_the_others_still_can(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_deleted_character(&[], None);
    import_card(&stored_database(), GRACE_CARD);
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
            ("Bob Builder".to_owned(), true),
            ("Grace Hopper".to_owned(), false)
        ]
    );
    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);
    click(&mut visual, leak(character_option("Bob Builder")));
    assert_eq!(stored_roles(&id).0.as_deref(), Some("Ada Lovelace"));
    assert!(replacement_open(&view, &visual));

    click(&mut visual, leak(character_option("Grace Hopper")));

    assert_eq!(stored_roles(&id).0.as_deref(), Some("Grace Hopper"));
}

#[gpui::test]
async fn the_arrows_skip_an_unreadable_card_row_so_f2_opens_no_editor_for_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_deleted_character(&[], None);
    import_card(&stored_database(), GRACE_CARD);
    corrupt_stored_card("Bob Builder");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);
    assert!(rendered(&mut visual, leak(character_option("Bob Builder"))).is_some());
    press(&mut visual, "f2");
    assert!(replacement_open(&view, &visual));
    assert!(library_closed(&view, &visual));

    press(&mut visual, "down f2");

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / Grace Hopper"),
        "the first row is Bob's, which the arrow passes over"
    );
}

#[gpui::test]
async fn when_the_characters_cannot_be_listed_the_open_session_explains_its_role_problem(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_chosen_roles(&[], Some("Ada Lovelace"), None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    new_blank_chat(&view, &mut visual);
    let second = open_id(&view, &visual).expect("the new chat is open");
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch("ALTER TABLE characters RENAME TO characters_gone")
        .expect("the table is renamed");

    click_row(&mut visual, &first);

    assert_eq!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(
        roles_error(&view, &visual),
        None,
        "the banner alone says it: no list of characters is on offer"
    );
    let banner = rendered(&mut visual, DOCKED_BANNER_SELECTOR).unwrap();
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).unwrap();
    assert!(banner.bottom() <= composer.top());
    let button = rendered(&mut visual, REVIEW_SESSION_ROLES_SELECTOR).unwrap();
    let viewport = visual.update(|window, _| window.viewport_size());
    assert!(
        button.right() <= viewport.width && button.bottom() <= viewport.height,
        "{button:?} falls outside {viewport:?}"
    );

    click_row(&mut visual, &second);
    draw_again(&mut visual);
    assert_eq!(open_id(&view, &visual), Some(second));
    assert_eq!(rendered(&mut visual, REVIEW_SESSION_ROLES_SELECTOR), None);
}

#[gpui::test]
async fn review_roles_opens_the_library_and_no_chip_menu(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first) = startup_with_chosen_roles(&[], Some(ADA_NAME), Some(CHARLES_NAME));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    new_blank_chat(&view, &mut visual);
    corrupt_stored_persona(CHARLES_NAME);
    click_row(&mut visual, &first);

    click(&mut visual, REVIEW_SESSION_ROLES_SELECTOR);

    wait_until(&mut visual, |visual| !library_closed(&view, visual));
    assert_eq!(open_menu(&view, &visual), None);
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
    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));

    press(&mut visual, "escape");

    assert_eq!(open_menu(&view, &visual), None);
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));
    assert!(chevron_rendered(&mut visual, ChipKind::Sampling, false));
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

    click(&mut visual, SAMPLING_CHIP_SELECTOR);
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
    click(&mut visual, SAMPLING_CHIP_SELECTOR);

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
async fn the_sampling_chip_follows_world_books_and_chooses_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_chosen_roles(&[], Some("Ada Lovelace"), None);
    let creative = store_preset(&stored_database(), "Creative", 1.3);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    focus_composer(&mut visual);

    press(&mut visual, "tab tab");
    assert!(chip_focused(&view, &mut visual, ChipKind::WorldBooks));
    press(&mut visual, "tab");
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
    assert!(chip_focused(&view, &mut visual, ChipKind::WorldBooks));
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

    new_blank_chat(&view, &mut visual);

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
    new_blank_chat(&view, &mut visual);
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

const CHIPS: [&str; 3] = [
    WORLD_BOOKS_CHIP_SELECTOR,
    SAMPLING_CHIP_SELECTOR,
    PROMPT_CHIP_SELECTOR,
];

/// What the smallest window leaves the app where the platform draws its shadow inside it.
const SMALLEST_CONTENT: (f32, f32) = (MIN_WINDOW_WIDTH - 40., MIN_WINDOW_HEIGHT - 40.);
/// The row that the chips' own tests fit the app's words in.
const NORMAL_ROW: Pixels = px(437.);
const LONG_PRESET: &str = "A sampling preset with a very long name";

/// Opens a chat with Ada in `window`, with [`LONG_PRESET`] stored. Returns the preset's id too.
fn open_chat_with_presets(
    cx: &mut TestAppContext,
    (width, height): (f32, f32),
) -> (Entity<AppView>, VisualTestContext, Uuid) {
    let (startup, _) = startup_with_chosen_roles(&[], Some("Ada Lovelace"), Some("Charles"));
    let long = store_preset(&stored_database(), LONG_PRESET, 1.3);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(size(px(width), px(height)));
    draw_again(&mut visual);
    (view, visual, long)
}

#[gpui::test]
async fn the_chips_take_one_row_and_leave_a_narrow_chat_to_the_conversation(
    cx: &mut TestAppContext,
) {
    for window in [
        SMALLEST_CONTENT,
        (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT),
        (1200., 800.),
        (1920., 1080.),
    ] {
        let _data_dir = isolated_data_dir();
        let (_view, mut visual, long) = open_chat_with_presets(cx, window);
        pick(
            &mut visual,
            SAMPLING_CHIP_SELECTOR,
            sampling_option_selector(long),
        );

        let chat = bounds_of(&mut visual, CHAT_SELECTOR);
        let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
        let composer = chat.bottom() - card.top();
        assert!(
            composer <= chat.size.height * 0.4,
            "{composer} of {} at {window:?}",
            chat.size.height
        );
        let mut row = CHIPS.map(|chip| bounds_of(&mut visual, chip)).to_vec();
        let width = row[2].right() - row[0].left();
        assert!(
            width <= NORMAL_ROW * 1.3,
            "{width}: the chips stay together"
        );
        row.push(bounds_of(&mut visual, SEND_SELECTOR));
        assert!(row[0].left() >= card.left(), "{row:?} at {window:?}");
        for pair in row.windows(2) {
            assert!(
                pair[0].right() <= pair[1].left()
                    && pair[0].center().y == pair[1].center().y
                    && pair[0].size.width > px(0.),
                "{row:?} at {window:?}"
            );
        }
    }
}

#[gpui::test]
async fn opening_a_chip_menu_preserves_widths_and_a_longer_label_keeps_the_send_button_in_place(
    cx: &mut TestAppContext,
) {
    for window in [(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT), (1200., 800.)] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual, long) = open_chat_with_presets(cx, window);
        let places = |visual: &mut VisualTestContext| {
            let around = [MESSAGE_LIST_SELECTOR, COMPOSER_CARD_SELECTOR, SEND_SELECTOR];
            (
                around.map(|selector| bounds_of(visual, selector)),
                CHIPS.map(|selector| bounds_of(visual, selector)),
            )
        };
        let before = places(&mut visual);

        click(&mut visual, SAMPLING_CHIP_SELECTOR);
        assert_eq!(places(&mut visual), before, "menu open at {window:?}");
        click(&mut visual, leak(sampling_option_selector(long)));
        assert_eq!(chip_label(&view, &visual, ChipKind::Sampling), LONG_PRESET);
        assert_eq!(
            places(&mut visual).0,
            before.0,
            "another preset at {window:?}"
        );
        pick(
            &mut visual,
            PROMPT_CHIP_SELECTOR,
            prompt_option(ASSISTANT_SYSTEM_PROMPT_ID),
        );
        assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Assistant");
        assert_eq!(
            places(&mut visual).0,
            before.0,
            "another prompt at {window:?}"
        );
    }
}

#[gpui::test]
async fn a_chip_without_room_for_its_label_keeps_its_name_and_its_menu(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, long) =
        open_chat_with_presets(cx, (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT));
    pick(
        &mut visual,
        SAMPLING_CHIP_SELECTOR,
        sampling_option_selector(long),
    );

    visual.simulate_accessibility_activation();
    draw_again(&mut visual);
    let spoken = visual
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("the accessibility tree is built");
    let name = format!("Sampling preset: {LONG_PRESET}");
    assert!(spoken.contains(&name), "{name}: {spoken}");
    hover(&mut visual, SAMPLING_CHIP_SELECTOR);
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();
    assert!(rendered(&mut visual, leak(name)).is_some());

    let mut presses = 0;
    while !chip_focused(&view, &mut visual, ChipKind::Sampling) {
        press(&mut visual, "tab");
        presses += 1;
        assert!(presses < 20, "Tab never reaches the chip");
    }
    press(&mut visual, "enter");
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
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
    assert_eq!(row_labels(&view, &visual), ["Creative", "Default", "Warm"]);
    press(&mut visual, "escape");

    let stored = stored_database()
        .list_sampling_presets()
        .expect("presets are listed");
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
pub(crate) const GRACE_CARD: &str = r#"{"spec": "chara_card_v2", "data": {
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
pub(crate) fn startup_with_prompts() -> (Startup, String, Uuid) {
    startup_with_prompts_for(None)
}

/// [`startup_with_prompts`] whose session was created with the card named `character`.
fn startup_with_prompts_for(character: Option<&str>) -> (Startup, String, Uuid) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let cards = [ADA_CARD, GRACE_CARD, MARGARET_CARD].map(|card| import_card(&db, card));
    let muse = Uuid::new_v4();
    db.insert_system_prompt(muse, "Muse", MUSE_BODY)
        .expect("the prompt is stored");
    let id = adamantine_core::session::generate_session_id();
    let session = adamantine_core::session::Session {
        characters: character
            .map(|name| {
                let [ada, grace, margaret] = cards;
                match name {
                    "Ada Lovelace" => ada,
                    "Grace Hopper" => grace,
                    "Margaret Hamilton" => margaret,
                    other => panic!("no card is named {other:?}"),
                }
            })
            .map(adamantine_core::group_chat::CharacterAttachment::new)
            .into_iter()
            .collect(),
        ..adamantine_core::session::Session::default()
    };
    db.insert_session(&id, &session, None)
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

pub(crate) fn prompt_option(id: Uuid) -> String {
    prompt_option_selector(id)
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
async fn the_prompt_chip_names_the_linked_prompt_and_checks_it_in_its_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let composer = rendered(&mut visual, COMPOSER_SELECTOR).expect("the composer renders");
    let chip = rendered(&mut visual, PROMPT_CHIP_SELECTOR).expect("the chip renders");
    assert!(chip.top() >= composer.bottom(), "{chip:?}");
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
    assert!(rendered(&mut visual, PROMPT_CARD_LINE_SELECTOR).is_none());

    click(&mut visual, leak(prompt_option(muse)));

    assert_eq!(open_menu(&view, &visual), None);
    assert_eq!(linked_prompt(&id).id, muse);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Muse");
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    let checked = rendered(&mut visual, CHECKED_CHOICE_SELECTOR).expect("a row is checked");
    let row = rendered(&mut visual, leak(prompt_option(muse))).expect("the row renders");
    assert!(row.contains(&checked.center()));

    click(&mut visual, leak(prompt_option(ASSISTANT_SYSTEM_PROMPT_ID)));
    assert_eq!(linked_prompt(&id).id, ASSISTANT_SYSTEM_PROMPT_ID);
}

#[gpui::test]
async fn choosing_a_prompt_relinks_the_session_and_a_character_session_keeps_its_definition(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts_for(Some("Ada Lovelace"));
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);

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
async fn replacing_a_deleted_character_keeps_a_custom_prompt_link(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts_for(Some("Ada Lovelace"));
    adamantine_app::characters::delete_character(
        &mut stored_database(),
        &character_id("Ada Lovelace"),
    )
    .expect("the card is deleted");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(linked_prompt(&id).id, ROLEPLAY_SYSTEM_PROMPT_ID);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Roleplay");
    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));

    pick(
        &mut visual,
        CHOOSE_CHARACTER_SELECTOR,
        character_option("Grace Hopper"),
    );

    assert_eq!(stored_roles(&id).0.as_deref(), Some("Grace Hopper"));
    assert_eq!(linked_prompt(&id).id, muse);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Muse");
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
    click(&mut visual, EDITOR_NAME_SELECTOR);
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
async fn duplicate_from_the_chip_copies_the_row_without_picking_it_first(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    click(&mut visual, leak(prompt_duplicate_selector(muse)));
    wait_until(&mut visual, |visual| {
        rendered(visual, "system-prompt-editor").is_some()
    });
    assert_eq!(linked_prompt(&id).id, ASSISTANT_SYSTEM_PROMPT_ID);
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
}

#[gpui::test]
async fn edit_from_the_chip_opens_an_unlinked_prompt_and_keeps_the_link(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    click(&mut visual, leak(prompt_edit_selector(muse)));
    wait_until(&mut visual, |visual| {
        rendered(visual, "system-prompt-editor").is_some()
    });
    click(&mut visual, EDITOR_NAME_SELECTOR);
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

    assert_eq!(stored_prompt_named("Muse revised").id, muse);
    assert_eq!(linked_prompt(&id).id, ASSISTANT_SYSTEM_PROMPT_ID);
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Assistant");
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
        new_chat_with(&view, &mut visual, name);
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

    new_chat_with(&view, &mut visual, "Grace Hopper");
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
    let (startup, _, _) = startup_with_prompts_for(Some("Grace Hopper"));
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);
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
    assert!(
        view.read_with(&visual, |view, _| view.library().is_none()),
        "a Library with no editor to show is not opened"
    );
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
    db.insert_session(&id, &group, None)
        .expect("the group is stored");
    drop(db);
    let (_view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    click(&mut visual, PROMPT_CHIP_SELECTOR);

    assert_eq!(linked_prompt(&id).id, ROLEPLAY_SYSTEM_PROMPT_ID);
    assert!(rendered(&mut visual, "Each speaker's card may override this").is_some());
    assert!(rendered(&mut visual, PROMPT_EDIT_CHARACTER_SELECTOR).is_none());
}

#[gpui::test]
async fn the_prompt_chip_follows_the_sampling_chip_in_tab_order(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, muse) = startup_with_prompts_for(Some("Ada Lovelace"));
    let (view, mut visual) = open_visual_app_with(cx, startup);
    focus_composer(&mut visual);

    press(&mut visual, "tab tab tab tab");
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
    assert!(chip_focused(&view, &mut visual, ChipKind::Sampling));
}

#[gpui::test]
async fn the_prompt_chip_shows_each_sessions_own_prompt(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, first, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));

    new_blank_chat(&view, &mut visual);

    assert_ne!(open_id(&view, &visual), Some(first.clone()));
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Assistant");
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

fn select_all() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    }
}

/// Opens the Prompt menu, focuses the note field and puts `text` in it, replacing what it held.
pub(crate) fn write_note(visual: &mut VisualTestContext, text: &str) {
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
    let (startup, id, _) = startup_with_prompts_for(Some("Ada Lovelace"));
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), startup);

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    let menu = rendered(&mut visual, CHIP_MENU_SELECTOR).expect("the menu renders");
    let chip = rendered(&mut visual, PROMPT_CHIP_SELECTOR).expect("the chip renders");
    assert!(menu.bottom() <= chip.top(), "{menu:?} over {chip:?}");
    for selector in [
        PROMPT_NOTE_SELECTOR,
        PROMPT_NOTE_EXPAND_SELECTOR,
        PROMPT_DEPTH_SELECTOR,
        PROMPT_NEW_SELECTOR,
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
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Prompt),
        "Roleplay, note at depth 4"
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
async fn row_shortcuts_do_nothing_while_the_note_or_its_depth_is_edited(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    press(&mut visual, "down");

    for field in [PROMPT_NOTE_SELECTOR, PROMPT_DEPTH_SELECTOR] {
        for keys in ["f2", DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS] {
            click(&mut visual, field);
            press(&mut visual, keys);
            assert_eq!(
                open_menu(&view, &visual),
                Some(ChipKind::Prompt),
                "{keys} in {field}"
            );
            assert!(library_closed(&view, &visual), "{keys} in {field}");
        }
    }
    let prompt = chip_label(&view, &visual, ChipKind::Prompt);
    click(&mut visual, PROMPT_DEPTH_SELECTOR);
    press(&mut visual, "enter");
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Prompt));
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), prompt);

    click(&mut visual, PROMPT_NOTE_EXPAND_SELECTOR);
    click(&mut visual, PROMPT_NOTE_SELECTOR);
    press(&mut visual, NEW_ITEM_KEYS);
    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Prompt));
}

#[gpui::test]
async fn whitespace_only_text_clears_the_note_and_the_chip_names_only_the_prompt(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    press(&mut visual, "escape");
    assert_eq!(
        chip_label(&view, &visual, ChipKind::Prompt),
        "Assistant, note at depth 4"
    );
    for width in [MIN_WINDOW_WIDTH, 1200.] {
        visual.simulate_resize(size(px(width), px(800.)));
        draw_again(&mut visual);
        assert!(rendered(&mut visual, PROMPT_NOTE_MARK_SELECTOR).is_some());
    }

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, " \n  ");
    press(&mut visual, "escape");

    assert_eq!(stored_note(&id).text, "");
    assert_eq!(
        stored_database().load_session(&id).unwrap().author_note,
        None
    );
    assert_eq!(chip_label(&view, &visual, ChipKind::Prompt), "Assistant");
    assert_eq!(rendered(&mut visual, PROMPT_NOTE_MARK_SELECTOR), None);
}

#[gpui::test]
async fn a_depth_outside_0_to_999_shows_an_error_and_is_not_stored(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    assert!(rendered(&mut visual, PROMPT_DEPTH_ERROR_SELECTOR).is_none());
    let depth = bounds_of(&mut visual, PROMPT_DEPTH_SELECTOR);
    let menu = bounds_of(&mut visual, CHIP_MENU_SELECTOR);
    assert!(rendered(&mut visual, "0 = top").is_some());
    visual.simulate_accessibility_activation();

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
        assert!(rendered(&mut visual, "0 to 999").is_some(), "{invalid:?}");
        assert!(rendered(&mut visual, "0 = top").is_none(), "{invalid:?}");
        assert!(rendered(&mut visual, "prompt-note-depth-error-details").is_none());
        let tree = visual
            .update(|window, _| window.debug_a11y_tree_json())
            .expect("the accessibility tree is built");
        let tree: serde_json::Value = serde_json::from_str(&tree).expect("the tree is JSON");
        assert!(tree["nodes"].as_object().unwrap().values().any(|node| {
            node["aria"]["role"] == "Alert"
                && node["aria"]["label"] == "Enter a whole number from 0 to 999"
        }));
        assert_eq!(
            bounds_of(&mut visual, PROMPT_DEPTH_SELECTOR),
            depth,
            "{invalid:?}"
        );
        assert_eq!(
            bounds_of(&mut visual, CHIP_MENU_SELECTOR),
            menu,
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
    db.insert_session(&id, &adamantine_core::session::Session::default(), None)
        .expect("session is stored");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));
    allow_library_reads(&visual);

    click(&mut visual, PROMPT_CHIP_SELECTOR);
    assert!(rendered(&mut visual, PROMPT_CARD_NOTE_SELECTOR).is_none());
    press(&mut visual, "escape");
    new_chat_with(&view, &mut visual, "Ada Lovelace");
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    assert!(rendered(&mut visual, PROMPT_CARD_NOTE_SELECTOR).is_none());
    press(&mut visual, "escape");

    new_chat_with(&view, &mut visual, "Cora Card");
    let id = open_id(&view, &visual).expect("the new chat is open");
    click(&mut visual, PROMPT_CHIP_SELECTOR);

    assert!(rendered(&mut visual, PROMPT_CARD_NOTE_SELECTOR).is_some());
    assert!(rendered(&mut visual, "Character's note at depth 3").is_some());
    assert!(rendered(&mut visual, "Cora never lies.").is_some());
    assert!(rendered(&mut visual, PROMPT_EACH_SPEAKER_NOTE).is_none());
    assert!(rendered(&mut visual, PROMPT_EDIT_CHARACTER_SELECTOR).is_none());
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
    db.insert_session(&id, &group, None)
        .expect("the group is stored");
    drop(db);
    let (_view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    click(&mut visual, PROMPT_CHIP_SELECTOR);

    assert!(rendered(&mut visual, leak(PROMPT_EACH_SPEAKER_NOTE.to_owned())).is_some());
    assert!(rendered(&mut visual, PROMPT_CARD_NOTE_SELECTOR).is_none());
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
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);

    press(&mut visual, "escape");

    assert_eq!(bounds_of(&mut visual, COMPOSER_CARD_SELECTOR), card);
    assert!(rendered(&mut visual, "composer-chips-error").is_some());

    let error = chips_value(&view, &visual, |chips| chips.error().map(str::to_owned));
    let error = error.expect("the failure is shown");
    assert!(
        error.starts_with("The author's note was not saved"),
        "{error}"
    );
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

    new_blank_chat(&view, &mut visual);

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

    click(&mut visual, SAMPLING_CHIP_SELECTOR);
    settle_stored_work(&mut visual);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Sampling));
    assert_eq!(stored_note(&id).text, NOTE_TEXT);
}

const REFUSE_NOTES: &str = "CREATE TRIGGER refuse_note BEFORE UPDATE OF author_note ON sessions
     BEGIN SELECT RAISE(ABORT, 'refused by test'); END;";

#[gpui::test]
async fn a_note_that_was_not_stored_is_stored_again_when_the_menu_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    stored_database()
        .execute_batch(REFUSE_NOTES)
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
async fn why_a_change_was_refused_during_a_round_is_said_until_one_is_stored(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["A1", "B1"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        GroupSetup::default(),
        &[],
        None,
    );
    let refused = |visual: &VisualTestContext| {
        chips_value(&view, visual, |chips| {
            chips
                .error()
                .is_some_and(|error| error.contains("refused by test"))
        })
    };
    stored_database()
        .execute_batch(
            "CREATE TRIGGER refuse_prompt BEFORE UPDATE OF system_prompt_id ON sessions
             BEGIN SELECT RAISE(ABORT, 'refused by test'); END;",
        )
        .expect("the trigger is created");
    send(&mut visual, "Hello both");
    wait_for_draft(&view, &mut visual, "A1");
    let assistant = prompt_option(ASSISTANT_SYSTEM_PROMPT_ID);
    pick(&mut visual, PROMPT_CHIP_SELECTOR, assistant.clone());
    settle_stored_work(&mut visual);
    assert!(refused(&visual));

    replies.release();
    wait_for_draft(&view, &mut visual, "B1");
    settle_stored_work(&mut visual);

    assert!(refused(&visual), "a stored reply says nothing about it");

    stored_database()
        .execute_batch("DROP TRIGGER refuse_prompt")
        .expect("the trigger is dropped");
    pick(&mut visual, PROMPT_CHIP_SELECTOR, assistant);
    settle_stored_work(&mut visual);

    assert!(is_generating(&view, &visual));
    assert!(!refused(&visual), "the change is stored now");
    replies.release();
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn the_prompt_chip_names_no_prompt_while_another_sessions_prompts_load(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, first, muse) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    pick(&mut visual, PROMPT_CHIP_SELECTOR, prompt_option(muse));
    new_blank_chat(&view, &mut visual);
    let chips = composer_chips(&view, &visual);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = seen.clone();
    let _watch = visual.update(|_, cx| {
        cx.observe(&chips, move |chips, cx| {
            let chips = chips.read(cx);
            record.borrow_mut().push((
                chips.is_loading(ChipKind::Prompt),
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
            .all(|(loading, label)| *loading || label == "Muse"),
        "{seen:?}"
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
async fn the_prompt_menu_of_a_short_window_opens_at_the_chosen_prompt_and_scrolls_to_its_end(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let chosen = Uuid::new_v4();
    let db = stored_database();
    for number in 0..10 {
        db.insert_system_prompt(Uuid::new_v4(), &format!("Prompt {number}"), MUSE_BODY)
            .expect("the prompt is stored");
    }
    db.insert_system_prompt(chosen, "Zest", MUSE_BODY)
        .expect("the prompt is stored");
    db.set_session_system_prompt(&id, chosen)
        .expect("the session links the prompt");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    // The frame the app draws itself, with its shadow inside the window.
    let window = visual.update(|window, _| window.window_handle());
    visual.simulate_window_decorations_change(
        window,
        Decorations::Client {
            tiling: Tiling::default(),
        },
    );
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));

    click(&mut visual, PROMPT_CHIP_SELECTOR);

    let menu = bounds_of(&mut visual, CHIP_MENU_SELECTOR);
    let chip = bounds_of(&mut visual, PROMPT_CHIP_SELECTOR);
    let shadow = visual.update(|window, _| window_paddings(window).top);
    assert!(shadow > px(0.) && menu.top() >= shadow, "{menu:?}");
    assert!(menu.bottom() <= chip.top(), "{menu:?} over {chip:?}");
    let row = bounds_of(&mut visual, leak(prompt_option(chosen)));
    let new = bounds_of(&mut visual, PROMPT_NEW_SELECTOR);
    assert!(
        row.top() > menu.top() && row.bottom() <= menu.bottom().min(new.top()),
        "the chosen prompt at {row:?} is on show in {menu:?} above {new:?}"
    );
    let heading = bounds_of(&mut visual, "Prompt");
    for (key, prompt) in [("down", ASSISTANT_SYSTEM_PROMPT_ID), ("up", chosen)] {
        press(&mut visual, key);
        let row = bounds_of(&mut visual, leak(prompt_option(prompt)));
        assert!(row.top() >= heading.bottom(), "{key}: {row:?}");
        assert!(row.bottom() <= menu.bottom(), "{key}: {row:?}");
    }

    visual.simulate_event(ScrollEvent {
        position: menu.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-2000.))),
        ..ScrollEvent::default()
    });
    visual.run_until_parked();
    let new = bounds_of(&mut visual, PROMPT_NEW_SELECTOR);
    let note = bounds_of(&mut visual, PROMPT_NOTE_SELECTOR);
    let depth = bounds_of(&mut visual, PROMPT_DEPTH_SELECTOR);
    assert!(new.bottom() <= note.top(), "{new:?} above {note:?}");
    assert!(note.top() >= heading.bottom() && depth.bottom() <= menu.bottom());
    click(&mut visual, PROMPT_NOTE_SELECTOR);
    assert!(note_has_focus(&view, &mut visual));

    visual.simulate_accessibility_activation();
    draw_again(&mut visual);
    let spoken = visual
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("the accessibility tree is built");
    let spoken: serde_json::Value = serde_json::from_str(&spoken).expect("the tree is JSON");
    let nodes = spoken["nodes"].as_object().expect("the tree has nodes");
    let role = |node: &serde_json::Value| node["aria"]["role"].clone();
    let list = nodes.values().find(|node| role(node) == "ListBox");
    let held = list.expect("the prompts are a list")["children"].as_array();
    for id in held.expect("the list holds nodes") {
        let id = id.as_str().expect("an id is text");
        assert_eq!(role(&nodes[id]), "ListBoxOption", "{}", nodes[id]);
    }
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

/// The close took the note with it already, and its backup runs as more is typed.
#[gpui::test]
async fn a_note_typed_while_the_closing_backup_runs_is_stored_before_the_window_goes(
    cx: &mut TestAppContext,
) {
    for typed in ["!", "! escape"] {
        let _data_dir = isolated_data_dir();
        let (startup, id, _) = startup_with_prompts();
        let (view, mut visual) = open_visual_app_with(cx, startup);
        click(&mut visual, PROMPT_CHIP_SELECTOR);
        write_note(&mut visual, NOTE_TEXT);
        assert!(!visual.simulate_close(), "the window waits for the backup");
        wait_for_the_closing_backup_to_begin(&view, &mut visual);

        visual.update(|window, cx| {
            for key in typed.split(' ') {
                window.dispatch_keystroke(Keystroke::parse(key).expect("the key parses"), cx);
            }
        });
        wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));

        assert_eq!(stored_note(&id).text, format!("{NOTE_TEXT}!"), "{typed}");
    }
}

/// An app with the Prompt menu open on a note that the database refuses.
fn open_with_a_refused_note(
    cx: &mut TestAppContext,
) -> (WindowHandle<Root>, VisualTestContext, String) {
    let (startup, id, _) = startup_with_prompts();
    let (window, _view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    stored_database()
        .execute_batch(REFUSE_NOTES)
        .expect("the trigger is created");
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    (window, visual, id)
}

#[gpui::test]
async fn a_note_refused_on_closing_is_asked_about_once(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let shown = capture_feedback(cx);
    for reopened in [false, true] {
        let _data_dir = isolated_data_dir();
        let (_window, mut visual, id) = open_with_a_refused_note(cx);
        let question =
            format!("The author's note in \"{CHAT_NAME}\" is not saved. Closing discards it.");

        assert_eq!(
            close_and_wait_for_the_question(&mut visual, &shown),
            question
        );
        assert!(
            !adamantine_config::data_dir().join("backups").exists(),
            "the question comes before the backup"
        );
        click(&mut visual, CONFIRM_CANCEL_SELECTOR);
        settle_stored_work(&mut visual);
        if reopened {
            click(&mut visual, PROMPT_CHIP_SELECTOR);
            assert_eq!(input_text(&mut visual, PROMPT_NOTE_SELECTOR), NOTE_TEXT);
        }

        assert_eq!(
            close_and_wait_for_the_question(&mut visual, &shown),
            question
        );
        click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
        wait_until(&mut visual, |visual| {
            visual.windows().is_empty() || rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
        });

        assert!(visual.windows().is_empty(), "nothing is asked again");
        assert_eq!(stored_note(&id).text, "");
    }
}

#[gpui::test]
async fn closing_names_every_session_whose_note_was_refused(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, ids) = two_chats();
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    stored_database()
        .execute_batch(REFUSE_NOTES)
        .expect("the trigger is created");
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    press(&mut visual, "escape");
    click_row(&mut visual, &ids[0]);
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, "Another note");

    assert_eq!(
        close_and_wait_for_the_question(&mut visual, &shown),
        "The author's note in \"Open\" is not saved. The author's note in \"Other\" is not saved. \
         Closing discards them."
    );
    click(&mut visual, CONFIRM_CANCEL_SELECTOR);
    settle_stored_work(&mut visual);
    for (id, note) in [(&ids[1], NOTE_TEXT), (&ids[0], "Another note")] {
        click_row(&mut visual, id);
        click(&mut visual, PROMPT_CHIP_SELECTOR);
        assert_eq!(input_text(&mut visual, PROMPT_NOTE_SELECTOR), note);
        press(&mut visual, "escape");
    }
}

#[gpui::test]
async fn the_refused_note_of_a_deleted_session_goes_with_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, ids) = two_chats();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    stored_database()
        .execute_batch(REFUSE_NOTES)
        .expect("the trigger is created");
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    write_note(&mut visual, NOTE_TEXT);
    press(&mut visual, "escape");
    ask_to_delete(&view, &mut visual, &ids[1]);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(close_and_wait_for_the_question(&mut visual, &shown), "");
    assert!(visual.windows().is_empty());
}

#[gpui::test]
async fn a_quit_signal_asks_nothing_about_a_refused_note(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, mut visual, id) = open_with_a_refused_note(cx);

    let answered = cx.update(|cx| answer_quit_signal(window, cx));

    assert_eq!(answered, std::ops::ControlFlow::Continue(()));
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert_eq!(stored_note(&id).text, "");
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
async fn a_close_asked_for_again_while_the_note_is_stored_closes_at_once(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id, _) = startup_with_prompts();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    turn_backups_off_in_the_config_file();
    click(&mut visual, PROMPT_CHIP_SELECTOR);
    click(&mut visual, PROMPT_NOTE_SELECTOR);
    assert!(!visual.simulate_close(), "the window waits for the backup");
    wait_for_the_closing_backup_to_begin(&view, &mut visual);
    let (release, holder) = hold_write_lock();
    visual.update(|window, cx| {
        window.dispatch_keystroke(Keystroke::parse("!").expect("the key parses"), cx);
    });
    wait_for_the_closing_backup_to_end(&view, &mut visual);

    assert!(visual.simulate_close(), "asking again closes at once");

    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    assert_eq!(stored_note(&id).text, "!");
}

#[gpui::test]
async fn a_note_is_stored_however_the_window_goes_while_another_operation_runs(
    cx: &mut TestAppContext,
) {
    for by_the_platform in [false, true] {
        let _data_dir = isolated_data_dir();
        let (startup, id, _) = startup_with_prompts();
        let (view, mut visual) = open_visual_app_with(cx, startup);
        let _rebuilding = view
            .read_with(&visual, |view, _| {
                view.data_operations().begin(DataOperation::RebuildIndex)
            })
            .expect("nothing else runs");
        click(&mut visual, PROMPT_CHIP_SELECTOR);
        write_note(&mut visual, NOTE_TEXT);

        if by_the_platform {
            cx.quit();
        } else {
            assert!(!visual.simulate_close(), "the close waits for the backup");
            visual.run_until_parked();
            assert!(visual.simulate_close(), "asking again closes at once");
            settle_stored_work(&mut visual);
        }

        assert_eq!(stored_note(&id).text, NOTE_TEXT, "{by_the_platform}");
    }
}

#[gpui::test]
async fn f2_edits_the_highlighted_row_and_new_item_keys_start_a_new_one_in_the_character_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_deleted_character(&[], None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    allow_library_reads(&visual);

    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);
    press(&mut visual, "f2");
    assert!(replacement_open(&view, &visual));
    assert!(library_closed(&view, &visual), "nothing is highlighted yet");

    press(&mut visual, "down f2");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / Bob Builder")
    );
    assert_eq!(open_menu(&view, &visual), None);
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(library_closed(&view, &visual));

    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);
    press(&mut visual, NEW_ITEM_KEYS);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Characters / New character")
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(library_closed(&view, &visual));
}

#[gpui::test]
async fn plain_solo_and_group_chats_have_the_same_three_chips_in_tab_order(
    cx: &mut TestAppContext,
) {
    for cast in [&[][..], &[ADA_NAME][..], &[ADA_NAME, BOB_NAME][..]] {
        let _data_dir = isolated_data_dir();
        let (startup, _) = store_cast_session(cast, Some(CHARLES_NAME), &[]);
        let (view, mut visual) = open_visual_app_with(cx, startup);
        let bounds = CHIPS.map(|selector| bounds_of(&mut visual, selector));
        assert!(
            bounds
                .windows(2)
                .all(|pair| pair[0].right() < pair[1].left())
        );
        for removed in ["character-chip", "persona-chip"] {
            assert!(rendered(&mut visual, removed).is_none());
        }
        focus_composer(&mut visual);
        press(&mut visual, "tab");
        for kind in ChipKind::ALL {
            press(&mut visual, "tab");
            assert!(chip_focused(&view, &mut visual, kind), "{cast:?} {kind:?}");
        }
    }
}

#[gpui::test]
async fn the_banner_replaces_a_deleted_character_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, id) = startup_with_deleted_character(&[], Some(CHARLES_NAME));
    for index in 0..12 {
        import_card(
            &stored_database(),
            &format!(r#"{{"name":"Zed {index:02}"}}"#),
        );
    }
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_resize(size(px(520.), px(400.)));
    draw_again(&mut visual);
    focus_composer(&mut visual);
    press(&mut visual, "shift-tab");
    activate_focused(&mut visual);
    assert!(replacement_open(&view, &visual));
    let menu = bounds_of(&mut visual, CHIP_MENU_SELECTOR);
    assert!(menu.left() >= px(0.) && menu.top() >= px(0.));
    assert!(menu.right() <= px(520.) && menu.bottom() <= px(400.));
    let new = bounds_of(
        &mut visual,
        adamantine_gui::composer_chips::CHARACTER_NEW_SELECTOR,
    );
    assert!(
        menu.contains(&new.bottom_right()),
        "{new:?} falls outside {menu:?}"
    );

    press(&mut visual, "escape");
    assert!(!replacement_open(&view, &visual));
    activate_focused(&mut visual);
    assert!(
        replacement_open(&view, &visual),
        "Escape returns focus to the banner button"
    );

    press(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(stored_roles(&id).0.as_deref(), Some(BOB_NAME));
    draw_again(&mut visual);
    assert!(rendered(&mut visual, CHOOSE_CHARACTER_SELECTOR).is_none());
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn the_replacement_button_says_why_the_characters_cannot_be_listed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_deleted_character(&[], None);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let reason = "The characters cannot be listed: the database could not be read";
    composer_chips(&view, &visual).update(&mut visual, |chips, cx| {
        chips.show_unavailable(reason, cx);
    });
    draw_again(&mut visual);
    visual.simulate_accessibility_activation();
    draw_again(&mut visual);
    let spoken = visual
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("the accessibility tree is built");
    assert!(spoken.contains(reason), "{spoken}");
    click(&mut visual, CHOOSE_CHARACTER_SELECTOR);
    assert!(!replacement_open(&view, &visual));
}
