//! The new chat wizard.

use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::data_operation::DataOperation;
use adamantine_app::sampling_presets;
use adamantine_app::sessions_store::{self};
use adamantine_core::config::Config;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::persona::PersonaId;
use adamantine_core::sampling::{DEFAULT_SAMPLING_PRESET_ID, SamplingParams};
use adamantine_core::session::Role;
use adamantine_gui::app_view::{AppView, REMEMBERED_DEVICE_SETTINGS_SELECTOR};
use adamantine_gui::chat_view::{START_CHARACTER_SELECTOR, next_selector};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::group_settings::{SCENARIO_SELECTOR, speaker_mode_selector};
use adamantine_gui::import_view::IMPORT_COMMIT_SELECTOR;
use adamantine_gui::keyboard::{NEXT_STEP_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::library::editing::EDITOR_BACK_SELECTOR;
use adamantine_gui::library::sampling_editor::SamplingEditor;
use adamantine_gui::library::{Kind, NEW_SELECTOR, rail_selector};
use adamantine_gui::new_chat::{
    NEW_CHAT_WIZARD_SELECTOR, NewChatWizard, PersonaPick, WIZARD_BACK_SELECTOR,
    WIZARD_CLOSE_SELECTOR, WIZARD_CREATE_SELECTOR, WIZARD_DETAIL_SELECTOR, WIZARD_ERROR_SELECTOR,
    WIZARD_FILTER_SELECTOR, WIZARD_FIRST_MESSAGE_SELECTOR, WIZARD_FOOTER_SELECTOR,
    WIZARD_HEADER_SELECTOR, WIZARD_IMPORT_SELECTOR, WIZARD_NEW_PRESET_SELECTOR,
    WIZARD_NEXT_SELECTOR, WIZARD_PRESET_SELECTOR, WIZARD_SUMMARY_SELECTOR, new_chat_card_selector,
    new_chat_persona_selector, new_chat_preset_selector,
};
use adamantine_gui::portrait::PortraitId;
use adamantine_gui::portrait_card::PICKED_BADGE_SELECTOR;
use adamantine_gui::settings_modal::{
    DEFAULT_PERSONA_SELECTOR, Section, default_persona_option_selector,
};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use gpui::{
    Bounds, Entity, Focusable as _, Modifiers, Pixels, ScaledPixels, TestAppContext,
    VisualTestContext, point, px, size,
};
use gpui_component::ActiveTheme as _;
use tokio::runtime::Runtime;
use uuid::Uuid;

use crate::support::*;

const DANA_NAME: &str = "Dana";

/// Ada (annotated), Bob, the personas Charles and Dana, the sampling preset "Warm" and one open
/// session. Returns that session's id and Warm's.
fn wizard_startup() -> (Startup, String, Uuid) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ANNOTATED_ADA_CARD);
    import_card(&db, BOB_CARD);
    import_persona(&db, "Charles", "An inventor of engines.");
    import_persona(&db, "Dana", "A reader.");
    let warm = sampling_presets::create(&db, "Warm", &SamplingParams::default())
        .expect("the preset is stored");
    let id = sessions_store::create_session(&mut db).expect("a session is created");
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), id, warm)
}

/// The wizard fixture opened with the persona named `default_persona` as the saved config's
/// default persona.
fn open_wizard_app(
    cx: &mut TestAppContext,
    default_persona: Option<&str>,
) -> (Entity<AppView>, VisualTestContext, String, Uuid) {
    open_wizard_app_with(cx, || default_persona.map(persona_id))
}

/// The wizard fixture opened with the id `default_persona` gives, read once the fixture is
/// stored, as the saved config's default persona.
fn open_wizard_app_with(
    cx: &mut TestAppContext,
    default_persona: impl FnOnce() -> Option<PersonaId>,
) -> (Entity<AppView>, VisualTestContext, String, Uuid) {
    let (startup, first, warm) = wizard_startup();
    adamantine_config::save(&Config {
        default_persona: default_persona(),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, visual) = open_visual_app_with(cx, startup);
    (view, visual, first, warm)
}

fn announced(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    wizard_value(view, visual, |wizard, _| wizard.announcement())
}

fn wizard_cards(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    wizard_value(view, visual, NewChatWizard::card_labels)
}

fn chosen_character(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, |wizard, _| {
        wizard.chosen_characters().first().map(|id| {
            stored_database()
                .load_character_name(id)
                .expect("the name is read")
        })
    })
}

/// The stored text the detail panel of the step shows.
fn wizard_about(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, |wizard, cx| wizard.picker()?.read(cx).about())
}

/// The bytes of the picture the step shows for `portrait`, once it has arrived.
fn wizard_picture(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    portrait: &PortraitId,
) -> Option<Vec<u8>> {
    wizard_value(view, visual, |wizard, cx| {
        let picture = wizard.picker()?.read(cx).picture(portrait)?;
        Some(picture.bytes.clone())
    })
}

fn wizard_error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, |wizard, _| {
        wizard.error().map(|reason| reason.to_string())
    })
}

fn chosen_persona(view: &Entity<AppView>, visual: &VisualTestContext) -> PersonaPick {
    wizard_value(view, visual, |wizard, _| wizard.persona().clone())
}

fn wizard_summary(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, NewChatWizard::summary)
}

fn chosen_preset(view: &Entity<AppView>, visual: &VisualTestContext) -> Uuid {
    wizard_value(view, visual, |wizard, _| wizard.sampling_preset())
}

#[gpui::test]
async fn choosing_a_character_opens_the_wizard_on_its_filter_and_escape_returns_to_the_composer(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _) = open_wizard_app(cx, None);

    open_wizard(&view, &mut visual);

    assert!(rendered(&mut visual, NEW_CHAT_WIZARD_SELECTOR).is_some());
    assert_eq!(announced(&view, &visual), "Step 1 of 3");
    assert_eq!(composer_text(&view, &visual), "");
    type_text(&mut visual, "bUiL");
    assert_eq!(
        wizard_cards(&view, &visual),
        ["Bob Builder, Used by no sessions"]
    );
    for key in ["tab", "shift-tab"] {
        for press in 0..8 {
            keys(&mut visual, key);
            let wizard = wizard(&view, &visual);
            let inside = visual.update(|window, cx| {
                wizard
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            });
            assert!(inside, "{key} number {press} left the wizard");
        }
    }

    keys(&mut visual, "escape escape");

    assert!(
        !dialog_open(&mut visual),
        "the first one empties the filter"
    );
    assert!(!wizard_is_open(&view, &visual));
    assert!(composer_focused(&view, &mut visual));
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(stored_sessions()[0].id, first);
}

#[gpui::test]
async fn the_command_drawer_stays_closed_while_the_wizard_is_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);

    assert_drawer_stays_closed(&view, &mut visual);
    type_text(&mut visual, "/");

    assert!(!drawer_open(&view, &visual));
    assert!(
        wizard_cards(&view, &visual).is_empty(),
        "the slash went into the filter, which no name matches"
    );
    assert_eq!(composer_text(&view, &visual), "");
    keys(&mut visual, "backspace");
    keys(&mut visual, "tab");
    assert_drawer_stays_closed(&view, &mut visual);
    type_text(&mut visual, "/");
    assert!(!drawer_open(&view, &visual), "from the grid too");
    assert!(wizard_is_open(&view, &visual));
}

#[gpui::test]
async fn the_wizard_is_finished_by_keyboard_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, warm) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);

    type_text(&mut visual, "ada");
    keys(&mut visual, "down enter");
    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(ADA_NAME));
    keys(&mut visual, primary_enter());

    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    assert_eq!(
        wizard_cards(&view, &visual),
        ["No persona", "Charles, default", "Dana"]
    );
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(persona_id(CHARLES_NAME))
    );
    keys(&mut visual, "tab right");
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(persona_id(CHARLES_NAME)),
        "arrows move the cursor without picking"
    );
    keys(&mut visual, "space");
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(persona_id(DANA_NAME))
    );
    keys(&mut visual, "left space");
    keys(&mut visual, primary_enter());

    assert_eq!(announced(&view, &visual), "Step 3 of 3");
    assert!(rendered(&mut visual, WIZARD_SUMMARY_SELECTOR).is_some());
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Ada Lovelace as Charles")
    );
    assert_eq!(chosen_preset(&view, &visual), DEFAULT_SAMPLING_PRESET_ID);
    keys(&mut visual, "enter down enter");
    assert_eq!(chosen_preset(&view, &visual), warm);
    keys(&mut visual, primary_enter());

    assert!(!dialog_open(&mut visual));
    assert!(!wizard_is_open(&view, &visual));
    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(created, first);
    assert_eq!(stored_sessions().len(), 2);
    assert_eq!(
        stored_roles(&created),
        (Some(ADA_NAME.to_owned()), Some(CHARLES_NAME.to_owned()))
    );
    assert_eq!(linked_preset(&created), warm);
    assert_eq!(
        stored_messages(&created),
        [(Role::Assistant, "Good day. Shall we *compute*?".to_owned())]
    );
    assert_eq!(
        chat_shows(&view, &visual),
        Some(("Ada Lovelace".to_owned(), 1))
    );
    assert_typing_reaches_the_composer(&view, &mut visual);
}

#[gpui::test]
async fn the_wizard_takes_no_input_while_it_creates_the_session(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    let create = bounds_of(&mut visual, WIZARD_NEXT_SELECTOR);
    let (release, holder) = hold_write_lock();
    click_unsettled(&mut visual, WIZARD_NEXT_SELECTOR);

    assert_eq!(bounds_of(&mut visual, WIZARD_NEXT_SELECTOR), create);
    press_unsettled(&mut visual, "enter down enter tab enter down enter");
    press_unsettled(&mut visual, NEXT_STEP_KEYS);
    click_unsettled(&mut visual, WIZARD_PRESET_SELECTOR);
    press_unsettled(&mut visual, "down enter");
    click_unsettled(&mut visual, WIZARD_NEXT_SELECTOR);
    click_unsettled(&mut visual, WIZARD_BACK_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 3 of 3");
    assert_eq!(chosen_preset(&view, &visual), DEFAULT_SAMPLING_PRESET_ID);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);

    assert!(!wizard_is_open(&view, &visual));
    let created = open_id(&view, &visual).expect("the new session is open");
    assert_eq!(linked_preset(&created), DEFAULT_SAMPLING_PRESET_ID);
    assert_eq!(stored_sessions().len(), 2);
}

/// Asks for a session in the wizard that the database then refuses to store, with `meanwhile`
/// done while it waits.
fn create_a_refused_session(
    cx: &mut TestAppContext,
    meanwhile: impl FnOnce(&mut VisualTestContext),
) -> (Entity<AppView>, VisualTestContext) {
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    let (release, holder) = hold_write_lock_then(
        "CREATE TRIGGER refuse BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT, 'no'); END"
            .to_owned(),
    );
    click_unsettled(&mut visual, WIZARD_NEXT_SELECTOR);
    meanwhile(&mut visual);
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    (view, visual)
}

#[gpui::test]
async fn a_session_that_cannot_be_stored_hands_the_wizard_back_with_the_reason(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();

    let (view, mut visual) = create_a_refused_session(cx, |_| {});

    assert!(wizard_error(&view, &visual).is_some());
    press_unsettled(&mut visual, "down down enter");
    assert_ne!(chosen_preset(&view, &visual), DEFAULT_SAMPLING_PRESET_ID);
    click(&mut visual, WIZARD_BACK_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 2 of 3");
}

#[gpui::test]
async fn a_session_that_cannot_be_stored_after_the_wizard_closed_says_so_in_a_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);

    create_a_refused_session(cx, |visual| press_unsettled(visual, "escape"));

    assert_toast_text(&shown, "Could not start a new session");
}

#[gpui::test]
async fn the_wizard_is_finished_by_mouse(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, warm) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);

    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    click(&mut visual, leak(new_chat_persona(Some(DANA_NAME))));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 3 of 3");
    pick(
        &mut visual,
        WIZARD_PRESET_SELECTOR,
        new_chat_preset_selector(warm),
    );
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Ada Lovelace as Dana")
    );
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    assert!(!wizard_is_open(&view, &visual));
    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_ne!(created, first);
    assert_eq!(
        stored_roles(&created),
        (Some(ADA_NAME.to_owned()), Some(DANA_NAME.to_owned()))
    );
    assert_eq!(linked_preset(&created), warm);
    assert_eq!(
        shown_messages(&view, &visual),
        [(Role::Assistant, "Good day. Shall we *compute*?".to_owned())]
    );
    assert_typing_reaches_the_composer(&view, &mut visual);
}

#[gpui::test]
async fn new_preset_in_the_wizard_opens_the_library_at_its_editor_without_showing_another_section(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, leak(new_chat_persona(None)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, WIZARD_PRESET_SELECTOR);

    let states = watch_library(&view, &mut visual, |library| {
        library.editor::<SamplingEditor>().is_some()
    });
    click(&mut visual, WIZARD_NEW_PRESET_SELECTOR);
    wait_until(&mut visual, |visual| {
        !view.read_with(visual, |view, _| view.work_busy())
    });
    let frames = states.seen();

    assert!(view.read_with(&visual, |view, _| view.library().is_some()));
    assert!(
        frames
            .iter()
            .all(|frame| *frame == (Kind::SamplingPreset, true)),
        "{frames:?}"
    );
}

#[gpui::test]
async fn new_preset_in_the_wizard_opens_the_editor_over_it_and_chooses_the_saved_preset(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, leak(new_chat_persona(None)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    pick(
        &mut visual,
        WIZARD_PRESET_SELECTOR,
        WIZARD_NEW_PRESET_SELECTOR.to_owned(),
    );

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Sampling presets / New preset")
    );
    assert!(wizard_is_open(&view, &visual));
    assert_eq!(
        wizard_value(&view, &visual, |wizard, _| wizard.sampling_preset()),
        DEFAULT_SAMPLING_PRESET_ID
    );
    type_into_focus(&mut visual, "Terse");
    press(&mut visual, SAVE_DRAFT_KEYS);
    wait_until(&mut visual, |visual| library_closed(&view, visual));
    let terse = stored_database()
        .list_sampling_presets()
        .expect("presets are listed")
        .into_iter()
        .find(|preset| preset.name == "Terse")
        .expect("the new preset is stored")
        .id;
    assert!(wizard_is_open(&view, &visual));
    assert_eq!(
        wizard_value(&view, &visual, |wizard, _| wizard.sampling_preset()),
        terse
    );
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    assert!(!wizard_is_open(&view, &visual));
    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_eq!(linked_preset(&created), terse);
}

#[gpui::test]
async fn the_wizard_opens_describing_the_first_character_with_the_filter_focused(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);

    open_wizard(&view, &mut visual);

    assert_eq!(
        wizard_about(&view, &visual).as_deref(),
        Some("A **pioneer** of computing.")
    );
    assert!(rendered(&mut visual, WIZARD_FIRST_MESSAGE_SELECTOR).is_some());
    assert_eq!(chosen_character(&view, &visual), None);

    type_text(&mut visual, "bob");

    assert_eq!(
        wizard_cards(&view, &visual),
        ["Bob Builder, Used by no sessions"]
    );
    assert_eq!(
        wizard_about(&view, &visual).as_deref(),
        Some("No About text"),
        "the panel follows what the filter lists first"
    );

    type_text(&mut visual, "zz");

    assert_eq!(wizard_about(&view, &visual), None);
}

#[gpui::test]
async fn the_wizard_side_panel_shows_about_and_the_first_message_of_the_card_at_the_cursor(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);

    keys(&mut visual, "tab");

    assert_eq!(
        wizard_about(&view, &visual).as_deref(),
        Some("A **pioneer** of computing.")
    );
    let panel = rendered(&mut visual, WIZARD_FIRST_MESSAGE_SELECTOR).expect("the sample shows");
    let card =
        rendered(&mut visual, leak(new_chat_card(ADA_NAME))).expect("the grid stays beside it");
    assert!(panel.left() >= card.right());
    assert_eq!(chosen_character(&view, &visual), None);

    keys(&mut visual, "right");

    assert_eq!(
        wizard_about(&view, &visual).as_deref(),
        Some("No About text")
    );
    assert_eq!(rendered(&mut visual, WIZARD_FIRST_MESSAGE_SELECTOR), None);
}

#[gpui::test]
async fn the_wizard_details_show_unsupported_tags_literally(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = wizard_startup();
    let db = stored_database();
    import_card(
        &db,
        r#"{
            "name": "Aaron",
            "description": "The model-facing definition.",
            "creator_notes": "Knows <sample>*much*</sample>.",
            "first_mes": "<think>\nplan\n</think>\n\nHello {{user}}, I am {{char}}."
        }"#,
    );
    import_persona(&db, "Abe", "{{user}} says <aside-note>hello</aside-note>.");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_wizard(&view, &mut visual);
    let shown = |view: &Entity<AppView>, visual: &VisualTestContext| {
        wizard_value(view, visual, |wizard, cx| {
            let picker = wizard.picker().expect("the step has cards");
            picker.read(cx).detail_rendered_text(cx)
        })
    };

    keys(&mut visual, "tab");

    assert_eq!(
        shown(&view, &visual),
        [
            "Knows <sample>much</sample>.",
            "<think>\nplan\n</think>\nHello User, I am Aaron."
        ]
    );

    keys(&mut visual, "space");
    keys(&mut visual, primary_enter());
    keys(&mut visual, "tab right");

    assert_eq!(
        shown(&view, &visual),
        ["Abe says <aside-note>hello</aside-note>."]
    );
}

#[gpui::test]
async fn focusing_a_wizard_grid_with_the_mouse_leaves_its_cursor_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    let card = bounds_of(&mut visual, leak(new_chat_card(ADA_NAME)));
    let below_the_cards = point(card.center().x, card.bottom() + px(60.));

    visual.simulate_click(below_the_cards, Modifiers::none());
    visual.run_until_parked();
    keys(&mut visual, "right");

    assert_eq!(
        wizard_about(&view, &visual).as_deref(),
        Some("A **pioneer** of computing."),
        "the press focused the grid, whose first move starts on the first card"
    );
}

#[gpui::test]
async fn the_wizard_grid_loads_the_pictures_of_its_cards(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = wizard_startup();
    let picture = include_bytes!("../../../cli/tests/fixtures/ada-card.png");
    let db = stored_database();
    db.set_character_picture(&character_id(ADA_NAME), picture)
        .expect("the picture of the character is stored");
    db.set_persona_picture(&persona_id(CHARLES_NAME), picture)
        .expect("the picture of the persona is stored");
    let [ada, bob] = [ADA_NAME, BOB_NAME].map(|name| PortraitId::Character(character_id(name)));
    let [charles, dana] =
        [CHARLES_NAME, DANA_NAME].map(|name| PortraitId::Persona(persona_id(name)));
    let (view, mut visual) = open_visual_app_with(cx, startup);

    open_wizard(&view, &mut visual);

    wait_until(&mut visual, |visual| {
        wizard_picture(&view, visual, &ada).is_some()
    });
    assert_eq!(wizard_picture(&view, &visual, &bob), None);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    wait_until(&mut visual, |visual| {
        wizard_picture(&view, visual, &charles).is_some()
    });
    assert_eq!(wizard_picture(&view, &visual, &dana), None);
}

#[gpui::test]
async fn a_created_chat_keeps_the_pictures_only_the_wizard_showed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    let (ada, charles) = (character_id(ADA_NAME), persona_id(CHARLES_NAME));
    let db = stored_database();
    db.set_character_picture(&ada, b"Ada")
        .expect("the picture of the character is stored");
    db.set_persona_picture(&charles, b"Charles")
        .expect("the picture of the persona is stored");
    open_wizard(&view, &mut visual);
    wait_until(&mut visual, |visual| {
        wizard_picture(&view, visual, &ada.clone().into()).is_some()
    });
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    wait_until(&mut visual, |visual| {
        wizard_picture(&view, visual, &charles.clone().into()).is_some()
    });
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    click(&mut visual, WIZARD_NEXT_SELECTOR);

    assert!(!wizard_is_open(&view, &visual));
    let header = chat_value(&view, &visual, |chat, cx| chat.message_header(0, cx))
        .expect("the greeting has a header");
    let persona = chat_value(&view, &visual, |chat, _| {
        chat.shown()?.portraits.get(&charles.into()).cloned()
    });
    let row = view.read_with(&visual, |view, cx| {
        view.sidebar().read(cx).character_picture(&ada).cloned()
    });
    assert_eq!(
        [header.picture, row, persona].map(|picture| picture.map(|it| it.bytes.clone())),
        [&b"Ada"[..], b"Ada", b"Charles"].map(|bytes| Some(bytes.to_vec()))
    );
}

#[gpui::test]
async fn the_persona_step_shows_the_picture_of_a_default_persona_below_the_drawn_rows(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app_with(cx, || {
        let db = stored_database();
        for number in 0..60 {
            import_persona(&db, &format!("Extra {number}"), "A crowd.");
        }
        import_persona(&db, "Zoe", "The last of all.");
        let zoe = persona_id("Zoe");
        db.set_persona_picture(&zoe, ADA_PICTURE)
            .expect("the picture is stored");
        Some(zoe)
    });
    open_wizard(&view, &mut visual);

    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    let card = leak(new_chat_persona(Some("Zoe")));
    assert_eq!(
        rendered(&mut visual, card),
        None,
        "the card is scrolled out"
    );
    let zoe = PortraitId::Persona(persona_id("Zoe"));
    wait_until(&mut visual, |visual| {
        wizard_picture(&view, visual, &zoe).is_some()
    });
}

#[gpui::test]
async fn the_wizard_marks_the_picked_card_and_frames_the_highlighted_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    let cards @ [ada, _] = [ADA_NAME, BOB_NAME].map(|name| leak(new_chat_card(name)));
    let places = cards.map(|card| bounds_of(&mut visual, card));
    assert!(places[0].size.width >= px(104.), "{places:?}");
    assert_eq!(places[0].size.height, px(152.));
    assert_eq!(places[0].size, places[1].size);
    assert_eq!(places[1].left() - places[0].right(), px(12.));

    // What each card shows: the frame of the highlight, the fill and the badge of a pick.
    let marks = |visual: &mut VisualTestContext| {
        assert_eq!(
            cards.map(|card| bounds_of(visual, card)),
            places,
            "none moves"
        );
        let badge = rendered(visual, PICKED_BADGE_SELECTOR);
        let (quads, scale) =
            visual.update(|window, _| (window.painted_quads(), window.scale_factor()));
        places.map(|place| {
            let drawn = || {
                quads
                    .iter()
                    .filter(|quad| quad.bounds == place.scale(scale))
            };
            let framed = drawn().any(|quad| quad.border_widths.top > ScaledPixels(scale));
            let filled = drawn().any(|quad| !quad.background.is_transparent());
            let badged = badge.is_some_and(|badge| place.contains(&badge.center()));
            (framed, filled, badged)
        })
    };
    assert_eq!(marks(&mut visual), [(false, false, false); 2]);

    click(&mut visual, ada);
    hover(&mut visual, WIZARD_HEADER_SELECTOR);
    draw_again(&mut visual);
    assert_eq!(
        marks(&mut visual),
        [(true, true, true), (false, false, false)]
    );

    keys(&mut visual, "right");
    assert_eq!(
        marks(&mut visual),
        [(false, true, true), (true, false, false)]
    );
    let frame_colour = |visual: &mut VisualTestContext, place: Bounds<Pixels>| {
        let (quads, scale) =
            visual.update(|window, _| (window.painted_quads(), window.scale_factor()));
        quads
            .iter()
            .find(|quad| {
                quad.bounds == place.scale(scale)
                    && quad.border_widths.top > ScaledPixels::default()
            })
            .map(|quad| quad.border_color)
            .expect("the card has a frame")
    };
    let (chosen, at_cursor) = visual.update(|_, cx| {
        let theme = cx.theme();
        (theme.primary, theme.muted_foreground)
    });
    assert_eq!(frame_colour(&mut visual, places[0]), chosen);
    assert_eq!(
        frame_colour(&mut visual, places[1]),
        at_cursor,
        "the cursor's frame is weaker than a chosen card's"
    );

    click(&mut visual, ada);
    hover(&mut visual, WIZARD_HEADER_SELECTOR);
    draw_again(&mut visual);
    assert_eq!(
        marks(&mut visual),
        [(true, false, false), (false, false, false)],
        "a dropped card keeps the highlight alone"
    );
}

#[gpui::test]
async fn the_wizard_is_laid_out_header_picker_detail_panel_and_footer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);

    let dialog = bounds_of(&mut visual, NEW_CHAT_WIZARD_SELECTOR);
    let header = bounds_of(&mut visual, WIZARD_HEADER_SELECTOR);
    let close = bounds_of(&mut visual, WIZARD_CLOSE_SELECTOR);
    let search = bounds_of(&mut visual, WIZARD_FILTER_SELECTOR);
    let card = bounds_of(&mut visual, leak(new_chat_card(ADA_NAME)));
    let detail = bounds_of(&mut visual, WIZARD_DETAIL_SELECTOR);
    let footer = bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR);
    let next = bounds_of(&mut visual, WIZARD_NEXT_SELECTOR);
    let summary = bounds_of(&mut visual, WIZARD_SUMMARY_SELECTOR);

    assert_eq!(dialog.size, size(px(1018.), px(678.)), "inside the border");
    assert_eq!(header.size.height, px(57.));
    assert_eq!(close.size, size(px(32.), px(32.)));
    assert_eq!(header.right() - close.right(), px(16.));
    assert_eq!(close.top() - header.top(), px(12.));
    assert_eq!(search.size, size(px(706.), px(32.)));
    assert_eq!(search.left() - dialog.left(), px(16.));
    assert_eq!(search.top() - header.bottom(), px(16.));
    assert_eq!(card.left(), search.left());
    assert_eq!(card.top() - search.bottom(), px(12.));
    assert_eq!(detail.size, size(px(280.), px(564.)));
    assert_eq!(detail.right(), dialog.right());
    assert_eq!(detail.top(), header.bottom());
    assert_eq!(footer.size.height, px(57.));
    assert_eq!(footer.top(), detail.bottom());
    assert_eq!(next.size.height, px(32.));
    assert_eq!(footer.right() - next.right(), px(16.));
    assert_eq!(summary.left() - footer.left(), px(16.));
    assert_eq!(rendered(&mut visual, WIZARD_BACK_SELECTOR), None);

    click(&mut visual, WIZARD_CLOSE_SELECTOR);

    assert!(!dialog_open(&mut visual));
    assert!(!wizard_is_open(&view, &visual));
}

#[gpui::test]
async fn a_narrow_window_gives_the_cards_the_room_of_the_detail_panel(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    visual.simulate_resize(size(px(800.), px(600.)));
    open_wizard(&view, &mut visual);

    assert_eq!(rendered(&mut visual, WIZARD_DETAIL_SELECTOR), None);
    let dialog = bounds_of(&mut visual, NEW_CHAT_WIZARD_SELECTOR);
    let search = bounds_of(&mut visual, WIZARD_FILTER_SELECTOR);
    assert_eq!(search.right(), dialog.right() - px(16.));
    let first = bounds_of(&mut visual, leak(new_chat_card(ADA_NAME)));
    let second = bounds_of(&mut visual, leak(new_chat_card(BOB_NAME)));
    assert_eq!(first.top(), second.top());
}

#[gpui::test]
async fn the_persona_step_shows_cards_with_a_search_and_a_description(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    keys(&mut visual, primary_enter());
    let without = leak(new_chat_persona(None));
    let charles = leak(new_chat_persona(Some(CHARLES_NAME)));

    assert_eq!(wizard_summary(&view, &visual).as_deref(), Some("Charles"));
    assert_eq!(
        wizard_about(&view, &visual).as_deref(),
        Some("An inventor of engines."),
        "the picked persona is described before the cursor is anywhere"
    );
    let rest = bounds_of(&mut visual, without);
    let picked = bounds_of(&mut visual, charles);
    assert_eq!(picked.left() - rest.right(), px(12.));
    let badge = bounds_of(&mut visual, PICKED_BADGE_SELECTOR);
    assert_eq!(picked.right() - badge.right(), px(6.));
    let search = bounds_of(&mut visual, WIZARD_FILTER_SELECTOR);
    assert_eq!(search.size, size(px(706.), px(32.)));
    assert_eq!(rest.left(), search.left());
    assert_eq!(rest.top() - search.bottom(), px(12.));
    let detail = bounds_of(&mut visual, WIZARD_DETAIL_SELECTOR);
    assert_eq!(detail.size, size(px(280.), px(564.)));
    let footer = bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR);
    let back = bounds_of(&mut visual, WIZARD_BACK_SELECTOR);
    let summary = bounds_of(&mut visual, WIZARD_SUMMARY_SELECTOR);
    let next = bounds_of(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(back.left() - footer.left(), px(16.));
    assert_eq!(summary.left() - back.right(), px(8.));
    assert!(summary.right() < next.left());

    type_text(&mut visual, "dAn");
    assert_eq!(wizard_cards(&view, &visual), ["Dana"]);
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(persona_id(CHARLES_NAME))
    );

    keys(&mut visual, "tab");
    assert_eq!(wizard_about(&view, &visual).as_deref(), Some("A reader."));

    keys(&mut visual, filter_shortcut());
    keys(&mut visual, "backspace backspace backspace");
    assert_eq!(
        wizard_cards(&view, &visual),
        ["No persona", "Charles, default", "Dana"]
    );

    click(&mut visual, without);
    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Without);
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("No persona")
    );
}

#[gpui::test]
async fn escape_in_the_wizards_filter_empties_it_before_it_closes_the_wizard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    let all = wizard_cards(&view, &visual);
    type_text(&mut visual, "zzz");
    assert!(wizard_cards(&view, &visual).is_empty());

    keys(&mut visual, "escape");

    assert!(wizard_is_open(&view, &visual));
    assert_eq!(wizard_cards(&view, &visual), all);

    keys(&mut visual, "escape");

    assert!(!wizard_is_open(&view, &visual));
}

#[gpui::test]
async fn no_persona_is_drawn_as_nobody_on_its_card_and_beside_the_grid(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    keys(&mut visual, primary_enter());

    let card = bounds_of(&mut visual, leak(new_chat_persona(None)));
    let panel = bounds_of(&mut visual, WIZARD_DETAIL_SELECTOR);
    let on_card = bounds_of(&mut visual, "portrait-nobody-72");
    let beside = bounds_of(&mut visual, "portrait-nobody-48");
    assert!(card.contains(&on_card.center()));
    assert!(panel.contains(&beside.center()));
}

#[gpui::test]
async fn space_places_the_persona_cursor_before_picking_a_card(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    keys(&mut visual, primary_enter());
    let card = bounds_of(&mut visual, leak(new_chat_persona(None)));
    let below_the_cards = point(card.center().x, card.bottom() + px(60.));
    visual.simulate_click(below_the_cards, Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        wizard_about(&view, &visual).as_deref(),
        Some("An inventor of engines.")
    );

    keys(&mut visual, "space");

    assert_eq!(wizard_about(&view, &visual), None);
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(persona_id(CHARLES_NAME))
    );

    keys(&mut visual, "space");

    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Without);
}

#[gpui::test]
async fn finalize_for_one_character_holds_the_sampling_preset_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());

    let dialog = bounds_of(&mut visual, NEW_CHAT_WIZARD_SELECTOR);
    let preset = bounds_of(&mut visual, WIZARD_PRESET_SELECTOR);
    assert_eq!(preset.size, size(px(240.), px(32.)));
    assert_eq!(preset.left() - dialog.left(), px(16.));
    // The select's own box, which is the only thing painted over exactly its wrapper's area.
    assert!(
        fill_of(&mut visual, preset).is_some(),
        "the select fills its wrapper"
    );
    assert_eq!(rendered(&mut visual, WIZARD_DETAIL_SELECTOR), None);
    assert_eq!(rendered(&mut visual, WIZARD_FILTER_SELECTOR), None);
    assert_eq!(rendered(&mut visual, SCENARIO_SELECTOR), None);
    assert_eq!(
        rendered(&mut visual, speaker_mode_selector(ChatMode::ActionValue)),
        None
    );
    let footer = bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR);
    let back = bounds_of(&mut visual, WIZARD_BACK_SELECTOR);
    let summary = bounds_of(&mut visual, WIZARD_SUMMARY_SELECTOR);
    let create = bounds_of(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(summary.left() - back.right(), px(8.));
    assert_eq!(footer.right() - create.right(), px(16.));
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Ada Lovelace as Charles")
    );
}

#[gpui::test]
async fn space_picks_and_drops_a_character_and_the_footer_counts_them(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Choose a character to continue")
    );

    keys(&mut visual, "tab space");
    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(ADA_NAME));
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("1 character selected")
    );
    assert!(rendered(&mut visual, WIZARD_SUMMARY_SELECTOR).is_some());

    keys(&mut visual, "space");

    assert_eq!(chosen_character(&view, &visual), None, "Space toggles off");
    assert_eq!(wizard_error(&view, &visual), None);
}

#[gpui::test]
async fn advancing_needs_a_character_and_back_keeps_the_choices(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    assert_eq!(rendered(&mut visual, WIZARD_BACK_SELECTOR), None);

    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 1 of 3");
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Choose a character to continue")
    );
    assert_eq!(
        wizard_error(&view, &visual),
        None,
        "the footer says it once"
    );

    click(&mut visual, leak(new_chat_card(BOB_NAME)));
    keys(&mut visual, primary_enter());
    click(&mut visual, leak(new_chat_persona(Some(DANA_NAME))));
    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 3 of 3");

    click(&mut visual, WIZARD_BACK_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(persona_id(DANA_NAME))
    );
    click(&mut visual, WIZARD_BACK_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 1 of 3");
    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(BOB_NAME));

    keys(&mut visual, "tab");
    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "ada");
    assert_eq!(
        wizard_cards(&view, &visual),
        ["Ada Lovelace, Used by no sessions"]
    );
    keys(&mut visual, primary_enter());
    assert_eq!(
        announced(&view, &visual),
        "Step 2 of 3",
        "the filter hides the chosen card without dropping the choice"
    );

    click(&mut visual, WIZARD_CLOSE_SELECTOR);
    assert!(!dialog_open(&mut visual));
    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(stored_sessions().len(), 1);
}

#[gpui::test]
async fn the_last_two_steps_say_their_line_in_one_place_after_back(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    keys(&mut visual, primary_enter());

    for size in [
        size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)),
        size(px(1200.), px(800.)),
    ] {
        visual.simulate_resize(size);
        let persona = bounds_of(&mut visual, WIZARD_SUMMARY_SELECTOR);
        keys(&mut visual, primary_enter());
        let back = bounds_of(&mut visual, WIZARD_BACK_SELECTOR);
        let create = bounds_of(&mut visual, WIZARD_NEXT_SELECTOR);
        let last = bounds_of(&mut visual, WIZARD_SUMMARY_SELECTOR);
        assert_eq!(persona.origin, last.origin, "{size:?}");
        assert_eq!(last.left() - back.right(), px(8.), "{size:?}");
        assert!(
            last.right() < create.left() - px(8.),
            "{size:?}: the persona is not cut off"
        );
        click(&mut visual, WIZARD_BACK_SELECTOR);
    }
}

#[gpui::test]
async fn the_wizard_goes_back_by_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(BOB_NAME)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 3 of 3");

    // From the preset select, the next stop is Back.
    keys(&mut visual, "tab");
    activate_focused(&mut visual);

    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    // From the persona filter: the grid, then Back.
    keys(&mut visual, "tab tab");
    activate_focused(&mut visual);

    assert_eq!(announced(&view, &visual), "Step 1 of 3");
    assert_eq!(chosen_character(&view, &visual).as_deref(), Some(BOB_NAME));
    type_text(&mut visual, "ada");
    assert_eq!(
        wizard_cards(&view, &visual),
        ["Ada Lovelace, Used by no sessions"],
        "the step starts on its filter again"
    );
}

#[gpui::test]
async fn the_next_step_key_in_the_open_preset_list_picks_the_preset_and_creates_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, warm) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());
    keys(&mut visual, "enter down");
    let option = leak(new_chat_preset_selector(warm));
    assert!(rendered(&mut visual, option).is_some(), "the list is open");
    assert_eq!(chosen_preset(&view, &visual), DEFAULT_SAMPLING_PRESET_ID);

    keys(&mut visual, primary_enter());

    assert_eq!(rendered(&mut visual, option), None);
    assert_eq!(chosen_preset(&view, &visual), warm);
    assert!(wizard_is_open(&view, &visual));
    assert_eq!(stored_sessions().len(), 1);

    keys(&mut visual, primary_enter());

    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(stored_sessions().len(), 2);
}

#[gpui::test]
async fn settings_opened_over_the_wizard_forgets_the_wizard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) =
        open_visual_app_with_config(cx, remembering_config(), encrypted_dir_startup());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, START_CHARACTER_SELECTOR);
    assert!(wizard_is_open(&view, &visual));

    // The toast about the remembered device stays clickable above the wizard.
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);

    assert_eq!(rendered(&mut visual, NEW_CHAT_WIZARD_SELECTOR), None);
    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    click(&mut visual, START_CHARACTER_SELECTOR);
    assert_eq!(announced(&view, &visual), "Step 1 of 3");
}

#[gpui::test]
async fn without_a_default_persona_the_wizard_preselects_none(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(BOB_NAME)));
    keys(&mut visual, primary_enter());

    assert_eq!(
        wizard_cards(&view, &visual),
        ["No persona", "Charles", "Dana"]
    );
    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Without);
    keys(&mut visual, primary_enter());
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Bob Builder without a persona")
    );
    keys(&mut visual, primary_enter());

    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_eq!(stored_roles(&created), (Some(BOB_NAME.to_owned()), None));
    assert_eq!(linked_preset(&created), DEFAULT_SAMPLING_PRESET_ID);
    assert_eq!(stored_messages(&created), Vec::new());
}

const GREETER_CARD: &str = r#"{
    "spec": "chara_card_v2",
    "data": {
        "name": "Greeter",
        "description": "",
        "personality": "",
        "scenario": "",
        "first_mes": "Good day.",
        "mes_example": "",
        "alternate_greetings": ["Hello again.", " ", "Welcome back."]
    }
}"#;

#[gpui::test]
async fn a_new_chat_opens_on_the_first_message_with_the_alternate_greetings_as_its_other_branches(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, GREETER_CARD);
    sessions_store::create_session(&mut db).expect("a session is created");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));
    open_wizard(&view, &mut visual);

    click(&mut visual, leak(new_chat_card("Greeter")));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());

    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(shown_texts(&view, &visual), ["Good day."]);
    assert_eq!(branch_labels(&view, &visual), [Some("1/3".to_owned())]);
    click(&mut visual, leak(next_selector(0)));
    assert_eq!(shown_texts(&view, &visual), ["Hello again."]);
    assert_eq!(branch_labels(&view, &visual), [Some("2/3".to_owned())]);
}

#[gpui::test]
async fn a_default_persona_that_is_not_stored_names_its_setting_and_a_persona_must_be_chosen(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app_with(cx, || Some(PersonaId::generate()));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    keys(&mut visual, primary_enter());

    let error = wizard_error(&view, &visual).expect("the problem is shown");
    assert!(
        error.contains("Default persona in Settings › General"),
        "{error}"
    );
    assert!(rendered(&mut visual, WIZARD_ERROR_SELECTOR).is_some());
    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Undecided);
    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 2 of 3");
    type_text(&mut visual, "dan");
    assert_eq!(
        wizard_about(&view, &visual).as_deref(),
        Some("A reader."),
        "without a pick the panel describes the first listed persona"
    );
    keys(&mut visual, "backspace backspace backspace");

    keys(&mut visual, "tab space");
    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Without);
    assert_eq!(wizard_error(&view, &visual), None);
    keys(&mut visual, primary_enter());
    assert_eq!(announced(&view, &visual), "Step 3 of 3");
}

#[gpui::test]
async fn the_wizard_refuses_an_unreadable_card_and_says_why(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = wizard_startup();
    corrupt_stored_card(BOB_NAME);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_wizard(&view, &mut visual);

    click(&mut visual, leak(new_chat_card(BOB_NAME)));

    assert_eq!(chosen_character(&view, &visual), None);
    assert_eq!(
        wizard_error(&view, &visual),
        None,
        "the panel beside the grid gives the reason"
    );

    visual.simulate_resize(size(px(NARROW_WINDOW), px(720.)));
    click(&mut visual, leak(new_chat_card(BOB_NAME)));

    let said = wizard_error(&view, &visual).expect("the footer gives the reason");
    assert!(said.starts_with("This card cannot be read:"), "{said}");
}

#[gpui::test]
async fn the_wizard_opens_past_stored_text_that_cannot_be_read(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, warm) = wizard_startup();
    let (ada, bob) = (character_id(ADA_NAME), character_id(BOB_NAME));
    let (charles, dana) = (persona_id(CHARLES_NAME), persona_id(DANA_NAME));
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch(&format!(
            "UPDATE characters SET first_mes = CAST(x'ff' AS TEXT) WHERE id = '{bob}';
             UPDATE personas SET persona = CAST(x'ff' AS TEXT) WHERE id = '{charles}';
             UPDATE personas SET name = CAST(x'44ff' AS TEXT) WHERE id = '{dana}';
             UPDATE sampling_presets SET name = CAST(x'ff' AS TEXT) WHERE id = '{warm}';"
        ))
        .expect("the rows are damaged");
    let (view, mut visual) = open_visual_app_with(cx, startup);

    open_wizard(&view, &mut visual);
    // With no panel beside the grid, the footer is where a refusal is explained.
    visual.simulate_resize(size(px(NARROW_WINDOW), px(720.)));

    let refused = |visual: &mut VisualTestContext, card: String| {
        click(visual, leak(card));
        let said = wizard_error(&view, visual).expect("the reason is shown");
        assert!(said.contains("cannot be read:"), "{said}");
    };
    refused(&mut visual, new_chat_card_selector(&bob));
    assert_eq!(chosen_character(&view, &visual), None);
    click(&mut visual, leak(new_chat_card_selector(&ada)));
    keys(&mut visual, primary_enter());
    for persona in [&charles, &dana] {
        refused(&mut visual, new_chat_persona_selector(Some(persona)));
        assert_eq!(chosen_persona(&view, &visual), PersonaPick::Without);
    }
    keys(&mut visual, primary_enter());
    let error = wizard_error(&view, &visual).expect("the last step says what it cannot offer");
    assert!(
        error.starts_with("The sampling presets cannot be listed:"),
        "{error}"
    );
    keys(&mut visual, primary_enter());
    assert!(!wizard_is_open(&view, &visual), "the chat starts");
}

#[gpui::test]
async fn a_create_asked_for_again_before_the_chat_is_stored_adds_one_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());

    keys(
        &mut visual,
        &format!("{} {}", primary_enter(), primary_enter()),
    );

    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(stored_sessions().len(), 2);
}

#[gpui::test]
async fn a_chat_that_cannot_be_created_keeps_the_wizard_open_with_the_reason(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _) = open_wizard_app(cx, Some(CHARLES_NAME));
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());
    let charles = persona_id(CHARLES_NAME);
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute("DELETE FROM personas WHERE id = ?1", [charles.to_string()])
        .expect("the persona is removed");

    keys(&mut visual, primary_enter());

    assert!(wizard_is_open(&view, &visual));
    let error = wizard_error(&view, &visual).expect("the refusal is shown");
    assert!(
        error.contains(&format!("persona not found: {charles}")),
        "{error}"
    );
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(stored_sessions()[0].id, first);
}

#[gpui::test]
async fn a_config_that_cannot_be_read_keeps_the_wizard_closed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    press_new_chat_button(&mut visual);
    std::fs::write(
        adamantine_config::data_dir().join("config.toml"),
        "not = [valid",
    )
    .expect("the config is broken");

    click(&mut visual, START_CHARACTER_SELECTOR);

    wait_until(&mut visual, |visual| sidebar_error(&view, visual).is_some());
    assert!(!wizard_is_open(&view, &visual));
}

#[gpui::test]
async fn the_default_persona_chosen_in_settings_is_preselected_and_no_other_choice_changes_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    let (charles, dana) = (persona_id(CHARLES_NAME), persona_id(DANA_NAME));
    open_settings_at(&mut visual, Section::General);
    pick(
        &mut visual,
        DEFAULT_PERSONA_SELECTOR,
        default_persona_option_selector(Some(&dana)),
    );
    keys(&mut visual, "escape");
    assert_eq!(saved_config().default_persona, Some(dana.clone()));

    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(BOB_NAME)));
    keys(&mut visual, primary_enter());
    assert_eq!(
        wizard_cards(&view, &visual),
        ["No persona", "Charles", "Dana, default"]
    );
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(dana.clone())
    );

    click(&mut visual, leak(new_chat_persona(Some(CHARLES_NAME))));
    assert_eq!(
        chosen_persona(&view, &visual),
        PersonaPick::Persona(charles.clone())
    );
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());
    let created = open_id(&view, &visual).expect("the new chat is open");
    assert_eq!(
        stored_roles(&created),
        (Some(BOB_NAME.to_owned()), Some(CHARLES_NAME.to_owned()))
    );
    assert_eq!(
        saved_config().default_persona,
        Some(dana.clone()),
        "the wizard's choice leaves the setting alone"
    );
}

#[gpui::test]
async fn the_wizard_opens_with_its_characters_already_listed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    activate_window(&mut visual);
    allow_library_reads(&visual);

    press_new_chat_button(&mut visual);
    click_without_running_tasks(&mut visual, START_CHARACTER_SELECTOR);
    step_until_dialog(&mut visual);

    assert!(wizard_is_open(&view, &visual));
    for name in [ADA_NAME, BOB_NAME] {
        let card = leak(new_chat_card(name));
        assert!(rendered(&mut visual, card).is_some(), "{card}");
    }
}

#[gpui::test]
async fn an_offer_that_cannot_be_read_says_so_in_a_toast_and_opens_no_wizard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    let shown = capture_feedback(cx);
    activate_window(&mut visual);
    allow_library_reads(&visual);
    press_new_chat_button(&mut visual);
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch("ALTER TABLE personas RENAME TO personas_gone")
        .expect("the personas are hidden");

    click(&mut visual, START_CHARACTER_SELECTOR);
    wait_until(&mut visual, |_| !shown.borrow().is_empty());

    assert_toast_text(&shown, "Could not start a new session");
    assert!(!dialog_open(&mut visual));
    assert!(!wizard_is_open(&view, &visual));
}

/// The cards the wizard lists once it has any, whose search field has the keyboard: text no
/// card matches empties the list.
fn listed_cards(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Vec<String> {
    wait_until(visual, |visual| !wizard_cards(view, visual).is_empty());
    assert!(library_closed(view, visual));
    let listed = wizard_cards(view, visual);
    type_text(visual, "no such name");
    assert!(wizard_cards(view, visual).is_empty());
    listed
}

#[gpui::test]
async fn a_new_user_can_type_and_send_without_choosing_a_character(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting(cx, &mock_backend_url(&server), plaintext_startup());

    assert!(!wizard_is_open(&view, &visual));
    assert_typing_reaches_the_composer(&view, &mut visual);
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| shown_texts(&view, visual).len() == 2);
    wait_for_idle_chat(&view, &mut visual);
    let [session] = stored_sessions().try_into().expect("one session is stored");
    assert_eq!(
        stored_messages(&session.id),
        [
            (Role::User, "Hello".to_owned()),
            (Role::Assistant, "ok".to_owned())
        ]
    );
}

#[gpui::test]
async fn a_character_created_from_the_empty_wizard_is_listed_in_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_wizard(&view, &mut visual);
    allow_library_reads(&visual);

    click(&mut visual, WIZARD_CREATE_SELECTOR);
    type_into_focus(&mut visual, "Grace Hopper");
    save(&mut visual);

    assert_eq!(
        listed_cards(&view, &mut visual),
        ["Grace Hopper, Used by no sessions"]
    );
}

#[gpui::test]
async fn while_an_import_is_held_off_the_empty_wizard_starts_on_create(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    allow_library_reads(&visual);
    let _restore = view
        .read_with(&visual, |view, _| {
            view.data_operations().begin(DataOperation::Restore)
        })
        .expect("nothing else runs");
    open_wizard(&view, &mut visual);

    activate_focused(&mut visual);

    assert!(
        !library_closed(&view, &visual),
        "the character editor opens"
    );
}

#[gpui::test]
async fn cancelling_create_returns_to_the_ways_on(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_wizard(&view, &mut visual);
    allow_library_reads(&visual);

    click(&mut visual, WIZARD_CREATE_SELECTOR);
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    activate_focused(&mut visual);

    assert!(
        visual.did_prompt_for_paths(),
        "the focus is back on the first way on"
    );
    visual.simulate_path_prompt_response(|_| None);
    assert!(wizard_is_open(&view, &visual));
}

/// Opens the Library at the cards of `kind` over the wizard's last step, whose "New preset" leads
/// to it.
fn open_cards_over_the_last_step(visual: &mut VisualTestContext, kind: Kind) {
    pick(
        visual,
        WIZARD_PRESET_SELECTOR,
        WIZARD_NEW_PRESET_SELECTOR.to_owned(),
    );
    click(visual, EDITOR_BACK_SELECTOR);
    click(visual, leak(rail_selector(kind)));
}

/// Deletes the card of `kind` named `name` in the open Library.
fn delete_card(visual: &mut VisualTestContext, kind: Kind, name: &str) {
    click(visual, leak(library_card(kind, name)));
    press(visual, "delete");
    click(visual, CONFIRM_ACCEPT_SELECTOR);
}

/// The wizard fixture with Bob's card unreadable, taken to its last step with Ada chosen and on
/// to the Library's characters.
fn open_characters_over_the_last_step(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext) {
    let (startup, _, _) = wizard_startup();
    corrupt_stored_card(BOB_NAME);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME], None);
    open_cards_over_the_last_step(&mut visual, Kind::Character);
    (view, visual)
}

/// Takes the open wizard to its last step with the characters and the persona named.
fn finalize_with(visual: &mut VisualTestContext, characters: &[&str], persona: Option<&str>) {
    for name in characters {
        click(visual, leak(new_chat_card(name)));
    }
    click(visual, WIZARD_NEXT_SELECTOR);
    click(visual, leak(new_chat_persona(persona)));
    click(visual, WIZARD_NEXT_SELECTOR);
}

/// Closes the Library over the wizard's last step and goes back to its first.
fn close_library_and_go_back(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    keys(visual, "escape");
    assert!(library_closed(view, visual));
    click(visual, WIZARD_BACK_SELECTOR);
    click(visual, WIZARD_BACK_SELECTOR);
}

#[gpui::test]
async fn characters_changed_over_a_later_step_are_the_ones_back_leads_to(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_characters_over_the_last_step(cx);
    click(&mut visual, NEW_SELECTOR);
    type_into_focus(&mut visual, "Grace");
    save(&mut visual);
    delete_card(&mut visual, Kind::Character, ADA_NAME);

    close_library_and_go_back(&view, &mut visual);

    assert_eq!(
        wizard_cards(&view, &visual),
        [
            "Bob Builder, Used by no sessions",
            "Grace, Used by no sessions"
        ]
    );
    assert_eq!(chosen_character(&view, &visual), None);
}

#[gpui::test]
async fn a_member_deleted_over_the_last_step_leaves_the_session_create_makes(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME, BOB_NAME], None);
    open_cards_over_the_last_step(&mut visual, Kind::Character);
    delete_card(&mut visual, Kind::Character, ADA_NAME);
    press(&mut visual, "escape");

    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Bob Builder without a persona")
    );
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    assert!(!wizard_is_open(&view, &visual), "the session is created");
    let created = open_id(&view, &visual).expect("the new session is open");
    assert_eq!(stored_roles(&created), (Some(BOB_NAME.to_owned()), None));
}

#[gpui::test]
async fn a_character_deleted_after_a_refused_create_is_asked_for_in_place_of_the_reason(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = create_a_refused_session(cx, |_| {});
    assert!(wizard_error(&view, &visual).is_some());

    open_cards_over_the_last_step(&mut visual, Kind::Character);
    delete_card(&mut visual, Kind::Character, ADA_NAME);

    assert_eq!(wizard_error(&view, &visual), None);
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Choose a character to continue")
    );
}

#[gpui::test]
async fn the_last_step_without_its_only_character_asks_for_one_and_creates_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME], None);
    open_cards_over_the_last_step(&mut visual, Kind::Character);
    delete_card(&mut visual, Kind::Character, ADA_NAME);
    press(&mut visual, "escape");

    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Choose a character to continue")
    );
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(wizard_error(&view, &visual), None, "nothing is asked for");
    assert!(wizard_is_open(&view, &visual));
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(stored_sessions()[0].id, first);
}

#[gpui::test]
async fn a_member_renamed_over_the_last_step_joins_the_group_under_the_new_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME, BOB_NAME], None);

    open_cards_over_the_last_step(&mut visual, Kind::Character);
    click(&mut visual, leak(library_card(Kind::Character, BOB_NAME)));
    press(&mut visual, "f2");
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "Robert");
    save(&mut visual);
    press(&mut visual, "escape");
    click(&mut visual, WIZARD_NEXT_SELECTOR);

    if wizard_is_open(&view, &visual) {
        panic!("no group: {:?}", wizard_error(&view, &visual));
    }
    assert_ne!(open_id(&view, &visual), Some(first));
}

#[gpui::test]
async fn personas_changed_over_a_later_step_are_the_ones_the_persona_step_shows(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, first, _) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME], Some(CHARLES_NAME));
    open_cards_over_the_last_step(&mut visual, Kind::Persona);

    click(&mut visual, NEW_SELECTOR);
    type_into_focus(&mut visual, "Abe");
    save(&mut visual);
    click(&mut visual, leak(library_card(Kind::Persona, DANA_NAME)));
    press(&mut visual, "f2");
    press(&mut visual, "tab");
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "A writer.");
    save(&mut visual);
    delete_card(&mut visual, Kind::Persona, CHARLES_NAME);
    press(&mut visual, "escape");

    assert_eq!(chosen_persona(&view, &visual), PersonaPick::Undecided);
    assert_eq!(
        wizard_summary(&view, &visual).as_deref(),
        Some("Choose a persona to continue")
    );
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(stored_sessions()[0].id, first);
    click(&mut visual, WIZARD_BACK_SELECTOR);
    assert_eq!(wizard_cards(&view, &visual), ["No persona", "Abe", "Dana"]);
    click(&mut visual, leak(new_chat_persona(Some(DANA_NAME))));
    assert_eq!(wizard_about(&view, &visual).as_deref(), Some("A writer."));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    let created = open_id(&view, &visual).expect("the new session is open");
    assert_eq!(
        stored_roles(&created),
        (Some(ADA_NAME.to_owned()), Some(DANA_NAME.to_owned()))
    );
}

#[gpui::test]
async fn a_persona_picture_changed_over_a_later_step_shows_on_the_persona_step(
    cx: &mut TestAppContext,
) {
    let data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    let charles = persona_id(CHARLES_NAME);
    let db = stored_database();
    db.set_persona_picture(
        &charles,
        include_bytes!("../../../cli/tests/fixtures/ada-card.png"),
    )
    .expect("the first picture is stored");
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME], Some(CHARLES_NAME));
    open_cards_over_the_last_step(&mut visual, Kind::Persona);
    click(&mut visual, leak(library_card(Kind::Persona, CHARLES_NAME)));

    let path = data_dir.path().join("picture.png");
    let icon = include_bytes!("../../../../packaging/icons/dev.wsquarepa.Adamantine-256.png");
    std::fs::write(&path, icon).expect("the picture file is written");
    choose_picture(&mut visual, Some(&path));
    press(&mut visual, "escape");
    click(&mut visual, WIZARD_BACK_SELECTOR);

    let stored = db
        .load_persona_picture(&charles)
        .expect("the picture is read");
    let portrait = PortraitId::Persona(charles);
    wait_until(&mut visual, |visual| {
        wizard_picture(&view, visual, &portrait) == stored
    });
}

#[gpui::test]
async fn a_preset_deleted_over_the_wizard_gives_way_to_default(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, warm) = open_wizard_app(cx, None);
    open_wizard(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    click(&mut visual, leak(new_chat_persona(None)));
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    pick(
        &mut visual,
        WIZARD_PRESET_SELECTOR,
        new_chat_preset_selector(warm),
    );
    pick(
        &mut visual,
        WIZARD_PRESET_SELECTOR,
        WIZARD_NEW_PRESET_SELECTOR.to_owned(),
    );
    click(&mut visual, EDITOR_BACK_SELECTOR);
    click(&mut visual, preset_row(warm));
    press(&mut visual, "delete");
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    press(&mut visual, "escape");
    assert!(library_closed(&view, &visual));

    assert_eq!(
        wizard_value(&view, &visual, |wizard, _| wizard.sampling_preset()),
        DEFAULT_SAMPLING_PRESET_ID
    );
    click(&mut visual, WIZARD_PRESET_SELECTOR);
    assert!(rendered(&mut visual, leak(new_chat_preset_selector(warm))).is_none());
    press(&mut visual, "escape");
    click(&mut visual, WIZARD_NEXT_SELECTOR);
    assert!(!wizard_is_open(&view, &visual), "the session is created");
}

#[gpui::test]
async fn an_unreadable_card_that_an_import_replaced_can_be_chosen(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_characters_over_the_last_step(cx);
    let (_files, paths) =
        files_to_import(&[("bob.json", r#"{"name": "Bob Builder", "description": "d"}"#)]);
    import_through_the_dialog(&mut visual, &paths);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    commit_import(&view, &mut visual);
    keys(&mut visual, "escape");

    close_library_and_go_back(&view, &mut visual);
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    click(&mut visual, leak(new_chat_card(BOB_NAME)));

    assert_eq!(wizard_error(&view, &visual), None);
    assert_eq!(
        chosen_character(&view, &visual).as_deref(),
        Some(BOB_NAME),
        "Ada was dropped"
    );
}

#[gpui::test]
async fn the_first_message_shows_no_initials_while_the_picture_is_read(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _, _) = wizard_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let ada = character_id(ADA_NAME);
    stored_database()
        .set_character_picture(&ada, ADA_PICTURE)
        .expect("the picture is stored");
    press_new_chat_button(&mut visual);
    allow_library_reads(&visual);
    click_without_running_tasks(&mut visual, START_CHARACTER_SELECTOR);

    // The first frame asks for the picture, which a later task brings.
    wait_until_ticking(&mut visual, |visual, _| {
        rendered(visual, WIZARD_FIRST_MESSAGE_SELECTOR).is_some()
    });

    let portrait = PortraitId::Character(ada);
    assert_eq!(wizard_picture(&view, &visual, &portrait), None);
    assert!(!shows_initials(&mut visual, WIZARD_FIRST_MESSAGE_SELECTOR));
    settle_stored_work(&mut visual);
    assert!(wizard_picture(&view, &visual, &portrait).is_some());
}

#[gpui::test]
async fn a_character_replaced_by_an_import_shows_its_new_picture_in_the_library_and_the_wizard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) = open_wizard_app(cx, None);
    let db = stored_database();
    import_card(&db, r#"{"name": "Ada", "description": "d"}"#);
    let ada = character_id("Ada");
    let icon = include_bytes!("../../../../packaging/icons/dev.wsquarepa.Adamantine-256.png");
    db.set_character_picture(&ada, icon)
        .expect("the first picture is stored");
    let portrait = PortraitId::Character(ada.clone());
    let in_library = |visual: &VisualTestContext| {
        library(&view, visual).read_with(visual, |library, _| {
            let picture = library.picture(&portrait)?;
            Some(picture.bytes.clone())
        })
    };
    open_wizard(&view, &mut visual);
    wait_until(&mut visual, |visual| {
        wizard_picture(&view, visual, &portrait).is_some()
    });
    finalize_with(&mut visual, &["Ada"], None);
    open_cards_over_the_last_step(&mut visual, Kind::Character);
    wait_until(&mut visual, |visual| in_library(visual).is_some());

    let files = tempfile::tempdir().expect("a directory for the file");
    let card = files.path().join("ada.png");
    std::fs::write(&card, ADA_PICTURE).expect("the file is written");
    import_through_the_dialog(&mut visual, &[card]);
    import_rows(&view, &mut visual);
    choose_replace(&mut visual, 0, 0);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    commit_import(&view, &mut visual);
    keys(&mut visual, "escape");

    let stored = db
        .load_character_picture(&ada)
        .expect("the picture is read");
    assert_ne!(stored.as_deref(), Some(icon.as_slice()));
    wait_until(&mut visual, |visual| in_library(visual) == stored);
    close_library_and_go_back(&view, &mut visual);
    wait_until(&mut visual, |visual| {
        wizard_picture(&view, visual, &portrait) == stored
    });
}

#[gpui::test]
async fn characters_imported_from_the_empty_wizard_are_listed_in_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_wizard(&view, &mut visual);
    allow_library_reads(&visual);
    let (_files, paths) =
        files_to_import(&[("grace.json", r#"{"name": "Grace", "description": "d"}"#)]);

    click(&mut visual, WIZARD_IMPORT_SELECTOR);
    visual.simulate_path_prompt_response(|_| Some(paths));
    settle_stored_work(&mut visual);
    import_rows(&view, &mut visual);
    commit_import(&view, &mut visual);
    keys(&mut visual, "escape");

    assert_eq!(
        listed_cards(&view, &mut visual),
        ["Grace, Used by no sessions"]
    );
}

#[gpui::test]
async fn an_import_that_ends_after_the_library_closed_still_lists_its_characters_in_the_wizard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_wizard(&view, &mut visual);
    allow_library_reads(&visual);
    let (_files, paths) =
        files_to_import(&[("grace.json", r#"{"name": "Grace", "description": "d"}"#)]);
    click(&mut visual, WIZARD_IMPORT_SELECTOR);
    visual.simulate_path_prompt_response(|_| Some(paths));
    settle_stored_work(&mut visual);
    import_rows(&view, &mut visual);
    let holder = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    holder
        .execute_batch("BEGIN IMMEDIATE")
        .expect("the write lock is taken");

    click(&mut visual, IMPORT_COMMIT_SELECTOR);
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    assert!(wizard_cards(&view, &visual).is_empty());
    click(&mut visual, WIZARD_IMPORT_SELECTOR);
    assert!(
        !visual.did_prompt_for_paths(),
        "no other import can start while this one runs"
    );
    holder
        .execute_batch("ROLLBACK")
        .expect("the lock is released");

    assert_eq!(
        listed_cards(&view, &mut visual),
        ["Grace, Used by no sessions"]
    );
}

#[gpui::test]
async fn the_ways_on_without_a_character_are_one_aligned_column_at_every_window_size(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_wizard(&view, &mut visual);

    for (width, height) in [(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT), (1200., 800.)] {
        visual.simulate_resize(size(px(width), px(height)));
        let dialog = bounds_of(&mut visual, NEW_CHAT_WIZARD_SELECTOR);
        let header = bounds_of(&mut visual, WIZARD_HEADER_SELECTOR);
        let footer = bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR);
        let [import, create] = [WIZARD_IMPORT_SELECTOR, WIZARD_CREATE_SELECTOR]
            .map(|selector| bounds_of(&mut visual, selector));

        assert!(import.top() > header.bottom() && create.bottom() < footer.top());
        assert_eq!(rendered(&mut visual, WIZARD_NEXT_SELECTOR), None);
        assert_eq!(rendered(&mut visual, WIZARD_SUMMARY_SELECTOR), None);
        assert_eq!(footer.size.height, px(57.), "the bar keeps its height");
        assert_eq!(create.size, import.size);
        for choice in [import, create] {
            assert_eq!(choice.center().x, dialog.center().x);
        }
        assert!(import.left() > dialog.left());
    }

    activate_focused(&mut visual);
    assert!(
        visual.did_prompt_for_paths(),
        "the step starts on the first way on"
    );
    visual.simulate_path_prompt_response(|_| None);
}
