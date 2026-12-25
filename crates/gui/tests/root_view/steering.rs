//! Steering a group's turns: `@Name` forced turns, `/next`, and the "Who speaks next?" banner.

use adamantine_core::config::{Config, GroupChatConfig};
use adamantine_core::group_chat::ChatMode;
use adamantine_core::session::Role;
use adamantine_gui::app_view::AppView;
use adamantine_gui::chat_view::{
    COMMAND_NOTE_SELECTOR, COMPOSER_CARD_SELECTOR, DRAWER_SELECTOR, MESSAGE_LIST_SELECTOR,
    NEXT_ROUND_SELECTOR, SpeakerChoices, WHO_SPEAKS_NEXT_STATUS_SELECTOR, drawer_row_selector,
    header_portrait_selector, speaker_choice_selector,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::*;

const CAST_HEADING: &str = "Ask for a reply from";

fn mentions_listed(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    listed_under(view, visual, CAST_HEADING)
}

fn listed_under(view: &Entity<AppView>, visual: &VisualTestContext, heading: &str) -> Vec<String> {
    drawer_rows(view, visual, heading)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

fn mention_chip(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    chat_value(view, visual, |chat, cx| chat.composer_mention(cx))
}

fn who_speaks_next_announcement(
    view: &Entity<AppView>,
    visual: &VisualTestContext,
) -> Option<&'static str> {
    chat_value(view, visual, |chat, _| chat.who_speaks_next_announcement())
}

fn who_speaks_next(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<SpeakerChoices> {
    chat_value(view, visual, |chat, _| chat.who_speaks_next())
}

fn choices(members: &[&str], next: bool) -> Option<SpeakerChoices> {
    Some(SpeakerChoices {
        members: members.iter().map(|name| (*name).to_owned()).collect(),
        next,
    })
}

fn directed() -> GroupSetup {
    GroupSetup {
        mode: ChatMode::Directed,
        ..GroupSetup::default()
    }
}

/// Lets every reply of `replies` end as it is asked for, until the chat is idle.
fn release_until_idle(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    replies: &ScriptedReplies,
) {
    wait_until(visual, |visual| {
        replies.release();
        !is_generating(view, visual)
    });
    settle_stored_work(visual);
}

#[gpui::test]
async fn in_directed_mode_the_banner_asks_who_speaks_and_a_member_button_forces_one_reply(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Bob here."]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        directed(),
        &[],
        None,
    );

    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(replies.requests(), 0, "Directed never picks a speaker");
    assert_eq!(who_speaks_next(&view, &visual), choices(&[ADA, BOB], false));
    assert!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, NEXT_ROUND_SELECTOR), None);

    click(&mut visual, leak(speaker_choice_selector(1)));
    assert_eq!(who_speaks_next(&view, &visual), None, "sending hides it");
    release_until_idle(&view, &mut visual, &replies);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hello both".to_owned()),
            (Role::Assistant, "Bob here.".to_owned()),
        ]
    );
    assert_eq!(stored_speakers(&id), [Some(BOB.to_owned())]);
    assert_eq!(
        who_speaks_next(&view, &visual),
        None,
        "a forced reply is an answer"
    );
}

#[gpui::test]
async fn while_disconnected_the_banner_stays_but_its_member_buttons_are_disabled(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Never asked"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        directed(),
        &[],
        None,
    );
    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);

    let chat = view.read_with(&visual, |view, _| view.chat().clone());
    visual.update(|_, cx| {
        chat.update(cx, |chat, cx| chat.disconnect("Offline".to_owned(), cx));
    });
    visual.run_until_parked();
    click(&mut visual, leak(speaker_choice_selector(0)));

    assert!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR).is_some());
    assert_eq!(who_speaks_next(&view, &visual), choices(&[ADA, BOB], false));
    assert_eq!(
        chat_note(&view, &visual),
        None,
        "a disabled button does nothing"
    );
    assert!(!is_generating(&view, &visual));
    assert_eq!(replies.requests(), 0);
}

#[gpui::test]
async fn a_round_in_which_everyone_spoke_shows_no_banner_and_next_runs_a_new_round(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["A1", "B1", "A2", "B2"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        GroupSetup::default(),
        &[],
        None,
    );
    send(&mut visual, "Hello both");
    release_until_idle(&view, &mut visual, &replies);
    assert_eq!(stored_speakers(&id).len(), 2, "both members replied");
    assert_eq!(who_speaks_next(&view, &visual), None);

    submit(&mut visual, "/next");
    release_until_idle(&view, &mut visual, &replies);

    let mut spoke = stored_speakers(&id);
    spoke.sort_unstable();
    let (ada, bob) = (Some(ADA.to_owned()), Some(BOB.to_owned()));
    assert_eq!(spoke, [ada.clone(), ada, bob.clone(), bob]);
    assert_eq!(stored_messages(&id).len(), 5, "Next posts nothing");
    assert_eq!(who_speaks_next(&view, &visual), None);
}

#[gpui::test]
async fn with_everyone_muted_in_action_value_mode_the_banner_offers_no_next(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Never asked"]);
    let _data_dir = isolated_data_dir();
    let everyone_muted = GroupSetup {
        members: [(0.0, f32::INFINITY), (0.0, f32::INFINITY)],
        ..GroupSetup::default()
    };
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        everyone_muted,
        &[],
        None,
    );
    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(replies.requests(), 0);
    assert_eq!(stored_messages(&id).len(), 1);
    assert_eq!(who_speaks_next(&view, &visual), choices(&[ADA, BOB], false));
    assert!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, NEXT_ROUND_SELECTOR), None);
}

#[gpui::test]
async fn the_banner_stands_under_the_last_message_and_typing_moves_nothing(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &[]);
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        directed(),
        &[(Role::User, None, "Hi"); 20],
        None,
    );
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);

    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);

    let banner = bounds_of(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR);
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    let sent = bounds_of(&mut visual, leak(header_portrait_selector(20)));
    assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
    assert_eq!(banner.bottom(), card.top(), "it stands on the composer");
    assert!(sent.bottom() <= banner.top(), "{sent:?} {banner:?}");

    type_into_focus(&mut visual, "Never mind");
    assert_eq!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR), None);
    assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
    assert_eq!(
        bounds_of(&mut visual, leak(header_portrait_selector(20))),
        sent
    );
}

#[gpui::test]
async fn an_open_drawer_takes_the_banners_place_and_typing_a_message_hides_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &[]);
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        directed(),
        &[],
        None,
    );
    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);

    type_message(&mut visual, "@");

    assert_eq!(mentions_listed(&view, &visual), [ADA, BOB]);
    let drawer = bounds_of(&mut visual, DRAWER_SELECTOR);
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    assert!(drawer.bottom() <= card.top(), "{drawer:?} {card:?}");
    assert_eq!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR), None);
    assert!(who_speaks_next(&view, &visual).is_some(), "only set aside");

    press(&mut visual, "backspace");
    assert!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR).is_some());
    type_into_focus(&mut visual, "/");
    assert!(drawer_open(&view, &visual));
    assert_eq!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR), None);
    assert!(who_speaks_next(&view, &visual).is_some());

    press(&mut visual, "backspace");
    type_into_focus(&mut visual, "Never mind");
    assert_eq!(who_speaks_next(&view, &visual), None);
    assert_eq!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR), None);
}

#[gpui::test]
async fn a_chain_ended_by_the_turn_cap_shows_no_banner(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["A1"]);
    let _data_dir = isolated_data_dir();
    let config = Config {
        group_chat: GroupChatConfig {
            max_consecutive_turns: 1,
            ..GroupChatConfig::default()
        },
        ..Config::default()
    };
    let (view, mut visual, id) = open_group_with(
        cx,
        config,
        &replies.api_url,
        GroupSetup::default(),
        &[],
        None,
    );

    send(&mut visual, "Hello both");
    release_until_idle(&view, &mut visual, &replies);

    assert_eq!(stored_speakers(&id), [Some(ADA.to_owned())]);
    assert_eq!(who_speaks_next(&view, &visual), None);
}

#[gpui::test]
async fn a_mention_with_text_posts_it_under_the_plain_name_and_that_muted_member_replies_once(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Bob here.", "Never asked"]);
    let _data_dir = isolated_data_dir();
    let muted_bob = GroupSetup {
        members: [(1.0, 0.0), (0.0, 0.5)],
        ..GroupSetup::default()
    };
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        muted_bob,
        &[],
        None,
    );

    type_message(&mut visual, "@b");
    assert_eq!(mentions_listed(&view, &visual), [BOB]);
    assert!(rendered(&mut visual, leak(drawer_row_selector(BOB))).is_some());
    press_enter(&mut visual);
    visual.run_until_parked();

    assert_eq!(mention_chip(&view, &visual).as_deref(), Some(BOB));
    assert_eq!(composer_text(&view, &visual), "Bob Builder ");
    assert!(mentions_listed(&view, &visual).is_empty());

    type_into_focus(&mut visual, "hi @A");
    assert!(
        mentions_listed(&view, &visual).is_empty(),
        "a later @ is plain text"
    );
    press_enter(&mut visual);
    release_until_idle(&view, &mut visual, &replies);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Bob Builder hi @A".to_owned()),
            (Role::Assistant, "Bob here.".to_owned()),
        ]
    );
    assert_eq!(stored_speakers(&id), [Some(BOB.to_owned())]);
    assert_eq!(replies.requests(), 1, "no chain follows");
    assert_eq!(stored_action_values(&id), [0.0, 0.5]);
    assert_eq!(mention_chip(&view, &visual), None);
}

#[gpui::test]
async fn a_mention_alone_has_that_member_reply_and_posts_nothing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["Ada again."]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        directed(),
        &[(Role::User, None, "Hi")],
        None,
    );

    type_message(&mut visual, "@");
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(mention_chip(&view, &visual).as_deref(), Some(ADA));
    press_enter(&mut visual);
    release_until_idle(&view, &mut visual, &replies);

    assert_eq!(
        stored_messages(&id),
        [
            (Role::User, "Hi".to_owned()),
            (Role::Assistant, "Ada again.".to_owned()),
        ]
    );
    assert_eq!(stored_speakers(&id), [Some(ADA.to_owned())]);
    assert_eq!(composer_text(&view, &visual), "");
}

#[gpui::test]
async fn in_a_one_character_chat_choosing_the_mention_inserts_the_plain_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_chosen_roles(&[], Some(ADA), None);
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);

    type_message(&mut visual, "Hi @");
    assert_eq!(listed_under(&view, &visual, "Characters"), [ADA]);
    assert!(rendered(&mut visual, DRAWER_SELECTOR).is_some());
    press_enter(&mut visual);
    visual.run_until_parked();

    assert_eq!(composer_text(&view, &visual), "Hi Ada Lovelace ");
    assert_eq!(mention_chip(&view, &visual), None);
    assert!(listed_under(&view, &visual, "Characters").is_empty());
}

#[gpui::test]
async fn next_is_listed_in_the_command_drawer_of_a_group(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        "http://127.0.0.1:9/v1",
        GroupSetup::default(),
        &[],
        None,
    );

    type_message(&mut visual, "/");

    assert!(drawer_commands(&view, &visual).contains(&"/next"));
}

#[gpui::test]
async fn next_is_not_listed_in_the_command_drawer_of_a_directed_group(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        "http://127.0.0.1:9/v1",
        directed(),
        &[],
        None,
    );

    type_message(&mut visual, "/");

    assert!(!drawer_commands(&view, &visual).is_empty());
    assert!(!drawer_commands(&view, &visual).contains(&"/next"));
}

#[gpui::test]
async fn next_is_not_listed_in_the_command_drawer_of_a_one_character_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    type_message(&mut visual, "/");

    assert!(!drawer_commands(&view, &visual).is_empty());
    assert!(!drawer_commands(&view, &visual).contains(&"/next"));
}

#[gpui::test]
async fn a_note_floats_over_the_messages_without_moving_them(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &[(Role::User, "Hi")]);
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);

    press_enter(&mut visual);

    let note = bounds_of(&mut visual, COMMAND_NOTE_SELECTOR);
    let card = bounds_of(&mut visual, COMPOSER_CARD_SELECTOR);
    assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
    assert!(note.bottom() <= card.top(), "{note:?} {card:?}");
    assert!(note.top() < list.bottom(), "it lies over the messages");

    type_message(&mut visual, "x");
    assert_eq!(rendered(&mut visual, COMMAND_NOTE_SELECTOR), None);
    assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
}

#[gpui::test]
async fn a_note_stacks_over_the_banner_without_moving_the_messages(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &[]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        directed(),
        &[],
        None,
    );
    let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);

    press_enter(&mut visual);

    assert!(chat_note(&view, &visual).is_some(), "nothing is typed");
    let note = bounds_of(&mut visual, COMMAND_NOTE_SELECTOR);
    let banner = bounds_of(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR);
    assert!(note.bottom() <= banner.top(), "{note:?} {banner:?}");
    assert_eq!(bounds_of(&mut visual, MESSAGE_LIST_SELECTOR), list);
}

#[gpui::test]
async fn a_name_that_takes_the_focus_is_scrolled_into_view(cx: &mut TestAppContext) {
    const OTHERS: [&str; 24] = [
        "Christopher",
        "Dorothea",
        "Emmanuelle",
        "Ferdinand",
        "Guinevere",
        "Hildegard",
        "Ignatius",
        "Josephine",
        "Katherine",
        "Leopoldina",
        "Maximilian",
        "Nathaniel",
        "Ophelia",
        "Percival",
        "Quentin",
        "Rosalind",
        "Sebastian",
        "Theodora",
        "Ursula",
        "Valentine",
        "Wilhelmina",
        "Xanthippe",
        "Yolanda",
        "Zachariah",
    ];
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &[]);
    let _data_dir = isolated_data_dir();
    let setup = GroupSetup {
        others: &OTHERS,
        ..directed()
    };
    let (view, mut visual, _) =
        open_group_with(cx, Config::default(), &replies.api_url, setup, &[], None);
    resize(&mut visual, NARROWEST);
    send(&mut visual, "Hello all");
    wait_for_idle_chat(&view, &mut visual);
    draw_again(&mut visual);
    let last = leak(speaker_choice_selector(OTHERS.len() + 1));
    let question = bounds_of(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR);
    let hidden = bounds_of(&mut visual, last);
    assert!(hidden.top() >= question.bottom(), "{hidden:?} {question:?}");

    visual.simulate_keystrokes("shift-tab");
    draw_again(&mut visual);

    let shown = bounds_of(&mut visual, last);
    assert!(
        shown.top() >= question.top() && shown.bottom() <= question.bottom(),
        "{shown:?} {question:?}"
    );
}

#[gpui::test]
async fn a_name_longer_than_the_banner_stays_inside_it(cx: &mut TestAppContext) {
    const LONG_NAME: &str =
        "Bartholomew Ansel-Whittington the Younger, Keeper of the Lighthouse at Farthest Reach";
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &[]);
    let _data_dir = isolated_data_dir();
    let setup = GroupSetup {
        others: &[LONG_NAME],
        ..directed()
    };
    let (view, mut visual, _) =
        open_group_with(cx, Config::default(), &replies.api_url, setup, &[], None);
    resize(&mut visual, NARROWEST);
    send(&mut visual, "Hello all");
    wait_for_idle_chat(&view, &mut visual);
    draw_again(&mut visual);

    let banner = bounds_of(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR);
    let button = bounds_of(&mut visual, leak(speaker_choice_selector(2)));
    assert!(
        button.left() >= banner.left() && button.right() <= banner.right(),
        "{button:?} {banner:?}"
    );
}

#[gpui::test]
async fn next_in_a_group_reruns_the_chain_from_the_head(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &["A1", "B1"]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        GroupSetup::default(),
        &[(Role::User, None, "Hi")],
        None,
    );

    submit(&mut visual, "/next");
    release_until_idle(&view, &mut visual, &replies);

    assert_eq!(
        stored_speakers(&id),
        [Some(ADA.to_owned()), Some(BOB.to_owned())]
    );
    assert_eq!(stored_messages(&id).len(), 3, "nothing is posted");
}

#[gpui::test]
async fn the_mention_drawer_announces_each_row_and_which_one_enter_takes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        "http://127.0.0.1:9/v1",
        GroupSetup::default(),
        &[],
        None,
    );

    type_message(&mut visual, "@");

    let options = |selected_ada: bool| {
        vec![
            (ADA.to_owned(), selected_ada),
            (BOB.to_owned(), !selected_ada),
        ]
    };
    assert_eq!(drawer_options(&view, &visual), options(true));
    press(&mut visual, "down");
    assert_eq!(drawer_options(&view, &visual), options(false));
}

#[gpui::test]
async fn the_one_characters_mention_row_announces_that_it_inserts_the_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_chosen_roles(&[], Some(ADA), None);
    let (view, mut visual) = open_chatting(cx, "http://127.0.0.1:9/v1", startup);

    type_message(&mut visual, "@");

    assert_eq!(
        drawer_options(&view, &visual),
        [("Ada Lovelace".to_owned(), true)]
    );
}

#[gpui::test]
async fn the_who_speaks_next_banner_is_announced_while_it_shows(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &[]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        directed(),
        &[],
        None,
    );
    assert_eq!(who_speaks_next_announcement(&view, &visual), None);

    send(&mut visual, "Hello both");
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(
        who_speaks_next_announcement(&view, &visual),
        Some("Who speaks next?")
    );
    assert!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR).is_some());
    type_into_focus(&mut visual, "Never mind");
    assert_eq!(who_speaks_next_announcement(&view, &visual), None);
    assert_eq!(rendered(&mut visual, WHO_SPEAKS_NEXT_STATUS_SELECTOR), None);
}

#[gpui::test]
async fn up_and_down_wrap_through_the_mention_drawer_escape_closes_it_and_a_click_chooses_a_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        "http://127.0.0.1:9/v1",
        GroupSetup::default(),
        &[],
        None,
    );
    let selected = |view: &Entity<AppView>, visual: &VisualTestContext| {
        drawer_options(view, visual)
            .into_iter()
            .position(|(_, selected)| selected)
    };

    type_message(&mut visual, "@");
    press(&mut visual, "up");
    assert_eq!(selected(&view, &visual), Some(1), "Up from the first wraps");
    press(&mut visual, "down");
    assert_eq!(
        selected(&view, &visual),
        Some(0),
        "Down from the last wraps"
    );

    press(&mut visual, "escape");
    assert!(mentions_listed(&view, &visual).is_empty());
    assert_eq!(rendered(&mut visual, DRAWER_SELECTOR), None);
    assert_eq!(composer_text(&view, &visual), "@");
    assert_eq!(mention_chip(&view, &visual), None);

    type_into_focus(&mut visual, "B");
    assert_eq!(mentions_listed(&view, &visual), [BOB]);
    click(&mut visual, leak(drawer_row_selector(BOB)));
    visual.run_until_parked();

    assert_eq!(mention_chip(&view, &visual).as_deref(), Some(BOB));
    assert_eq!(composer_text(&view, &visual), "Bob Builder ");
    assert!(mentions_listed(&view, &visual).is_empty());
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn a_refused_forced_send_comes_back_with_its_mention_chip(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let replies = ScriptedReplies::start(&runtime, &[]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        GroupSetup::default(),
        &[],
        None,
    );
    type_message(&mut visual, "@b");
    press_enter(&mut visual);
    visual.run_until_parked();
    type_into_focus(&mut visual, "hi");
    std::fs::write(adamantine_config::config_path(), "tls_skip_verify = nope\n")
        .expect("config.toml is writable");

    press_enter(&mut visual);
    wait_until(&mut visual, |visual| chat_error(&view, visual).is_some());

    assert_eq!(mention_chip(&view, &visual).as_deref(), Some(BOB));
    assert_eq!(composer_text(&view, &visual), "Bob Builder hi");
    assert_eq!(stored_messages(&id), Vec::new());
    assert_eq!(replies.requests(), 0);
}

/// A backend whose tokenizer counts 100 tokens in a prompt that ends as Bob's turn does and 1 in
/// any other.
fn backend_counting_bobs_turns(runtime: &Runtime) -> MockServer {
    let server = start_mock_backend(runtime);
    runtime.block_on(
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(|request: &wiremock::Request| {
                let body: serde_json::Value = request.body_json().expect("the request is JSON");
                let prompt = body["content"].as_str().expect("the request has content");
                let tokens = if prompt.trim_end().ends_with(&format!("{BOB}:")) {
                    100
                } else {
                    1
                };
                ResponseTemplate::new(200).set_body_json(json!({ "tokens": vec![0; tokens] }))
            })
            .with_priority(1)
            .mount(&server),
    );
    server
}

#[gpui::test]
async fn a_draft_that_names_a_member_is_counted_as_that_members_turn(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = backend_counting_bobs_turns(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &mock_backend_url(&server),
        GroupSetup::default(),
        &[(Role::User, None, "Hi")],
        None,
    );
    wait_for_strip(&view, &mut visual, |strip| strip_count(strip) == Some(1));

    type_message(&mut visual, "@b");
    press_enter(&mut visual);
    wait_for_strip(&view, &mut visual, |strip| strip_count(strip) == Some(100));

    type_into_focus(&mut visual, "hello");
    visual.run_until_parked();
    wait_for_strip(&view, &mut visual, |strip| strip_count(strip) == Some(100));
}
