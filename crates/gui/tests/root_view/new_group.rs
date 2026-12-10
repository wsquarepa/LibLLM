//! Creating a group chat in the new chat wizard.

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::sampling_presets;
use adamantine_app::sessions_store;
use adamantine_core::config::Config;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::sampling::SamplingParams;
use adamantine_gui::app_view::AppView;
use adamantine_gui::composer_chips::{ChipKind, PERSONA_CHIP_SELECTOR};
use adamantine_gui::group_settings::{
    GroupSettings, SCENARIO_EXPAND_SELECTOR, SCENARIO_SELECTOR, speaker_mode_selector,
    talkativeness_slider_selector,
};
use adamantine_gui::keyboard::EXPAND_FIELD_KEYS;
use adamantine_gui::launch::{self, Target};
use adamantine_gui::new_chat::{
    NewChatWizard, WIZARD_BACK_SELECTOR, WIZARD_DETAIL_SELECTOR, WIZARD_ERROR_SELECTOR,
    WIZARD_FOOTER_SELECTOR, WIZARD_NEXT_SELECTOR, WIZARD_NOTE_SELECTOR, WIZARD_PRESET_SELECTOR,
    new_chat_card_selector,
};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px, size};
use uuid::Uuid;

use crate::support::*;

/// Characters named "C1" to "C`characters`", the persona Charles and one open session.
fn open_numbered_cast_app(
    cx: &mut TestAppContext,
    characters: usize,
) -> (Entity<AppView>, VisualTestContext) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    for number in 1..=characters {
        import_card(&db, &BOB_CARD.replace(BOB_NAME, &format!("C{number}")));
    }
    import_persona(&db, CHARLES_NAME, "An inventor of engines.");
    sessions_store::create_session(&mut db).expect("a session is created");
    drop(db);
    open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)))
}

fn chosen_names(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    let chosen = wizard_value(view, visual, |wizard| wizard.chosen_characters().to_vec());
    let db = stored_database();
    chosen
        .iter()
        .map(|id| db.load_character_name(id).expect("the name is read"))
        .collect()
}

fn summary(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, NewChatWizard::summary)
}

fn note(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, |wizard| wizard.note().map(str::to_owned))
}

fn error(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    wizard_value(view, visual, |wizard| wizard.error().map(str::to_owned))
}

fn click_card(visual: &mut VisualTestContext, name: &str) {
    click(visual, leak(new_chat_card(name)));
}

#[gpui::test]
async fn step_one_selects_characters_in_picking_order_and_stops_at_eight(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_numbered_cast_app(cx, 9);
    open_wizard(&view, &mut visual);

    click_card(&mut visual, "C2");
    click_card(&mut visual, "C1");
    assert_eq!(chosen_names(&view, &visual), ["C2", "C1"]);
    assert_eq!(
        summary(&view, &visual).as_deref(),
        Some("2 characters selected")
    );
    assert_eq!(note(&view, &visual), None);

    for number in 3..=8 {
        click_card(&mut visual, &format!("C{number}"));
    }
    click_card(&mut visual, "C9");

    assert_eq!(chosen_names(&view, &visual).len(), 8);
    assert_eq!(
        note(&view, &visual).as_deref(),
        Some("A group chat takes at most 8 characters")
    );
    assert!(rendered(&mut visual, WIZARD_NOTE_SELECTOR).is_some());

    click_card(&mut visual, "C1");
    assert_eq!(
        chosen_names(&view, &visual),
        ["C2", "C3", "C4", "C5", "C6", "C7", "C8"],
        "a second click drops a character"
    );
    assert_eq!(note(&view, &visual), None);
}

/// Gives the card `name` the name `other` behind the app's back, as only a damaged database
/// can: the index that keeps names unique is dropped first.
fn rename_to_a_taken_name(name: &str, other: &str) {
    let db = rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens");
    db.execute_batch("DROP INDEX idx_characters_name_key")
        .expect("the index is dropped");
    let renamed = db
        .execute(
            "UPDATE characters SET name = ?1 WHERE name = ?2",
            [other, name],
        )
        .expect("the card is renamed");
    assert_eq!(renamed, 1);
}

#[gpui::test]
async fn two_characters_sharing_a_name_are_refused_on_step_one(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_numbered_cast_app(cx, 3);
    rename_to_a_taken_name("C2", "c1");
    open_wizard(&view, &mut visual);
    let [first, second] = {
        let db = stored_database();
        let mut ids: Vec<_> = db
            .list_characters()
            .expect("the cards are listed")
            .into_iter()
            .filter(|(_, name)| name.eq_ignore_ascii_case("c1"))
            .map(|(id, _)| leak(new_chat_card_selector(&id)))
            .collect();
        ids.sort_unstable();
        <[&str; 2]>::try_from(ids).expect("two cards share the name")
    };

    click(&mut visual, first);
    let panel = bounds_of(&mut visual, WIZARD_DETAIL_SELECTOR);
    let footer = bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR);
    click(&mut visual, second);

    wait_until(&mut visual, |visual| error(&view, visual).is_some());
    draw_again(&mut visual);
    assert_eq!(
        bounds_of(&mut visual, WIZARD_DETAIL_SELECTOR).size,
        panel.size,
        "the refusal takes no height from the step"
    );
    assert_eq!(bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR), footer);
    let shown = bounds_of(&mut visual, WIZARD_ERROR_SELECTOR);
    let next = bounds_of(&mut visual, WIZARD_NEXT_SELECTOR);
    assert!(footer.contains(&shown.origin), "{shown:?} {footer:?}");
    assert!(shown.bottom() <= footer.bottom(), "{shown:?} {footer:?}");
    assert!(shown.right() <= next.left(), "{shown:?} {next:?}");
    let refusal = error(&view, &visual).expect("the refusal is shown");
    assert!(
        refusal.contains("two members of the group are named"),
        "{refusal}"
    );
    assert!(rendered(&mut visual, WIZARD_ERROR_SELECTOR).is_some());
    keys(&mut visual, primary_enter());
    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::announcement),
        "Step 1 of 3"
    );

    click(&mut visual, second);
    assert_eq!(error(&view, &visual), None, "dropping one clears it");
    click_card(&mut visual, "C3");
    assert_eq!(error(&view, &visual), None);
    keys(&mut visual, primary_enter());
    assert_eq!(
        wizard_value(&view, &visual, NewChatWizard::announcement),
        "Step 2 of 3"
    );
}

const CAROL_NAME: &str = "Carol Shaw";

/// Ada (who has a first message), Bob, Carol, the persona Charles, the sampling preset "Warm"
/// and one open session, with Charles as the default persona. Returns Warm's id.
fn open_cast_app(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext, Uuid) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ANNOTATED_ADA_CARD);
    import_card(&db, BOB_CARD);
    import_card(&db, &BOB_CARD.replace(BOB_NAME, CAROL_NAME));
    let charles = import_persona(&db, CHARLES_NAME, "An inventor of engines.");
    let warm = sampling_presets::create(&db, "Warm", &SamplingParams::default())
        .expect("the preset is stored");
    sessions_store::create_session(&mut db).expect("a session is created");
    drop(db);
    adamantine_config::save(&Config {
        default_persona: Some(charles),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));
    (view, visual, warm)
}

fn group_settings(view: &Entity<AppView>, visual: &VisualTestContext) -> Entity<GroupSettings> {
    wizard(view, visual).read_with(visual, |wizard, _| wizard.group_settings().clone())
}

fn shares(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    group_settings(view, visual).read_with(visual, |settings, _| settings.share_labels())
}

fn mode(view: &Entity<AppView>, visual: &VisualTestContext) -> ChatMode {
    group_settings(view, visual).read_with(visual, |settings, _| settings.chat_mode())
}

/// The stored cast of session `id`: each member's name, talkativeness and action value.
fn stored_cast(id: &str) -> Vec<(String, f32, f32)> {
    let db = stored_database();
    sessions_store::open_session(&db, id)
        .expect("session opens")
        .characters
        .iter()
        .map(|member| {
            let name = db
                .load_character_name(&member.id)
                .expect("the name is read");
            (name, member.talkativeness, member.action_points)
        })
        .collect()
}

#[gpui::test]
async fn a_group_is_created_by_keyboard_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, warm) = open_cast_app(cx);
    open_wizard(&view, &mut visual);

    keys(&mut visual, "tab space right space right space");
    assert_eq!(
        chosen_names(&view, &visual),
        [ADA_NAME, BOB_NAME, CAROL_NAME]
    );
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());

    assert_eq!(
        summary(&view, &visual).as_deref(),
        Some("Creating a group chat with 3 characters as Charles")
    );
    assert_eq!(shares(&view, &visual), ["33%", "33%", "33%"]);
    assert_eq!(mode(&view, &visual), ChatMode::ActionValue);
    keys(&mut visual, "enter down enter");

    // Three members give six notches, and each starts on the third.
    keys(&mut visual, "tab right right right");
    keys(&mut visual, "tab home");
    keys(&mut visual, "tab left");
    assert_eq!(shares(&view, &visual), ["75%", "0%", "25%"]);

    keys(&mut visual, "tab down");
    assert_eq!(mode(&view, &visual), ChatMode::WeightedRandom);
    keys(&mut visual, "down");
    assert_eq!(mode(&view, &visual), ChatMode::RoundRobin);
    keys(&mut visual, "up");
    assert_eq!(mode(&view, &visual), ChatMode::WeightedRandom);

    // The speaker modes are one tab stop, so one Tab leaves them for the scenario.
    keys(&mut visual, "tab");
    type_text(&mut visual, "A shared workshop.");
    keys(&mut visual, primary_enter());

    assert!(!wizard_is_open(&view, &visual));
    let created = open_id(&view, &visual).expect("the new group is open");
    let cast = stored_cast(&created);
    assert_eq!(
        cast,
        [
            (ADA_NAME.to_owned(), 1.0, 1.0),
            (BOB_NAME.to_owned(), 0.0, f32::INFINITY),
            (CAROL_NAME.to_owned(), 2.0 / 6.0, 3.0),
        ]
    );
    let session = sessions_store::open_session(&stored_database(), &created).expect("opens");
    assert_eq!(session.chat_mode, ChatMode::WeightedRandom);
    assert_eq!(session.scenario.as_deref(), Some("A shared workshop."));
    assert_eq!(
        stored_roles(&created),
        (None, Some(CHARLES_NAME.to_owned()))
    );
    assert_eq!(linked_preset(&created), warm);
    assert_eq!(stored_messages(&created), Vec::new(), "no greetings");
    assert_eq!(stored_sessions().len(), 2);

    click(&mut visual, PERSONA_CHIP_SELECTOR);
    assert_eq!(open_menu(&view, &visual), None, "the persona is locked");
    assert_eq!(chip_label(&view, &visual, ChipKind::Persona), CHARLES_NAME);
}

/// Takes the open wizard to its last step with the characters named, without a persona change.
fn finalize_with(visual: &mut VisualTestContext, names: &[&str]) {
    for name in names {
        click_card(visual, name);
    }
    keys(visual, primary_enter());
    keys(visual, primary_enter());
}

/// Clicks the far end of the slider of the member at `position`.
fn click_slider_end(visual: &mut VisualTestContext, position: usize) {
    let track = bounds_of(visual, leak(talkativeness_slider_selector(position)));
    visual.simulate_click(
        point(track.right() - px(1.), track.center().y),
        Modifiers::none(),
    );
    visual.run_until_parked();
}

#[gpui::test]
async fn the_sliders_are_off_in_the_modes_that_ignore_talkativeness(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_cast_app(cx);
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME, BOB_NAME]);

    for ignoring in [ChatMode::RoundRobin, ChatMode::Directed] {
        click(&mut visual, speaker_mode_selector(ignoring));
        assert_eq!(mode(&view, &visual), ignoring);
        click_slider_end(&mut visual, 0);
        assert_eq!(shares(&view, &visual), ["50%", "50%"], "{ignoring:?}");
    }
    // Coming back to the step starts on the preset select, whose next stop is now the chosen
    // mode, Directed, rather than a slider.
    click(&mut visual, WIZARD_BACK_SELECTOR);
    keys(&mut visual, primary_enter());
    keys(&mut visual, "tab up up");
    assert_eq!(mode(&view, &visual), ChatMode::WeightedRandom);

    click_slider_end(&mut visual, 0);
    assert_eq!(shares(&view, &visual), ["67%", "33%"]);
}

#[gpui::test]
async fn going_back_to_change_the_cast_keeps_the_choices_made_for_the_rest(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_cast_app(cx);
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME, BOB_NAME]);
    click_slider_end(&mut visual, 0);
    click(&mut visual, speaker_mode_selector(ChatMode::WeightedRandom));
    click(&mut visual, SCENARIO_SELECTOR);
    type_text(&mut visual, "Rain.");

    click(&mut visual, WIZARD_BACK_SELECTOR);
    click(&mut visual, WIZARD_BACK_SELECTOR);
    finalize_with(&mut visual, &[CAROL_NAME]);

    assert_eq!(shares(&view, &visual), ["50%", "25%", "25%"]);
    assert_eq!(mode(&view, &visual), ChatMode::WeightedRandom);
    keys(&mut visual, primary_enter());
    let created = open_id(&view, &visual).expect("the new group is open");
    let session = sessions_store::open_session(&stored_database(), &created).expect("opens");
    assert_eq!(session.scenario.as_deref(), Some("Rain."));
    assert_eq!(session.characters.len(), 3);
}

#[gpui::test]
async fn cancelling_a_group_leaves_nothing_behind(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_cast_app(cx);
    let before = open_id(&view, &visual);
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME, BOB_NAME]);

    keys(&mut visual, "escape");

    assert!(!wizard_is_open(&view, &visual));
    assert_eq!(stored_sessions().len(), 1);
    assert_eq!(open_id(&view, &visual), before);
}

#[gpui::test]
async fn the_scenario_field_expands_over_the_step_and_escape_collapses_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_cast_app(cx);
    open_wizard(&view, &mut visual);
    finalize_with(&mut visual, &[ADA_NAME, BOB_NAME]);
    let collapsed = bounds_of(&mut visual, SCENARIO_SELECTOR);
    click(&mut visual, SCENARIO_SELECTOR);

    keys(&mut visual, EXPAND_FIELD_KEYS);

    let expanded = bounds_of(&mut visual, SCENARIO_SELECTOR);
    assert!(
        expanded.size.height > collapsed.size.height * 2.,
        "{expanded:?} from {collapsed:?}"
    );
    assert_eq!(rendered(&mut visual, WIZARD_PRESET_SELECTOR), None);
    assert_eq!(
        rendered(&mut visual, leak(talkativeness_slider_selector(0))),
        None
    );

    keys(&mut visual, "escape");

    assert!(wizard_is_open(&view, &visual));
    assert!(rendered(&mut visual, WIZARD_PRESET_SELECTOR).is_some());
    assert_eq!(bounds_of(&mut visual, SCENARIO_SELECTOR), collapsed);
}

#[gpui::test]
async fn a_full_group_fits_the_last_step_of_the_smallest_dialog(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_numbered_cast_app(cx, 8);
    visual.simulate_resize(size(px(900.), px(640.)));
    open_wizard(&view, &mut visual);
    for number in 1..=8 {
        keys(&mut visual, filter_shortcut());
        keys(&mut visual, "backspace backspace");
        type_text(&mut visual, &format!("C{number}"));
        click_card(&mut visual, &format!("C{number}"));
    }
    keys(&mut visual, primary_enter());
    keys(&mut visual, primary_enter());

    // The Scenario field at its tallest.
    click(&mut visual, SCENARIO_SELECTOR);
    for _ in 0..12 {
        type_text(&mut visual, "line");
        keys(&mut visual, "enter");
    }

    let footer = bounds_of(&mut visual, WIZARD_FOOTER_SELECTOR);
    for lowest in [
        leak(talkativeness_slider_selector(7)),
        speaker_mode_selector(ChatMode::Directed),
        SCENARIO_EXPAND_SELECTOR,
    ] {
        let control = bounds_of(&mut visual, lowest);
        assert!(
            control.bottom() <= footer.top(),
            "{lowest} at {control:?} is under the footer at {footer:?}"
        );
    }
}
