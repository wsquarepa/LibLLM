//! The Cast chip of a group and its Edit group… dialog.

use std::collections::HashMap;
use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::sessions_store::{self, GroupEdit};
use adamantine_core::character::CharacterId;
use adamantine_core::config::Config;
use adamantine_core::group_chat::{CharacterAttachment, ChatMode};
use adamantine_core::session::{Role, Session, generate_session_id};
use adamantine_gui::app_view::{AppView, FEEDBACK_REPORT_SELECTOR};
use adamantine_gui::chat_view::NEXT_ROUND_SELECTOR;
use adamantine_gui::composer_chips::{
    CAST_EDIT_GROUP_SELECTOR, CHARACTER_CHIP_SELECTOR, ChipKind, cast_member_selector,
    cast_next_likely_selector, cast_speaking_selector, character_edit_selector,
};
use adamantine_gui::edit_group::{
    EDIT_GROUP_CANCEL_SELECTOR, EDIT_GROUP_ERROR_SELECTOR, EDIT_GROUP_FOOTER_SELECTOR,
    EDIT_GROUP_PANEL_SELECTOR, EDIT_GROUP_SAVE_SELECTOR, EDIT_GROUP_SETTINGS_TAB_SELECTOR,
    EditGroupDialog, edit_group_add_selector, edit_group_remove_selector,
};
use adamantine_gui::group_settings::{
    SCENARIO_SELECTOR, speaker_mode_selector, talkativeness_slider_selector,
};
use adamantine_gui::launch::{self, Target};
use adamantine_gui::library::editor::EDITOR_CANCEL_SELECTOR;
use gpui::{
    Bounds, Entity, Hsla, Keystroke, Modifiers, MouseButton, Pixels, ScaledPixels, TestAppContext,
    VisualTestContext, point, px,
};
use gpui_component::Theme;
use tokio::runtime::Runtime;

use crate::support::*;

const EDIT_GROUP_ERROR_DETAILS_SELECTOR: &str = "edit-group-error-details";

const CYD: &str = "Cyd Marsh";
const FRAME: Duration = Duration::from_millis(16);
const RING_SETTLING_FRAMES: usize = 60;
/// Past a slider's own bounds, where its thumb and the thumb's ring can reach.
const SLIDER_RING_REACH: Pixels = px(12.);
/// Past a button's bounds, where its focus ring is drawn.
const CONTROL_RING_REACH: Pixels = px(6.);

/// Opens the app on the group of [`open_group_with`], set up as `setup`, with the card Cyd Marsh
/// stored besides. Returns the session's id and the ids of Ada, Bob and Cyd.
fn open_group_and_cyd(
    cx: &mut TestAppContext,
    api_url: &str,
    setup: GroupSetup,
) -> (Entity<AppView>, VisualTestContext, String, [CharacterId; 3]) {
    let (view, visual, id) = open_group_with(cx, Config::default(), api_url, setup, &[], None);
    let db = stored_database();
    let cyd = import_card(&db, &BOB_CARD.replace(BOB_NAME, CYD));
    let [ada, bob] = [ADA, BOB].map(|name| character_named(&db, name));
    (view, visual, id, [ada, bob, cyd])
}

fn character_named(db: &adamantine_storage::db::Database, name: &str) -> CharacterId {
    db.list_characters()
        .expect("the cards are listed")
        .into_iter()
        .find_map(|(id, listed)| (listed == name).then_some(id))
        .unwrap_or_else(|| panic!("{name} is stored"))
}

fn dialog(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<Entity<EditGroupDialog>> {
    view.read_with(visual, |view, _| view.edit_group_dialog().cloned())
}

fn dialog_value<T>(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    read: impl FnOnce(&EditGroupDialog, &gpui::App) -> T,
) -> T {
    dialog(view, visual)
        .expect("Edit group… is open")
        .read_with(visual, read)
}

/// Opens the Cast menu and takes its Edit group… row, then waits for the dialog.
fn open_edit_group(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    activate_window(visual);
    allow_library_reads(visual);
    click(visual, CHARACTER_CHIP_SELECTOR);
    click(visual, CAST_EDIT_GROUP_SELECTOR);
    wait_until(visual, |visual| dialog(view, visual).is_some());
}

pub(crate) fn open_edit_group_by_key(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    activate_window(visual);
    allow_library_reads(visual);
    click(visual, CHARACTER_CHIP_SELECTOR);
    press(visual, "tab");
    activate_focused(visual);
    wait_until(visual, |visual| dialog(view, visual).is_some());
}

/// The dialog's cast, its speaker mode, its scenario and each member's talkativeness by name.
fn dialog_choices(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> (Vec<CharacterId>, ChatMode, String, HashMap<String, f32>) {
    dialog_value(view, visual, |dialog, cx| {
        let settings = dialog.settings().read(cx);
        (
            dialog.members(),
            settings.chat_mode(),
            settings.scenario(cx),
            settings.talkativeness(),
        )
    })
}

/// Each stored member with its talkativeness and action value, in cast order.
fn stored_cast(id: &str) -> Vec<(CharacterId, f32, f32)> {
    stored_session(id)
        .characters
        .iter()
        .map(|member| {
            (
                member.id.clone(),
                member.talkativeness,
                member.action_points,
            )
        })
        .collect()
}

#[gpui::test]
async fn the_cast_chip_names_the_group_and_its_menu_marks_who_speaks(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["I am {{char}}", "And I am {{char}}"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, [ada, bob, _]) =
        open_group_and_cyd(cx, &replies.api_url, GroupSetup::default());

    assert_eq!(chip_label(&view, &visual, ChipKind::Character), "Cast (2)");
    click(&mut visual, CHARACTER_CHIP_SELECTOR);

    assert_eq!(open_menu(&view, &visual), Some(ChipKind::Character));
    for member in [&ada, &bob] {
        let row = leak(cast_member_selector(member.uuid()));
        assert!(rendered(&mut visual, row).is_some(), "{row}");
    }
    assert!(
        rendered(&mut visual, leak(cast_next_likely_selector(ada.uuid()))).is_some(),
        "Ada has the lowest action value"
    );
    assert!(rendered(&mut visual, leak(cast_next_likely_selector(bob.uuid()))).is_none());
    assert!(rendered(&mut visual, "Speaker mode: By talkativeness").is_some());
    assert!(rendered(&mut visual, CAST_EDIT_GROUP_SELECTOR).is_some());
    assert!(rendered(&mut visual, leak(cast_speaking_selector(ada.uuid()))).is_none());

    press(&mut visual, "escape");
    send(&mut visual, "Hello both");
    wait_for_draft(&view, &mut visual, "I am {{char}}");
    click(&mut visual, CHARACTER_CHIP_SELECTOR);

    assert!(
        rendered(&mut visual, leak(cast_speaking_selector(ada.uuid()))).is_some(),
        "Ada's reply is streaming"
    );
    assert!(rendered(&mut visual, leak(cast_speaking_selector(bob.uuid()))).is_none());

    press(&mut visual, "escape");
}

/// Whether the Cast menu marks `member` "Next likely".
fn marked_next_likely(visual: &mut VisualTestContext, member: &CharacterId) -> bool {
    rendered(visual, leak(cast_next_likely_selector(member.uuid()))).is_some()
}

#[gpui::test]
async fn next_likely_is_hidden_while_a_chain_runs_and_shown_again_once_it_settles(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["I am {{char}}", "And I am {{char}}"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, [ada, bob, _]) =
        open_group_and_cyd(cx, &replies.api_url, GroupSetup::default());
    send(&mut visual, "Hello both");
    wait_for_draft(&view, &mut visual, "I am {{char}}");
    click(&mut visual, CHARACTER_CHIP_SELECTOR);

    assert!(rendered(&mut visual, leak(cast_speaking_selector(ada.uuid()))).is_some());
    assert!(!marked_next_likely(&mut visual, &ada));
    assert!(!marked_next_likely(&mut visual, &bob));

    replies.release();
    wait_for_draft(&view, &mut visual, "And I am {{char}}");
    draw_again(&mut visual);

    assert!(
        rendered(&mut visual, leak(cast_speaking_selector(bob.uuid()))).is_some(),
        "the open menu follows the chain to Bob"
    );
    assert!(rendered(&mut visual, leak(cast_speaking_selector(ada.uuid()))).is_none());
    assert!(
        !marked_next_likely(&mut visual, &ada),
        "Ada just spoke, so she is not next"
    );
    assert!(!marked_next_likely(&mut visual, &bob));

    press(&mut visual, "escape");
    replies.release();
    wait_for_idle_chat(&view, &mut visual);
    click(&mut visual, CHARACTER_CHIP_SELECTOR);

    for member in [&ada, &bob] {
        let speaking = leak(cast_speaking_selector(member.uuid()));
        assert!(rendered(&mut visual, speaking).is_none(), "{speaking}");
    }
    assert_eq!(
        [&ada, &bob]
            .map(|member| marked_next_likely(&mut visual, member))
            .iter()
            .filter(|marked| **marked)
            .count(),
        1,
        "the settled group marks its next likely speaker again"
    );
}

#[gpui::test]
async fn edit_group_adds_a_member_who_starts_fresh_while_the_others_keep_their_turn(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, [ada, bob, cyd]) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    let persona = stored_session(&id).persona;
    open_edit_group(&view, &mut visual);

    assert_eq!(
        dialog_value(&view, &visual, |d, _| d.members()),
        [ada.clone(), bob.clone()]
    );
    click(&mut visual, leak(edit_group_add_selector(cyd.uuid())));
    assert_eq!(
        dialog_value(&view, &visual, |d, _| d.members()),
        [ada.clone(), bob.clone(), cyd.clone()]
    );
    click(&mut visual, EDIT_GROUP_SAVE_SELECTOR);
    settle_stored_work(&mut visual);

    assert!(dialog(&view, &visual).is_none(), "Save closes the dialog");
    assert_eq!(
        stored_cast(&id),
        [(ada, 1.0, 0.0), (bob, 1.0, 0.5), (cyd, 0.5, 2.0)]
    );
    assert_eq!(chip_label(&view, &visual, ChipKind::Character), "Cast (3)");
    assert_eq!(stored_session(&id).persona, persona, "the persona stays");
}

#[gpui::test]
async fn closing_edit_group_opened_by_mouse_puts_the_keyboard_in_the_composer(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    let close: [fn(&mut VisualTestContext); 3] = [
        |visual| click(visual, EDIT_GROUP_SAVE_SELECTOR),
        |visual| click(visual, EDIT_GROUP_CANCEL_SELECTOR),
        |visual| keys(visual, "escape"),
    ];
    for close in close {
        open_edit_group(&view, &mut visual);
        close(&mut visual);
        wait_until(&mut visual, |visual| !dialog_open(visual));
        assert_typing_reaches_the_composer(&view, &mut visual);
        keys(&mut visual, "ctrl-a backspace");
    }
}

#[gpui::test]
async fn closing_edit_group_opened_by_key_returns_to_the_cast_chip(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    open_edit_group_by_key(&view, &mut visual);

    keys(&mut visual, "escape");

    assert!(chip_focused(&view, &mut visual, ChipKind::Character));
}

#[gpui::test]
async fn remove_is_disabled_at_two_members(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, [ada, bob, cyd]) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    open_edit_group(&view, &mut visual);

    assert!(!dialog_value(&view, &visual, |d, _| d.can_remove()));
    click(&mut visual, leak(edit_group_remove_selector(ada.uuid())));
    assert_eq!(
        dialog_value(&view, &visual, |d, _| d.members()),
        [ada.clone(), bob.clone()],
        "a disabled Remove does nothing"
    );

    click(&mut visual, leak(edit_group_add_selector(cyd.uuid())));
    assert!(dialog_value(&view, &visual, |d, _| d.can_remove()));
    click(&mut visual, leak(edit_group_remove_selector(ada.uuid())));
    assert_eq!(
        dialog_value(&view, &visual, |d, _| d.members()),
        [bob.clone(), cyd]
    );
    assert!(!dialog_value(&view, &visual, |d, _| d.can_remove()));
    click(&mut visual, EDIT_GROUP_SAVE_SELECTOR);
    settle_stored_work(&mut visual);

    let stored: Vec<CharacterId> = stored_cast(&id).into_iter().map(|(id, ..)| id).collect();
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0], bob);
}

#[gpui::test]
async fn two_members_sharing_a_name_are_refused_before_save(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, [_, _, cyd]) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    rename_to_a_taken_name(CYD, "ada lovelace");
    open_edit_group(&view, &mut visual);
    let refusal = |visual: &VisualTestContext| {
        dialog_value(&view, visual, |dialog, _| dialog.error()).map(|reason| reason.to_string())
    };
    assert_eq!(refusal(&visual), None);

    click(&mut visual, leak(edit_group_add_selector(cyd.uuid())));

    assert_eq!(
        refusal(&visual).as_deref(),
        Some(
            "two members of the group are named \"ada lovelace\"; \
             choose characters with distinct names"
        )
    );
    assert!(rendered(&mut visual, EDIT_GROUP_ERROR_SELECTOR).is_some());
    click(&mut visual, EDIT_GROUP_SAVE_SELECTOR);
    assert!(dialog(&view, &visual).is_some(), "Save is off");

    click(&mut visual, leak(edit_group_remove_selector(cyd.uuid())));
    assert_eq!(refusal(&visual), None);
}

#[gpui::test]
async fn cancel_restores_the_values_the_dialog_opened_with(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, [ada, bob, cyd]) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    // An off-grid talkativeness, as `admc` may store, is shown as it is stored.
    let talkativeness = HashMap::from([(ADA.to_owned(), 0.37), (BOB.to_owned(), 1.0)]);
    sessions_store::edit_group(
        &mut stored_database(),
        &id,
        &GroupEdit {
            members: &[ada.clone(), bob.clone()],
            talkativeness: &talkativeness,
            chat_mode: ChatMode::WeightedRandom,
            scenario: Some("A workshop."),
        },
    )
    .expect("the group is edited");
    let stored = stored_cast(&id);
    let opening = (
        vec![ada.clone(), bob.clone()],
        ChatMode::WeightedRandom,
        "A workshop.".to_owned(),
        talkativeness,
    );
    open_edit_group(&view, &mut visual);
    assert_eq!(dialog_choices(&view, &visual), opening);

    click(&mut visual, leak(edit_group_add_selector(cyd.uuid())));
    click(&mut visual, EDIT_GROUP_SETTINGS_TAB_SELECTOR);
    click(&mut visual, speaker_mode_selector(ChatMode::Directed));
    click(&mut visual, SCENARIO_SELECTOR);
    type_text(&mut visual, " At night.");
    let (members, mode, scenario, _) = dialog_choices(&view, &visual);
    assert_eq!(members.len(), 3);
    assert_eq!(mode, ChatMode::Directed);
    assert_ne!(scenario, "A workshop.");

    click(&mut visual, EDIT_GROUP_CANCEL_SELECTOR);
    settle_stored_work(&mut visual);

    assert!(dialog(&view, &visual).is_none(), "Cancel closes the dialog");
    assert_eq!(stored_cast(&id), stored, "nothing is stored");
    open_edit_group(&view, &mut visual);
    assert_eq!(dialog_choices(&view, &visual), opening);
}

#[gpui::test]
async fn an_edit_during_a_chain_applies_from_the_next_speaker_choice(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["I am {{char}}", "Never sent"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, _) = open_group_and_cyd(cx, &replies.api_url, GroupSetup::default());
    send(&mut visual, "Hello both");
    wait_for_draft(&view, &mut visual, "I am {{char}}");

    open_edit_group(&view, &mut visual);
    click(&mut visual, EDIT_GROUP_SETTINGS_TAB_SELECTOR);
    click(&mut visual, speaker_mode_selector(ChatMode::Directed));
    click(&mut visual, EDIT_GROUP_SAVE_SELECTOR);
    settle_stored_work(&mut visual);

    assert!(dialog(&view, &visual).is_none());
    assert!(
        chat_value(&view, &visual, |chat, _| chat.is_generating()),
        "the streaming reply goes on"
    );
    assert_eq!(stored_session(&id).chat_mode, ChatMode::Directed);
    replies.release();
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        stored_speakers(&id),
        [Some(ADA.to_owned())],
        "Directed mode chooses no one after Ada"
    );
    assert_eq!(
        shown_texts(&view, &visual),
        ["Hello both", "I am Ada Lovelace"]
    );
}

#[gpui::test]
async fn an_edit_that_lets_a_new_round_find_a_speaker_offers_next_on_the_banner(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Ada again."]);
    let _data_dir = isolated_data_dir();
    let everyone_muted = GroupSetup {
        members: [(0.0, f32::INFINITY), (0.0, f32::INFINITY)],
        ..GroupSetup::default()
    };
    let (view, mut visual, id, _) = open_group_and_cyd(cx, &replies.api_url, everyone_muted);
    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);
    let next_offered = |visual: &VisualTestContext| {
        chat_value(&view, visual, |chat, _| chat.who_speaks_next()).map(|choices| choices.next)
    };
    assert_eq!(next_offered(&visual), Some(false));

    open_edit_group(&view, &mut visual);
    click(&mut visual, EDIT_GROUP_SETTINGS_TAB_SELECTOR);
    click(&mut visual, speaker_mode_selector(ChatMode::RoundRobin));
    click(&mut visual, EDIT_GROUP_SAVE_SELECTOR);
    settle_stored_work(&mut visual);
    assert_eq!(
        next_offered(&visual),
        Some(true),
        "Round robin asks muted members too"
    );

    click(&mut visual, NEXT_ROUND_SELECTOR);
    wait_until(&mut visual, |visual| {
        replies.release();
        !is_generating(&view, visual)
    });
    settle_stored_work(&mut visual);

    assert_eq!(stored_speakers(&id), [Some(ADA.to_owned())]);
    assert_eq!(next_offered(&visual), None, "the reply answers the banner");
}

#[gpui::test]
async fn next_likely_is_hidden_from_send_before_the_first_speaker_starts(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["I am {{char}}", "And I am {{char}}"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, [ada, bob, _]) =
        open_group_and_cyd(cx, &replies.api_url, GroupSetup::default());
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    assert!(marked_next_likely(&mut visual, &ada), "Ada speaks first");
    press(&mut visual, "escape");

    type_message(&mut visual, "Hello both");
    // Enter and the menu in one update, which runs no task, so the frame drawn after it is the
    // one before the chain announces Ada.
    let chips = chat_value(&view, &visual, |chat, _| chat.chips().clone());
    visual.update(|window, cx| {
        assert!(window.dispatch_keystroke(Keystroke::parse("enter").expect("a keystroke"), cx));
        chips.update(cx, |chips, cx| {
            chips
                .open_menu(ChipKind::Character, window, cx)
                .expect("the Cast menu opens");
        });
    });

    assert!(!marked_next_likely(&mut visual, &ada));
    assert!(!marked_next_likely(&mut visual, &bob));
    press(&mut visual, "escape");
    wait_until(&mut visual, |visual| {
        replies.release();
        !is_generating(&view, visual)
    });
    assert_eq!(
        stored_speakers(&id),
        [Some(ADA.to_owned()), Some(BOB.to_owned())]
    );
}

/// The name, picture and name colour of the header of row `index`.
fn header(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
    index: usize,
) -> (String, Option<Vec<u8>>, Option<Hsla>) {
    chat_value(view, visual, |chat, cx| {
        let header = chat
            .message_header(index, cx)
            .unwrap_or_else(|| panic!("row {index} has a header"));
        (
            header.name,
            header.picture.map(|picture| picture.bytes.clone()),
            header.name_colour,
        )
    })
}

#[gpui::test]
async fn a_removed_members_replies_keep_their_name_and_portrait(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        "http://127.0.0.1:9/v1",
        GroupSetup::default(),
        &[
            (Role::User, None, "Hello both"),
            (Role::Assistant, Some(ADA), "Hello."),
        ],
        None,
    );
    let db = stored_database();
    let cyd = import_card(&db, &BOB_CARD.replace(BOB_NAME, CYD));
    let [ada, bob] = [ADA, BOB].map(|name| character_named(&db, name));
    db.set_character_picture(&ada, ADA_PICTURE)
        .expect("the picture is stored");
    let picture = db
        .load_character_picture(&ada)
        .expect("the picture is read")
        .expect("Ada has a picture");
    drop(db);
    click_row(&mut visual, &id);
    let (name, shown, in_cast) = header(&view, &visual, 1);
    assert_eq!((name.as_str(), shown.as_ref()), (ADA, Some(&picture)));
    assert!(
        in_cast.is_some(),
        "a member's name takes its speaker colour"
    );

    open_edit_group(&view, &mut visual);
    click(&mut visual, leak(edit_group_add_selector(cyd.uuid())));
    click(&mut visual, leak(edit_group_remove_selector(ada.uuid())));
    click(&mut visual, EDIT_GROUP_SAVE_SELECTOR);
    settle_stored_work(&mut visual);

    let stored: Vec<CharacterId> = stored_cast(&id).into_iter().map(|(id, ..)| id).collect();
    assert_eq!(stored, [bob, cyd]);
    assert_eq!(
        header(&view, &visual, 1),
        (ADA.to_owned(), Some(picture), None)
    );
}

#[gpui::test]
async fn a_deleted_member_of_an_older_group_is_left_out_of_the_cast_menu_and_edit_group(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let ada = import_card(&db, ADA_CARD);
    let bob = import_card(&db, BOB_CARD);
    let cyd = import_card(&db, &BOB_CARD.replace(BOB_NAME, CYD));
    db.delete_character(&cyd).expect("the card is deleted");
    // A group stored before a deletion took the deleted card out of every cast.
    let session = Session {
        characters: [&ada, &bob, &cyd]
            .map(|id| CharacterAttachment::new(id.clone()))
            .into(),
        ..Session::default()
    };
    db.insert_session(&generate_session_id(), &session, None)
        .expect("the group is stored");
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    assert_eq!(chip_label(&view, &visual, ChipKind::Character), "Cast (2)");
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    assert!(rendered(&mut visual, leak(cast_member_selector(ada.uuid()))).is_some());
    assert!(rendered(&mut visual, leak(cast_member_selector(cyd.uuid()))).is_none());
    press(&mut visual, "escape");

    open_edit_group(&view, &mut visual);
    assert_eq!(dialog_choices(&view, &visual).0, [ada, bob]);
}

#[gpui::test]
async fn edit_group_opens_with_the_group_already_in_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, [ada, _, cyd]) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    activate_window(&mut visual);
    allow_library_reads(&visual);
    click(&mut visual, CHARACTER_CHIP_SELECTOR);

    click_without_running_tasks(&mut visual, CAST_EDIT_GROUP_SELECTOR);
    step_until_dialog(&mut visual);

    assert!(dialog(&view, &visual).is_some());
    for selector in [
        edit_group_remove_selector(ada.uuid()),
        edit_group_add_selector(cyd.uuid()),
    ] {
        let selector = leak(selector);
        assert!(rendered(&mut visual, selector).is_some(), "{selector}");
    }
}

#[gpui::test]
async fn a_group_that_cannot_be_read_says_so_in_a_toast_and_opens_no_dialog(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id, _) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    let shown = capture_feedback(cx);
    activate_window(&mut visual);
    allow_library_reads(&visual);
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    stored_database()
        .delete_session(&id)
        .expect("the group is deleted behind the app's back");

    click(&mut visual, CAST_EDIT_GROUP_SELECTOR);
    wait_until(&mut visual, |_| !shown.borrow().is_empty());

    assert_toast_text(&shown, "Could not open the group");
    assert!(!dialog_open(&mut visual));
    assert!(dialog(&view, &visual).is_none());
}

#[gpui::test]
async fn a_cast_members_row_is_its_one_edit_control_and_enter_and_f2_open_it_too(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, [ada, bob, _]) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    activate_window(&mut visual);
    allow_library_reads(&visual);
    click(&mut visual, CHARACTER_CHIP_SELECTOR);
    for member in [&ada, &bob] {
        let action = leak(character_edit_selector(member.uuid()));
        assert!(rendered(&mut visual, action).is_none(), "{action}");
    }
    press(&mut visual, "escape");

    for keys in [Some("down enter"), Some("down f2"), None] {
        click(&mut visual, CHARACTER_CHIP_SELECTOR);
        match keys {
            Some(keys) => press(&mut visual, keys),
            None => click(&mut visual, leak(cast_member_selector(ada.uuid()))),
        }
        wait_until(&mut visual, |visual| {
            rendered(visual, EDITOR_CANCEL_SELECTOR).is_some()
        });
        assert_eq!(
            editor_breadcrumb(&view, &visual).as_deref(),
            Some("Library / Characters / Ada Lovelace"),
            "{keys:?}"
        );
        click(&mut visual, EDITOR_CANCEL_SELECTOR);
    }
}

/// Opens Edit group… with Cyd added, on a database that refuses to save the group with `refusal`.
fn open_edit_group_that_refuses_saving(
    cx: &mut TestAppContext,
    refusal: &str,
) -> (Entity<AppView>, VisualTestContext) {
    let (view, mut visual, _, [_, _, cyd]) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    open_edit_group(&view, &mut visual);
    click(&mut visual, leak(edit_group_add_selector(cyd.uuid())));
    rusqlite::Connection::open(adamantine_config::data_dir().join("data.db"))
        .expect("the database opens")
        .execute_batch(&format!(
            "CREATE TRIGGER refuse_edits BEFORE UPDATE ON sessions
             BEGIN SELECT RAISE(ABORT, '{refusal}'); END"
        ))
        .expect("the trigger is created");
    (view, visual)
}

fn save_and_wait_for_the_refusal(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    click(visual, EDIT_GROUP_SAVE_SELECTOR);
    wait_until(visual, |visual| {
        dialog_value(view, visual, |dialog, _| dialog.error().is_some())
    });
    // The frame after the one that cut the reason short is the first to offer Details.
    draw_next_frame(visual);
}

#[gpui::test]
async fn a_failed_save_says_why_in_the_footer_without_shrinking_the_tab(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_edit_group_that_refuses_saving(cx, "the session refuses edits");
    let panel = bounds_of(&mut visual, EDIT_GROUP_PANEL_SELECTOR);
    let footer = bounds_of(&mut visual, EDIT_GROUP_FOOTER_SELECTOR);

    save_and_wait_for_the_refusal(&view, &mut visual);

    assert_eq!(bounds_of(&mut visual, EDIT_GROUP_PANEL_SELECTOR), panel);
    assert_eq!(bounds_of(&mut visual, EDIT_GROUP_FOOTER_SELECTOR), footer);
    let error = bounds_of(&mut visual, EDIT_GROUP_ERROR_SELECTOR);
    let cancel = bounds_of(&mut visual, EDIT_GROUP_CANCEL_SELECTOR);
    assert!(footer.contains(&error.origin), "{error:?} {footer:?}");
    assert!(error.bottom() <= footer.bottom(), "{error:?} {footer:?}");
    assert!(error.right() <= cancel.left(), "{error:?} {cancel:?}");
    assert_eq!(
        rendered(&mut visual, EDIT_GROUP_ERROR_DETAILS_SELECTOR),
        None,
        "a reason shown whole needs no Details"
    );
}

#[gpui::test]
async fn a_cast_changed_after_a_failed_save_drops_the_reason(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_edit_group_that_refuses_saving(cx, "the session refuses edits");
    save_and_wait_for_the_refusal(&view, &mut visual);

    click(
        &mut visual,
        leak(edit_group_remove_selector(character_id(ADA_NAME).uuid())),
    );

    assert_eq!(
        dialog_value(&view, &visual, |dialog, _| dialog.error()),
        None
    );
}

#[gpui::test]
async fn a_cut_off_failure_reason_opens_in_full_from_the_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let refusal = "the session refuses edits and says so at length. ".repeat(20);
    let (view, mut visual) = open_edit_group_that_refuses_saving(cx, &refusal);
    let footer = bounds_of(&mut visual, EDIT_GROUP_FOOTER_SELECTOR);

    save_and_wait_for_the_refusal(&view, &mut visual);

    assert_eq!(bounds_of(&mut visual, EDIT_GROUP_FOOTER_SELECTOR), footer);
    let details = bounds_of(&mut visual, EDIT_GROUP_ERROR_DETAILS_SELECTOR);
    let cancel = bounds_of(&mut visual, EDIT_GROUP_CANCEL_SELECTOR);
    assert!(footer.contains(&details.origin), "{details:?} {footer:?}");
    assert!(
        details.bottom() <= footer.bottom(),
        "{details:?} {footer:?}"
    );
    assert!(details.right() <= cancel.left(), "{details:?} {cancel:?}");

    let reached = (0..tab_stop_count(&mut visual)).any(|_| {
        press(&mut visual, "tab");
        rings_only(&mut visual, details)
    });
    assert!(reached, "Tab reaches Details, which rings for it");
    activate_focused(&mut visual);

    assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
    assert_report_text(&shown, "Edit group", &[&refusal]);
    press(&mut visual, "escape");
    assert_eq!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR), None);
    assert!(dialog(&view, &visual).is_some(), "Edit group… stays open");
}

/// The ring-coloured borders, at any strength, that the last frame painted.
fn ring_borders(visual: &mut VisualTestContext) -> Vec<Bounds<ScaledPixels>> {
    let ring = visual.update(|_, cx| Theme::global(cx).ring);
    visual.update(|window, _| {
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                let color = quad.border_color;
                color.a > 0. && (color.h, color.s, color.l) == (ring.h, ring.s, ring.l)
            })
            .map(|quad| quad.bounds)
            .collect()
    })
}

/// How many ring borders the settled frame paints on or around `area`, as far out as a slider's
/// thumb can ring.
fn slider_rings(visual: &mut VisualTestContext, area: Bounds<Pixels>) -> usize {
    // The thumb's ring springs in and out over several frames.
    for _ in 0..RING_SETTLING_FRAMES {
        visual.executor().advance_clock(FRAME);
        draw_next_frame(visual);
    }
    let borders = ring_borders(visual);
    let area =
        visual.update(|window, _| area.dilate(SLIDER_RING_REACH).scale(window.scale_factor()));
    borders
        .iter()
        .filter(|border| area.intersects(border))
        .count()
}

/// Whether a ring is drawn around `control` alone, not around a neighbour that reaches near it.
fn rings_only(visual: &mut VisualTestContext, control: Bounds<Pixels>) -> bool {
    draw_again(visual);
    let borders = ring_borders(visual);
    let area = visual.update(|window, _| {
        control
            .dilate(CONTROL_RING_REACH)
            .scale(window.scale_factor())
    });
    borders
        .iter()
        .any(|border| area.contains(&border.origin) && area.contains(&border.bottom_right()))
}

#[gpui::test]
async fn a_talkativeness_slider_rings_for_the_keyboard_and_not_after_a_pointer_drag(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _, _) =
        open_group_and_cyd(cx, "http://127.0.0.1:9/v1", GroupSetup::default());
    open_edit_group(&view, &mut visual);
    click(&mut visual, EDIT_GROUP_SETTINGS_TAB_SELECTOR);
    let slider = bounds_of(&mut visual, leak(talkativeness_slider_selector(0)));
    let start = point(slider.left() + slider.size.width * 0.25, slider.center().y);
    let end = point(slider.left() + slider.size.width * 0.75, slider.center().y);
    let talkativeness = |visual: &VisualTestContext| dialog_choices(&view, visual).3;
    let before = talkativeness(&visual);

    visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
    visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    // The pointer leaves, which ends the ring the toolkit draws under a resting pointer.
    visual.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());

    assert_ne!(talkativeness(&visual), before, "the drag moved the slider");
    assert_eq!(slider_rings(&mut visual, slider), 0);

    let dragged = talkativeness(&visual);
    let ringed = (0..tab_stop_count(&mut visual)).any(|_| {
        press(&mut visual, "tab");
        slider_rings(&mut visual, slider) > 0
    });
    assert!(ringed, "Tab reaches the slider, which rings for it");
    press(&mut visual, "left");
    assert_ne!(talkativeness(&visual), dragged, "the arrows move it");
}
