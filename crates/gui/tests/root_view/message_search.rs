//! Message search in the sidebar: the hint, the Messages group under Sessions, the keyboard
//! cursor through both groups, and jumping to a hit.

use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::sessions_store;
use adamantine_core::character::CharacterId;
use adamantine_core::config::Config;
use adamantine_core::group_chat::CharacterAttachment;
use adamantine_core::regex_rules::Target as RuleTarget;
use adamantine_core::session::{Message, Role, Session, generate_session_id};
use adamantine_gui::app_view::{AppView, FEEDBACK_DETAILS_SELECTOR, FEEDBACK_REPORT_SELECTOR};
use adamantine_gui::chat_view::{
    MESSAGE_LIST_SELECTOR, RETRY_SELECTOR, SEND_SELECTOR, STOP_SELECTOR, message_selector,
    reasoning_toggle_selector, retry_row_selector,
};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::launch::{self, Startup, Target};
use adamantine_gui::settings_modal::Section;
use adamantine_gui::sidebar::message_hits::{
    HitRow, SnippetLine, hit_line_selector, snippet_colours,
};
use adamantine_gui::sidebar::{
    CHATS_HEADING_SELECTOR, MESSAGES_HEADING_SELECTOR, MESSAGES_NOTE_SELECTOR, NO_MATCHES_SELECTOR,
    SEARCH_EXAMPLES, SEARCH_FIELD_SELECTOR, SEARCH_TOOLTIP_SELECTOR, SIDEBAR_ERROR_SELECTOR,
    UNOPENED_HIT_SELECTOR, hit_row_selector, row_selector,
};
use adamantine_storage::db::Database;
use gpui::{
    Background, Entity, Modifiers, ScaledPixels, TestAppContext, TextRun, VisualTestContext, point,
    px, size,
};
use gpui_component::{ActiveTheme as _, WindowExt as _};
use tokio::runtime::Runtime;
use wiremock::ResponseTemplate;

use crate::fake_servers::*;
use crate::support::*;

/// How long the sidebar waits after the last keystroke before it searches the messages.
const SEARCH_DELAY: Duration = Duration::from_millis(150);

const HINT: &str = "Type 3 or more characters to search messages";

/// A plaintext start-up whose database holds one session per entry of `seeds`, oldest first, as
/// `(name, messages)` with the messages one branch in the order given. Returns the ids in the
/// same order.
fn seeded(seeds: &[(&str, &[(Role, &str)])]) -> (Startup, Vec<String>) {
    let sessions = seeds
        .iter()
        .map(|(name, messages)| {
            let mut session = Session::default();
            let mut parent = None;
            for (role, text) in *messages {
                parent = Some(
                    session
                        .tree
                        .push(parent, Message::new(*role, (*text).to_owned())),
                );
            }
            (*name, session)
        })
        .collect::<Vec<_>>();
    seeded_sessions(sessions)
}

/// [`seeded`] for sessions built by the caller.
pub(crate) fn seeded_sessions(sessions: Vec<(&str, Session)>) -> (Startup, Vec<String>) {
    seeded_with(|_| sessions)
}

/// [`seeded`] for sessions `build` makes from the new database, which it may store cards and
/// personas in first.
fn seeded_with<'a>(
    build: impl FnOnce(&Database) -> Vec<(&'a str, Session)>,
) -> (Startup, Vec<String>) {
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    let sessions = build(&db);
    let ids = sessions
        .into_iter()
        .map(|(name, session)| {
            let id = generate_session_id();
            db.insert_session(&id, &session, None)
                .expect("session is stored");
            sessions_store::rename_session(&db, &id, name).expect("session is renamed");
            id
        })
        .collect();
    drop(db);
    (launch::acquire(&Target::explicit(&dir)), ids)
}

/// Types `query` into the emptied search field and lets the message search run.
fn search(visual: &mut VisualTestContext, query: &str) {
    click(visual, SEARCH_FIELD_SELECTOR);
    keys(visual, "ctrl-a backspace");
    visual.simulate_input(query);
    visual.run_until_parked();
    visual.executor().advance_clock(SEARCH_DELAY);
    settle_stored_work(visual);
}

fn messages_heading(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar().read(cx).messages_heading()
    })
}

fn messages_note(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, cx| view.sidebar().read(cx).messages_note())
}

fn chats_heading(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, cx| view.sidebar().read(cx).chats_heading())
}

const HARBOUR: [(Role, &str); 2] = [
    (Role::User, "Where is the lighthouse keeper?"),
    (Role::Assistant, "The lighthouse stands on the cliff."),
];

#[gpui::test]
async fn below_three_characters_only_the_hint_shows_and_from_three_the_messages_group_lists_hits(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[
        ("Harbour", &HARBOUR),
        ("Castle", &[(Role::User, "Nothing to see")]),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    search(&mut visual, " li ");

    assert_eq!(messages_note(&view, &visual).as_deref(), Some(HINT));
    assert!(!no_matches(&view, &visual), "no message was searched");
    assert_eq!(messages_heading(&view, &visual), None);
    assert_eq!(rendered(&mut visual, MESSAGES_HEADING_SELECTOR), None);

    search(&mut visual, "lighthouse");

    assert_eq!(messages_note(&view, &visual), None);
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (2)")
    );
    assert_eq!(
        chats_heading(&view, &visual),
        None,
        "no session is named so"
    );
    assert_eq!(rendered(&mut visual, leak(row_selector(&ids[0]))), None);
    let heading = bounds_of(&mut visual, MESSAGES_HEADING_SELECTOR);
    let first = bounds_of(&mut visual, leak(hit_row_selector(0)));
    let second = bounds_of(&mut visual, leak(hit_row_selector(1)));
    assert!(heading.bottom() <= first.top());
    assert!(first.bottom() <= second.top());

    search(&mut visual, "castle");

    assert_eq!(
        chats_heading(&view, &visual).as_deref(),
        Some("Sessions (1)")
    );
    assert_eq!(
        messages_heading(&view, &visual),
        None,
        "an empty group is left out"
    );
    assert!(rendered(&mut visual, CHATS_HEADING_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, MESSAGES_HEADING_SELECTOR), None);
}

fn hit_row(view: &Entity<AppView>, visual: &VisualTestContext, index: usize) -> HitRow {
    view.read_with(visual, |view, cx| view.sidebar().read(cx).hit_row(index))
        .unwrap_or_else(|| panic!("hit row {index} is shown"))
}

/// The parts of `line` set in bold.
fn bold_parts(line: &SnippetLine) -> Vec<&str> {
    line.bold
        .iter()
        .map(|range| &line.text[range.clone()])
        .collect()
}

#[gpui::test]
async fn a_hit_row_shows_its_session_age_and_one_plain_line_with_the_match_in_bold(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded(&[(
        "Coast",
        &[(
            Role::User,
            "Line one\n\u{1b}[31m and *the* beacon glows\u{7}\r\nover the bay",
        )],
    )]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    search(&mut visual, "beacon");

    let row = hit_row(&view, &visual, 0);
    assert_eq!(row.session, "Coast");
    assert_eq!(row.age, "now");
    assert_eq!(row.author, "You");
    assert_eq!(
        row.snippet.text,
        "Line one [31m and *the* beacon glows over the bay"
    );
    assert_eq!(bold_parts(&row.snippet), ["beacon"]);
    assert!(rendered(&mut visual, leak(hit_row_selector(0))).is_some());
}

#[gpui::test]
async fn a_hits_line_goes_on_after_the_found_word_where_the_message_does(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let message = "every evening the keeper walks along the shore, counts the boats and then \
                   lights the beacon before the fog comes";
    let (startup, _) = seeded(&[("Coast", &[(Role::User, message)])]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    search(&mut visual, "beacon");

    let row = hit_row(&view, &visual, 0);
    assert_eq!(row.snippet.text, message);
    assert_eq!(bold_parts(&row.snippet), ["beacon"]);
    assert!(row.label.contains("beacon"), "{}", row.label);
}

/// Every hit row shown, best first.
fn hit_rows(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<HitRow> {
    view.read_with(visual, |view, cx| {
        let sidebar = view.sidebar().read(cx);
        (0..).map_while(|index| sidebar.hit_row(index)).collect()
    })
}

/// The author and snippet of every hit row, sorted.
fn sorted_lines(rows: &[HitRow]) -> Vec<String> {
    let mut lines: Vec<_> = rows
        .iter()
        .map(|row| format!("{}: {}", row.author, row.snippet.text))
        .collect();
    lines.sort_unstable();
    lines
}

/// The session's messages, one branch in the order given, each reply by the card it names.
fn session_with(base: Session, messages: &[(Role, Option<&CharacterId>, &str)]) -> Session {
    let mut session = base;
    let mut parent = None;
    for (role, speaker, text) in messages {
        let message = Message {
            speaker: speaker.cloned(),
            ..Message::new(*role, (*text).to_owned())
        };
        parent = Some(session.tree.push(parent, message));
    }
    session
}

#[gpui::test]
async fn each_hit_starts_with_its_author_as_the_message_header_names_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_with(|db| {
        let ada = import_card(db, ADA_CARD);
        let charles = import_persona(db, "Charles", "An inventor of engines.");
        let solo = Session {
            characters: vec![CharacterAttachment::new(ada)],
            persona: Some(charles),
            ..Session::default()
        };
        let messages = [
            (Role::System, None, "The beacon rules apply."),
            (Role::User, None, "Is the beacon lit?"),
            (Role::Assistant, None, "The beacon burns bright."),
            (Role::Summary, None, "They spoke of the beacon."),
        ];
        vec![
            ("Coast", session_with(solo, &messages)),
            ("Nobody", session_with(Session::default(), &messages[1..3])),
        ]
    });
    let (view, mut visual) = open_visual_app_with(cx, startup);

    search(&mut visual, "beacon");

    assert_eq!(
        sorted_lines(&hit_rows(&view, &visual)),
        [
            "Ada Lovelace: The beacon burns bright.",
            "Assistant: The beacon burns bright.",
            "Charles: Is the beacon lit?",
            "Summary: They spoke of the beacon.",
            "System: The beacon rules apply.",
            "You: Is the beacon lit?",
        ]
    );
}

/// How much of the found word in hit row `index` is to be seen, by the background it is drawn
/// on, which is rounded to whole device pixels.
fn match_width(visual: &mut VisualTestContext, index: usize) -> ScaledPixels {
    draw_again(visual);
    let line = bounds_of(visual, leak(hit_line_selector(index)));
    visual.update(|window, cx| {
        let matched = Background::from(snippet_colours(cx).matched_background);
        let line = line.scale(window.scale_factor());
        let drawn = window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.background == matched && line.intersects(&quad.bounds));
        drawn.map_or_else(ScaledPixels::default, |quad| {
            let seen = quad.bounds.intersect(&quad.content_mask.bounds);
            seen.intersect(&line).size.width
        })
    })
}

#[gpui::test]
async fn a_found_word_shows_whole_behind_any_author_and_any_text_before_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_with(|db| {
        let keeper = import_persona(db, "Aurelia Vanterpool of the Northern Light", "A keeper.");
        let named = Session {
            persona: Some(keeper),
            ..Session::default()
        };
        let messages = [
            (Role::User, None, "the glowing beacon shines over the bay"),
            (
                Role::User,
                None,
                "那座古老灯塔上面 beacon shines over the bay",
            ),
            (Role::User, None, "beacon"),
        ];
        vec![
            ("Coast", session_with(named, &messages)),
            ("Harbour", session_with(Session::default(), &messages)),
        ]
    });
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "beacon");
    let rows = hit_rows(&view, &visual);
    assert_eq!(rows.len(), 6);

    for window in [(NARROWEST.0, WIDE.1), WIDE] {
        resize(&mut visual, window);
        let word = visual.update(|window, _| {
            let run = TextRun {
                len: "beacon".len(),
                font: window.text_style().font().bold(),
                ..TextRun::default()
            };
            window
                .text_system()
                .shape_line("beacon".into(), px(12.), &[run], None)
                .width
                .scale(window.scale_factor())
                .floor()
        });
        let heights: Vec<_> = (0..rows.len())
            .map(|index| {
                bounds_of(&mut visual, leak(hit_row_selector(index)))
                    .size
                    .height
            })
            .collect();
        assert!(heights.iter().all(|height| *height == heights[0]));
        for (index, row) in rows.iter().enumerate() {
            let seen = match_width(&mut visual, index);
            assert!(seen >= word, "{seen:?} of {word:?} in {window:?}: {row:?}");
        }
    }
}

#[gpui::test]
async fn a_group_hit_names_the_member_who_spoke_once_and_its_label_reads_in_full(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_with(|db| {
        let ada = import_card(db, ADA_CARD);
        let bob = import_card(db, BOB_CARD);
        let charles = import_persona(db, "Charles", "An inventor of engines.");
        let group = Session {
            characters: vec![
                CharacterAttachment::new(ada.clone()),
                CharacterAttachment::new(bob.clone()),
            ],
            persona: Some(charles),
            ..Session::default()
        };
        let messages = [
            (Role::User, None, "Who keeps the lantern?"),
            (Role::Assistant, Some(&ada), "Not me, the lantern is yours."),
            (Role::Assistant, Some(&bob), "The lantern is mine."),
        ];
        vec![("Tavern", session_with(group, &messages))]
    });
    let (view, mut visual) = open_visual_app_with(cx, startup);

    search(&mut visual, "lantern");

    let rows = hit_rows(&view, &visual);
    assert_eq!(
        sorted_lines(&rows),
        [
            format!("{ADA}: Not me, the lantern is yours."),
            format!("{BOB}: The lantern is mine."),
            "Charles: Who keeps the lantern?".to_owned(),
        ]
    );
    let bob_row = rows
        .iter()
        .find(|row| row.author == BOB)
        .expect("Bob's reply is a hit");
    assert_eq!(bold_parts(&bob_row.snippet), ["lantern"]);
    assert_eq!(
        bob_row.label,
        format!("{BOB} in Tavern, now: The lantern is mine.")
    );
}

#[gpui::test]
async fn the_messages_heading_reads_200_plus_at_the_cap(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let texts: Vec<String> = (0..201).map(|index| format!("beacon {index}")).collect();
    let messages: Vec<(Role, &str)> = texts
        .iter()
        .map(|text| (Role::User, text.as_str()))
        .collect();
    let (startup, _) = seeded(&[("Many", &messages)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    search(&mut visual, "beacon");

    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (200+)")
    );
}

fn no_matches(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, cx| {
        view.sidebar().read(cx).shows_no_matches()
    })
}

#[gpui::test]
async fn a_malformed_query_shows_its_error_inline_while_sessions_keep_filtering(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[
        ("role:wizard notes", &[(Role::User, "Spells")]),
        ("Harbour", &HARBOUR),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    search(&mut visual, "role:wizard");

    assert_eq!(
        messages_note(&view, &visual).as_deref(),
        Some("\"wizard\" is not a role: use user, assistant, system or summary")
    );
    assert!(rendered(&mut visual, MESSAGES_NOTE_SELECTOR).is_some());
    assert_eq!(messages_heading(&view, &visual), None);
    assert_eq!(
        chats_heading(&view, &visual).as_deref(),
        Some("Sessions (1)")
    );
    assert!(rendered(&mut visual, leak(row_selector(&ids[0]))).is_some());
    assert!(
        !no_matches(&view, &visual),
        "the error stands in for the group"
    );

    search(&mut visual, "m:(((");

    let note = messages_note(&view, &visual).expect("the match error shows");
    assert!(
        note.starts_with("the search after m: cannot be read: "),
        "{note}"
    );
    assert_eq!(
        toast_count(&mut visual),
        0,
        "a query error is never a toast"
    );
}

#[gpui::test]
async fn no_matches_shows_when_neither_group_has_a_result(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded(&[("Harbour", &HARBOUR)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    search(&mut visual, "zebra");

    assert!(no_matches(&view, &visual));
    assert!(rendered(&mut visual, NO_MATCHES_SELECTOR).is_some());
    assert_eq!(chats_heading(&view, &visual), None);
    assert_eq!(messages_heading(&view, &visual), None);

    search(&mut visual, "harbour");

    assert!(!no_matches(&view, &visual));
    assert_eq!(rendered(&mut visual, NO_MATCHES_SELECTOR), None);
}

#[gpui::test]
async fn each_example_in_the_search_tooltip_finds_what_it_names_and_nothing_else(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let hit = |marker: &str| {
        (
            Role::User,
            format!("{marker} redact the exact phrase"),
            "2026-01-10",
        )
    };
    let (kept, grace) = (hit("kept"), hit("otherSession"));
    // Each differs from "kept" in what one example asks for.
    let ada = [
        kept,
        (Role::Assistant, hit("otherRole").1, "2026-01-10"),
        (Role::User, hit("tooLate").1, "2026-03-01"),
        (Role::User, hit("tooEarly").1, "2025-12-01"),
        (
            Role::User,
            "otherWords redact the phrase, exact".to_owned(),
            "2026-01-10",
        ),
    ];
    let session = |messages: &[(Role, String, &str)]| {
        let mut session = Session::default();
        let mut parent = None;
        for (role, text, day) in messages {
            let mut message = Message::new(*role, text.clone());
            message.timestamp = format!("{day}T12:00:00Z");
            parent = Some(session.tree.push(parent, message));
        }
        session
    };
    let (startup, _) = seeded_sessions(vec![("Ada", session(&ada)), ("Grace", session(&[grace]))]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(rendered(&mut visual, SEARCH_TOOLTIP_SELECTOR), None);

    hover(&mut visual, SEARCH_FIELD_SELECTOR);
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();

    assert!(rendered(&mut visual, SEARCH_TOOLTIP_SELECTOR).is_some());
    let markers = [
        "otherRole",
        "tooLate",
        "tooEarly",
        "otherSession",
        "otherWords",
    ];
    for (example, dropped) in SEARCH_EXAMPLES.into_iter().zip(markers) {
        search(&mut visual, example);
        let found: Vec<_> = hit_rows(&view, &visual)
            .into_iter()
            .map(|row| row.label)
            .collect();
        for marker in markers.into_iter().chain(["kept"]) {
            assert_eq!(
                found.iter().any(|line| line.contains(marker)),
                marker != dropped,
                "{example}: {marker} in {found:?}"
            );
        }
    }
}

/// Linux has no menu of its own for text fields, so the toolkit draws one.
#[cfg(target_os = "linux")]
#[gpui::test]
async fn the_help_of_the_search_field_stays_away_while_a_menu_is_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded(&[("Harbour", &HARBOUR)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    let field = bounds_of(&mut visual, SEARCH_FIELD_SELECTOR);
    let shown_after_a_rest = |visual: &mut VisualTestContext| {
        visual.executor().advance_clock(Duration::from_secs(1));
        visual.run_until_parked();
        rendered(visual, SEARCH_TOOLTIP_SELECTOR).is_some()
    };
    let shown_at = |visual: &mut VisualTestContext, position| {
        visual.simulate_mouse_move(position, None, Modifiers::none());
        shown_after_a_rest(visual)
    };
    let beside_the_menu = point(field.left() + px(4.), field.center().y);

    hover(&mut visual, SEARCH_FIELD_SELECTOR);
    right_click_at(&mut visual, field.center());
    assert!(!shown_after_a_rest(&mut visual));
    assert!(!shown_at(&mut visual, beside_the_menu));

    press(&mut visual, "escape");
    assert!(!shown_at(
        &mut visual,
        field.bottom_left() + point(px(0.), px(200.))
    ));
    assert!(shown_at(&mut visual, beside_the_menu));
}

fn query(view: &Entity<AppView>, visual: &VisualTestContext) -> String {
    view.read_with(visual, |view, cx| {
        view.sidebar().read(cx).query().to_owned()
    })
}

#[gpui::test]
async fn escape_in_the_field_and_the_clear_button_both_empty_the_query(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded(&[("Harbour", &HARBOUR)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    search(&mut visual, "lighthouse");
    keys(&mut visual, "escape");

    assert_eq!(query(&view, &visual), "");
    assert_eq!(messages_heading(&view, &visual), None);
    assert_eq!(messages_note(&view, &visual), None);

    search(&mut visual, "lighthouse");
    let field = bounds_of(&mut visual, SEARCH_FIELD_SELECTOR);
    visual.simulate_click(
        point(field.right() - px(16.), field.center().y),
        Modifiers::none(),
    );
    visual.run_until_parked();

    assert_eq!(query(&view, &visual), "");
    assert_eq!(messages_heading(&view, &visual), None);
}

/// Opens a sidebar listing "Lighthouse notes", whose name matches "lighthouse", above the
/// Harbour session's two hits for it.
fn open_with_both_groups(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext, Vec<String>) {
    let (startup, ids) = seeded(&[
        ("Harbour", &HARBOUR),
        ("Lighthouse notes", &[(Role::User, "Nothing to see")]),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "lighthouse");
    assert_eq!(
        chats_heading(&view, &visual).as_deref(),
        Some("Sessions (1)")
    );
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (2)")
    );
    (view, visual, ids)
}

/// The row of the open session's messages that has the keyboard focus.
fn focused_message(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Option<usize> {
    let chat = view.read_with(visual, |view, _| view.chat().clone());
    visual.update(|window, cx| {
        let chat = chat.read(cx);
        (0..chat.messages().len()).find(|&index| chat.message_focused(index, window))
    })
}

#[gpui::test]
async fn one_cursor_runs_from_the_field_through_sessions_then_messages_and_back(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_both_groups(cx);

    // Down enters the results at the session row; Up from it is back in the field, where
    // typing changes the query.
    keys(&mut visual, "down up");
    type_text(&mut visual, "s");
    assert_eq!(query(&view, &visual), "lighthouses");
    keys(&mut visual, "backspace");
    visual.executor().advance_clock(SEARCH_DELAY);
    visual.run_until_parked();

    keys(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[1].as_str()));

    // Past the last hit the cursor stays; Esc on a result goes back to the field.
    keys(&mut visual, filter_shortcut());
    keys(&mut visual, "down down down down escape down");
    activate_focused(&mut visual);
    assert_eq!(
        open_id(&view, &visual).as_deref(),
        Some(ids[1].as_str()),
        "Esc went back to the field, so Down reached the session row again"
    );

    keys(&mut visual, filter_shortcut());
    keys(&mut visual, "down down down");
    let expected = hit_row(&view, &visual, 1).label;
    keys(&mut visual, "down up");
    let first = hit_row(&view, &visual, 0).label;
    activate_focused(&mut visual);

    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
    let index = focused_message(&view, &mut visual).expect("a message has the focus");
    let shown = shown_messages(&view, &visual);
    assert!(
        first.contains(&shown[index].1),
        "{first:?} is {:?}",
        shown[index]
    );
    assert_ne!(first, expected, "Up moved back to the first hit");
}

#[gpui::test]
async fn hit_rows_draw_their_focus_ring_only_for_the_keyboard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded(&[("Harbour", &HARBOUR)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "lighthouse");

    keys(&mut visual, "down");
    assert!(ring_drawn_around(&mut visual, leak(hit_row_selector(0))));

    // The pointer moving leaves the keyboard focus on the row but hides its ring.
    let row = bounds_of(&mut visual, leak(hit_row_selector(0)));
    visual.simulate_mouse_move(row.center(), None, Modifiers::none());
    visual.run_until_parked();
    assert!(!ring_drawn_around(&mut visual, leak(hit_row_selector(0))));
    keys(&mut visual, "escape");
    assert_eq!(
        query(&view, &visual),
        "lighthouse",
        "Esc on the still focused row went back to the field, not into it"
    );
}

#[gpui::test]
async fn the_jumped_message_shows_its_ring_after_enter_and_not_after_a_click(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_branched(cx);
    search(&mut visual, "lighthouse");

    click(&mut visual, leak(hit_row_selector(0)));
    settle_stored_work(&mut visual);
    assert_eq!(focused_message(&view, &mut visual), Some(1));
    assert!(!ring_drawn_around(&mut visual, leak(message_selector(1))));

    search(&mut visual, "lighthouse");
    keys(&mut visual, "down");
    activate_focused(&mut visual);
    assert!(ring_drawn_around(&mut visual, leak(message_selector(1))));
}

/// Whether a quad in the theme's ring colour is drawn within the element at `selector`.
fn ring_drawn_around(visual: &mut VisualTestContext, selector: &'static str) -> bool {
    draw_again(visual);
    let element = bounds_of(visual, selector);
    visual.update(|window, cx| {
        let ring = cx.theme().ring;
        let element = element.scale(window.scale_factor());
        window.painted_quads().into_iter().any(|quad| {
            quad.border_color == ring
                && quad.border_widths.top > ScaledPixels(0.)
                && element.union(&quad.bounds) == element
        })
    })
}

/// A session whose question has two replies, the second about the lighthouse, with the first
/// reply's branch the one stored as shown.
fn branched_session() -> Session {
    let mut session = Session::default();
    let question = session
        .tree
        .push(None, Message::new(Role::User, "Which way?".to_owned()));
    let first = session.tree.push(
        Some(question),
        Message::new(Role::Assistant, "Go west.".to_owned()),
    );
    session.tree.push(
        Some(question),
        Message::new(Role::Assistant, "Follow the lighthouse.".to_owned()),
    );
    session.tree.switch_to(first);
    session
}

fn open_branched(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext, Vec<String>) {
    let (startup, ids) = seeded_sessions(vec![
        ("Crossroads", branched_session()),
        ("Elsewhere", Session::default()),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    click_row(&mut visual, &ids[0]);
    settle_stored_work(&mut visual);
    assert_eq!(
        texts(&shown_messages(&view, &visual)),
        ["Which way?", "Go west."]
    );
    (view, visual, ids)
}

fn texts(messages: &[(Role, String)]) -> Vec<&str> {
    messages.iter().map(|(_, text)| text.as_str()).collect()
}

#[gpui::test]
async fn enter_on_a_hit_on_another_branch_opens_it_focused_and_stores_that_branch(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_branched(cx);
    click_row(&mut visual, &ids[1]);
    settle_stored_work(&mut visual);

    search(&mut visual, "lighthouse");
    keys(&mut visual, "down");
    activate_focused(&mut visual);

    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
    assert_eq!(
        texts(&shown_messages(&view, &visual)),
        ["Which way?", "Follow the lighthouse."]
    );
    assert_eq!(focused_message(&view, &mut visual), Some(1));
    assert!(!chat_value(&view, &visual, |chat, _| chat.is_following()));

    search(&mut visual, "");
    click_row(&mut visual, &ids[1]);
    settle_stored_work(&mut visual);
    click_row(&mut visual, &ids[0]);
    settle_stored_work(&mut visual);

    assert_eq!(
        texts(&shown_messages(&view, &visual)),
        ["Which way?", "Follow the lighthouse."],
        "reopening the session shows the branch the jump stored"
    );
}

#[gpui::test]
async fn a_hit_in_a_long_chat_not_open_shows_no_other_part_of_it_first(cx: &mut TestAppContext) {
    const COUNT: usize = 61;
    let reply = "Some words of a reply that goes on for a while.\n\n".repeat(150);
    for hit in [10, COUNT - 1] {
        let _data_dir = isolated_data_dir();
        let mut long: Vec<_> = [(Role::User, "Go on"), (Role::Assistant, reply.as_str())]
            .into_iter()
            .cycle()
            .take(COUNT)
            .collect();
        long[hit].1 = "Where is the lighthouse?";
        let (startup, ids) = seeded(&[("Long", &long), ("Elsewhere", &[(Role::User, "Hello")])]);
        let (view, mut visual) = open_visual_app_with(cx, startup);
        click_row(&mut visual, &ids[1]);
        settle_stored_work(&mut visual);
        search(&mut visual, "lighthouse");
        let list = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);
        let row = leak(message_selector(hit));

        click_without_running_tasks(&mut visual, leak(hit_row_selector(0)));

        let mut tops = Vec::new();
        wait_until_ticking(&mut visual, |visual, ran| {
            let is_open = open_id(&view, visual).as_deref() == Some(ids[0].as_str());
            if is_open && !shown_messages(&view, visual).is_empty() {
                tops.push(rendered(visual, row).map(|row| row.top() - list.top()));
            }
            !ran && !tops.is_empty()
        });
        tops.dedup();
        assert_eq!(tops.len(), 1, "message {hit}: {tops:?}");
        let at_top = tops[0] == Some(px(2.));
        assert_eq!(at_top, hit != COUNT - 1, "message {hit}: {tops:?}");
    }
}

#[gpui::test]
async fn the_query_and_results_remain_after_a_jump(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_branched(cx);

    search(&mut visual, "lighthouse");
    keys(&mut visual, "down");
    activate_focused(&mut visual);

    assert_eq!(query(&view, &visual), "lighthouse");
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (1)")
    );
    assert!(rendered(&mut visual, leak(hit_row_selector(0))).is_some());
}

#[gpui::test]
async fn entering_a_hit_clears_the_sidebar_error_while_its_jump_waits_for_the_database(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_branched(cx);
    let sidebar = view.read_with(&visual, |view, _| view.sidebar().clone());
    search(&mut visual, "lighthouse");
    keys(&mut visual, "down");
    sidebar.update(&mut visual, |sidebar, cx| sidebar.fail("Not renamed", cx));
    visual.run_until_parked();
    assert!(rendered(&mut visual, SIDEBAR_ERROR_SELECTOR).is_some());
    let held = hold_write_lock();

    press_unsettled(&mut visual, "enter");

    assert_eq!(rendered(&mut visual, SIDEBAR_ERROR_SELECTOR), None);
    store_what_waits(held, &mut visual);
}

/// A reply that thought about the lighthouse and answers about the beacon.
const THOUGHTFUL: [(Role, &str); 2] = [
    (Role::User, "Why?"),
    (
        Role::Assistant,
        "<think>\nthe lighthouse keeper is asleep\n</think>\n\nThe beacon is dark.",
    ),
];

/// A start-up with the reasoning preset whose sessions are [`THOUGHTFUL`] and, opened, an empty
/// one. Returns the ids in that order.
fn open_thoughtful(cx: &mut TestAppContext) -> (Entity<AppView>, VisualTestContext, Vec<String>) {
    let (startup, ids) = seeded(&[("Thoughtful", &THOUGHTFUL), ("Elsewhere", &[])]);
    adamantine_config::save(&reasoning_config()).expect("config is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, reasoning_config(), startup);
    click_row(&mut visual, &ids[1]);
    settle_stored_work(&mut visual);
    (view, visual, ids)
}

/// Enters the first hit for `query`.
pub(crate) fn jump_to_first_hit(visual: &mut VisualTestContext, query: &str) {
    search(visual, query);
    keys(visual, "down");
    activate_focused(visual);
}

#[gpui::test]
async fn a_hit_inside_the_reasoning_opens_it_on_the_focused_message(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_thoughtful(cx);

    jump_to_first_hit(&mut visual, "lighthouse");

    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
    assert_eq!(focused_message(&view, &mut visual), Some(1));
    assert!(reasoning_open(&view, &visual, 1));
}

#[gpui::test]
async fn a_hit_in_the_reply_text_leaves_the_reasoning_collapsed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_thoughtful(cx);

    jump_to_first_hit(&mut visual, "beacon");

    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
    assert_eq!(focused_message(&view, &mut visual), Some(1));
    assert!(!reasoning_open(&view, &visual, 1));
}

#[gpui::test]
async fn a_hit_inside_reasoning_already_expanded_keeps_it_expanded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_thoughtful(cx);
    click_row(&mut visual, &ids[0]);
    settle_stored_work(&mut visual);
    click(&mut visual, leak(reasoning_toggle_selector(1)));
    assert!(reasoning_open(&view, &visual, 1));

    jump_to_first_hit(&mut visual, "lighthouse");

    assert_eq!(focused_message(&view, &mut visual), Some(1));
    assert!(reasoning_open(&view, &visual, 1));
}

#[gpui::test]
async fn under_the_not_sent_divider_a_jump_puts_that_message_not_its_neighbour_at_the_top(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let tall = "A line of a long message\n".repeat(12);
    let target = format!("{tall}The beacon is here.");
    let mut messages = vec![(Role::User, "Before"), (Role::Summary, "Earlier.")];
    messages.extend(vec![(Role::User, tall.as_str()); 6]);
    messages[3] = (Role::User, target.as_str());
    let (view, mut visual, _) = open_chat(cx, "http://127.0.0.1:9/v1", &messages);
    assert_eq!(
        chat_value(&view, &visual, |chat, _| chat.unsent_count()),
        1,
        "the divider is drawn over the first row"
    );
    let viewport = bounds_of(&mut visual, MESSAGE_LIST_SELECTOR);

    search(&mut visual, "beacon");
    keys(&mut visual, "down");
    activate_focused(&mut visual);
    draw_again(&mut visual);

    assert_eq!(focused_message(&view, &mut visual), Some(3));
    let row = bounds_of(&mut visual, leak(message_selector(3)));
    assert!(
        (row.top() - viewport.top()).abs() < px(24.),
        "the matched message is at the top of the list: row {row:?}, list {viewport:?}"
    );
}

#[gpui::test]
async fn after_esc_empties_the_query_down_stops_at_the_last_session(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_both_groups(cx);
    let listed = view.read_with(&visual, |view, cx| {
        let sessions = view.sidebar().read(cx).sessions();
        sessions
            .iter()
            .map(|session| session.id.clone())
            .collect::<Vec<_>>()
    });
    let last = listed.last().expect("two sessions are listed").clone();
    assert_eq!(last, ids[0], "the older session is listed last");

    keys(&mut visual, "escape");
    assert_eq!(query(&view, &visual), "");
    keys(&mut visual, "down down down down");
    activate_focused(&mut visual);

    assert_eq!(
        open_id(&view, &visual).as_deref(),
        Some(last.as_str()),
        "the cursor stayed on the last session row instead of a hit no longer drawn"
    );
}

/// The texts of the stored Branch path of session `id`, from its stored head.
fn stored_branch(id: &str) -> Vec<String> {
    let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens");
    let session = sessions_store::open_session(&db, id).expect("session opens");
    session
        .tree
        .current_branch_ids()
        .iter()
        .filter_map(|&node| session.tree.node(node))
        .map(|node| node.message.content.clone())
        .collect()
}

#[gpui::test]
async fn a_jump_into_the_open_session_while_it_generates_leaves_the_stored_branch(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_sessions(vec![
        ("Elsewhere", Session::default()),
        ("Crossroads", branched_session()),
    ]);
    let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[1].as_str()));
    type_message(&mut visual, "And then?");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half of an answer");

    search(&mut visual, "west");
    keys(&mut visual, "down");
    activate_focused(&mut visual);
    assert_eq!(
        focused_message(&view, &mut visual),
        Some(1),
        "a hit on the Branch shown is still focused"
    );

    search(&mut visual, "lighthouse");
    keys(&mut visual, "down");
    activate_focused(&mut visual);

    assert!(is_generating(&view, &visual));
    let before_reply = ["Which way?", "Go west.", "And then?"];
    assert_eq!(stored_branch(&ids[1]), before_reply);
    assert!(
        !texts(&shown_messages(&view, &visual)).contains(&"Follow the lighthouse."),
        "the chat keeps the Branch it generates on"
    );

    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
    search(&mut visual, "");
    click_row(&mut visual, &ids[0]);
    settle_stored_work(&mut visual);
    click_row(&mut visual, &ids[1]);
    settle_stored_work(&mut visual);

    assert_eq!(
        texts(&shown_messages(&view, &visual))[..3],
        before_reply,
        "reopening the session shows the Branch it had"
    );
}

/// [`branched_session`] after an opening exchange that stays on every Branch.
fn branched_after_an_intro() -> Session {
    let mut session = Session::default();
    let hello = session
        .tree
        .push(None, Message::new(Role::User, "Hello".to_owned()));
    let intro = session.tree.push(
        Some(hello),
        Message::new(Role::Assistant, "Welcome, traveller.".to_owned()),
    );
    let question = session.tree.push(
        Some(intro),
        Message::new(Role::User, "Which way?".to_owned()),
    );
    let first = session.tree.push(
        Some(question),
        Message::new(Role::Assistant, "Go west.".to_owned()),
    );
    session.tree.push(
        Some(question),
        Message::new(Role::Assistant, "Follow the lighthouse.".to_owned()),
    );
    session.tree.switch_to(first);
    session
}

#[gpui::test]
async fn a_jump_off_the_branch_closes_an_open_editor_unless_its_text_changed(
    cx: &mut TestAppContext,
) {
    for typed in ["", "!"] {
        let _data_dir = isolated_data_dir();
        let (startup, _) = seeded_sessions(vec![("Crossroads", branched_after_an_intro())]);
        let (view, mut visual) = open_visual_app_with(cx, startup);
        let before = shown_texts(&view, &visual);
        focus_message(&mut visual, 1);
        keys(&mut visual, "e");
        visual.simulate_input(typed);

        search(&mut visual, "lighthouse");
        keys(&mut visual, "down");
        activate_focused(&mut visual);

        let shown = shown_texts(&view, &visual);
        let editing = chat_value(&view, &visual, |chat, _| chat.is_editing());
        if typed.is_empty() {
            assert_eq!(shown[3], "Follow the lighthouse.");
            assert!(!editing);
        } else {
            assert_eq!(shown, before);
            assert!(editing);
            assert_eq!(
                unopened_hit_line(&view, &visual),
                Some("Save or cancel the edit first")
            );
        }
    }
}

#[gpui::test]
async fn a_jump_drops_the_reason_a_reply_failed_only_when_it_moves_the_branch(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    let broken_off =
        sse_line("Half a") + "data: {\"error\":{\"message\":\"Model disconnected\"}}\n\n";
    mount_completions(
        &runtime,
        &server,
        ResponseTemplate::new(200).set_body_string(broken_off),
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(
        cx,
        &mock_backend_url(&server),
        &[
            (Role::User, "Where is the lighthouse?"),
            (Role::Assistant, "Follow the coast."),
        ],
    );
    click(&mut visual, leak(retry_row_selector(1)));
    wait_for_idle_chat(&view, &mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(texts(&shown_messages(&view, &visual))[1], "Half a");
    let reason = chat_error(&view, &visual);
    assert!(reason.is_some());

    jump_to_first_hit(&mut visual, "lighthouse");

    assert_eq!(chat_error(&view, &visual), reason);
    assert!(rendered(&mut visual, RETRY_SELECTOR).is_some());

    keys(&mut visual, "down e");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing()));
    jump_to_first_hit(&mut visual, "lighthouse");

    assert!(
        chat_value(&view, &visual, |chat, _| chat.is_editing()),
        "the open edit stays with its Branch"
    );

    jump_to_first_hit(&mut visual, "coast");

    assert_eq!(
        texts(&shown_messages(&view, &visual))[1],
        "Follow the coast."
    );
    assert_eq!(chat_error(&view, &visual), None);
}

#[gpui::test]
async fn deleting_a_hits_session_removes_its_hits_without_retyping(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[
        ("Harbour", &HARBOUR),
        ("Coast", &[(Role::User, "A lighthouse on the coast")]),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "lighthouse");
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (3)")
    );

    ask_to_delete(&view, &mut visual, &ids[0]);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    settle_stored_work(&mut visual);

    assert_eq!(query(&view, &visual), "lighthouse");
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (1)")
    );
    assert_eq!(
        sorted_lines(&hit_rows(&view, &visual)),
        ["You: A lighthouse on the coast"]
    );
}

#[gpui::test]
async fn a_refresh_of_the_hits_leaves_the_keyboard_on_the_hit_row_it_was_on(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let names = ["Harbour", "Coast", "Elsewhere"];
    let (startup, ids) = seeded(&[
        (names[0], &[(Role::User, "A lighthouse in the harbour")]),
        (names[1], &[(Role::User, "A lighthouse on the coast")]),
        (names[2], &[(Role::User, "Hello")]),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "lighthouse");
    let first = hit_rows(&view, &visual)[0].session.clone();
    let first = names
        .iter()
        .position(|name| *name == first)
        .expect("a seeded session");
    other_connection()
        .delete_session(&ids[first])
        .expect("session is deleted");

    keys(&mut visual, "down");
    activate_focused(&mut visual);

    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (1)")
    );
    assert!(
        ring_drawn_around(&mut visual, leak(hit_row_selector(0))),
        "the keyboard stayed on the row the refresh left in place"
    );
}

#[gpui::test]
async fn sending_a_message_with_the_query_adds_it_to_the_group(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    mount_replies(&runtime, &server, &["Over the bay."]);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);
    search(&mut visual, "beacon");
    assert_eq!(messages_heading(&view, &visual), None);

    send_message(&view, &mut visual, "Where is the beacon?");

    assert_eq!(query(&view, &visual), "beacon");
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (1)")
    );
    assert_eq!(
        sorted_lines(&hit_rows(&view, &visual)),
        ["You: Where is the beacon?"]
    );
}

fn unopened_hit_line(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<&'static str> {
    view.read_with(visual, |view, cx| {
        view.sidebar().read(cx).unopened_hit_line()
    })
}

/// The position of the first hit row of the session named `session`.
fn hit_of(view: &Entity<AppView>, visual: &VisualTestContext, session: &str) -> usize {
    hit_rows(view, visual)
        .iter()
        .position(|row| row.session == session)
        .unwrap_or_else(|| panic!("no hit of {session}"))
}

/// Opens the stored database beside the app, as an `admc` writing at the same time would.
fn other_connection() -> Database {
    Database::open(&adamantine_config::data_dir().join("data.db"), None)
        .expect("the database opens")
}

#[gpui::test]
async fn a_hit_whose_session_is_gone_says_so_inline_and_leaves_the_open_session(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[
        ("Harbour", &HARBOUR),
        ("Coast", &[(Role::User, "A lighthouse on the coast")]),
        ("Elsewhere", &[(Role::User, "Hello")]),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[2].as_str()));
    search(&mut visual, "lighthouse");
    other_connection()
        .delete_session(&ids[0])
        .expect("session is deleted");

    let harbour = hit_of(&view, &visual, "Harbour");
    click(&mut visual, leak(hit_row_selector(harbour)));
    settle_stored_work(&mut visual);

    assert_eq!(
        unopened_hit_line(&view, &visual),
        Some("Session no longer exists")
    );
    assert!(rendered(&mut visual, UNOPENED_HIT_SELECTOR).is_some());
    assert_eq!(sidebar_error(&view, &visual), None);
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (1)"),
        "the results ran again without the session's hits"
    );
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[2].as_str()));
    assert_eq!(texts(&shown_messages(&view, &visual)), ["Hello"]);

    click(&mut visual, SEARCH_FIELD_SELECTOR);
    keys(&mut visual, "down");
    activate_focused(&mut visual);
    settle_stored_work(&mut visual);

    assert_eq!(
        open_id(&view, &visual).as_deref(),
        Some(ids[1].as_str()),
        "the cursor reaches the remaining hit under the stale line"
    );
    assert_eq!(
        unopened_hit_line(&view, &visual),
        None,
        "the next results replace the line"
    );
}

#[gpui::test]
async fn a_hit_whose_message_is_gone_says_so_inline_and_leaves_the_open_session(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_sessions(vec![
        ("Crossroads", branched_session()),
        ("Elsewhere", Session::default()),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[1].as_str()));
    search(&mut visual, "lighthouse");
    other_connection()
        .execute_batch("DELETE FROM messages WHERE content LIKE '%lighthouse%'")
        .expect("the reply is deleted");

    click(&mut visual, leak(hit_row_selector(0)));
    settle_stored_work(&mut visual);

    assert_eq!(
        unopened_hit_line(&view, &visual),
        Some("Message no longer exists")
    );
    assert!(rendered(&mut visual, UNOPENED_HIT_SELECTOR).is_some());
    assert_eq!(messages_heading(&view, &visual), None);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[1].as_str()));
    assert_eq!(stored_branch(&ids[0]), ["Which way?", "Go west."]);

    search(&mut visual, "west");

    assert_eq!(unopened_hit_line(&view, &visual), None);
}

#[gpui::test]
async fn a_replace_whose_sessions_cannot_be_listed_drops_the_old_databases_hits(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[("Harbour", &HARBOUR)]);
    let (_copy_dir, copy) = plaintext_copy_with_session(&ids[0], "From the file");
    Database::open(&copy, None)
        .expect("the copy opens")
        .execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE sessions;")
        .expect("the copy loses its sessions table");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "lighthouse");
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (2)")
    );
    open_settings_at(&mut visual, Section::DataSecurity);

    ask_to_replace_with(&mut visual, &copy);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);

    assert!(
        sidebar_error(&view, &visual).is_some(),
        "the listing failed"
    );
    assert_eq!(query(&view, &visual), "lighthouse");
    assert_eq!(messages_heading(&view, &visual), None);
    assert_eq!(hit_rows(&view, &visual), Vec::new());
}

#[gpui::test]
async fn a_stale_hit_in_the_open_session_keeps_its_open_edit(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_sessions(vec![("Crossroads", branched_after_an_intro())]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
    focus_message(&mut visual, 1);
    keys(&mut visual, "e");
    assert!(chat_value(&view, &visual, |chat, _| chat.is_editing()));
    search(&mut visual, "lighthouse");
    other_connection()
        .execute_batch("DELETE FROM messages WHERE content LIKE '%lighthouse%'")
        .expect("the reply is deleted");

    keys(&mut visual, "down");
    activate_focused(&mut visual);

    assert_eq!(
        unopened_hit_line(&view, &visual),
        Some("Message no longer exists")
    );
    assert!(
        chat_value(&view, &visual, |chat, _| chat.is_editing()),
        "a jump that stores nothing leaves the open edit"
    );
}

#[gpui::test]
async fn a_search_the_store_cannot_run_is_a_failure_toast_with_details(cx: &mut TestAppContext) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[("Harbour", &HARBOUR)]);
    let (_copy_dir, copy) = plaintext_copy_with_session(&ids[0], "From the file");
    Database::open(&copy, None)
        .expect("the copy opens")
        .execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE sessions;")
        .expect("the copy loses its sessions table");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::DataSecurity);
    ask_to_replace_with(&mut visual, &copy);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_for_restore(&view, &mut visual);
    keys(&mut visual, "escape");
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    settle_stored_work(&mut visual);

    for query in ["lighthouse", "session:harbour lighthouse"] {
        visual.update(|window, cx| window.clear_notifications(cx));
        search(&mut visual, query);
        settle_stored_work(&mut visual);

        assert_eq!(
            messages_note(&view, &visual),
            None,
            "{query:?}: a storage failure is not a query error"
        );
        assert_toast_text(&feedback, "Message search failed");
        advance_feedback_clock(&visual, Duration::from_secs(1));
        click(&mut visual, FEEDBACK_DETAILS_SELECTOR);
        assert!(rendered(&mut visual, FEEDBACK_REPORT_SELECTOR).is_some());
        assert_report_text(&feedback, "Message search failed", &["no such table"]);
        keys(&mut visual, "escape");
    }
}

#[gpui::test]
async fn keys_reach_no_hit_of_a_query_the_field_has_left(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[
        ("Harbour", &HARBOUR),
        (
            "Coast",
            &[(Role::User, "A beacon and a lighthouse on the coast")],
        ),
        ("Elsewhere", &[(Role::User, "Hello")]),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "lighthouse");
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (3)")
    );

    type_text(&mut visual, " beacon");
    keys(&mut visual, "down");
    activate_focused(&mut visual);

    assert_eq!(
        open_id(&view, &visual).as_deref(),
        Some(ids[2].as_str()),
        "no hit for the query left behind was opened"
    );

    visual.executor().advance_clock(SEARCH_DELAY);
    settle_stored_work(&mut visual);
    keys(&mut visual, "down");
    activate_focused(&mut visual);

    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[1].as_str()));
}

/// A reply whose display rule makes reasoning of what comes before "ANSWER: ", the lighthouse
/// among it, with nothing of it marked as thinking in the stored text.
const RULED_INTO_REASONING: [(Role, &str); 2] = [
    (Role::User, "Why?"),
    (
        Role::Assistant,
        "Musing on the lighthouse. ANSWER: The beacon is dark.",
    ),
];

#[gpui::test]
async fn a_hit_a_display_rule_puts_inside_the_reasoning_opens_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[("Ruled", &RULED_INTO_REASONING), ("Elsewhere", &[])]);
    store_rules(&[display_rule(
        r"(?s)^(.*)ANSWER: ",
        "<think>\n$1\n</think>\n\n",
        RuleTarget::Assistant,
    )]);
    adamantine_config::save(&reasoning_config()).expect("config is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, reasoning_config(), startup);
    click_row(&mut visual, &ids[1]);
    settle_stored_work(&mut visual);

    jump_to_first_hit(&mut visual, "lighthouse");

    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
    assert_eq!(focused_message(&view, &mut visual), Some(1));
    assert!(reasoning_open(&view, &visual, 1));
}

#[gpui::test]
async fn a_hit_off_the_branch_while_the_reply_generates_says_to_wait_inline(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_sessions(vec![("Crossroads", branched_session())]);
    let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
    type_message(&mut visual, "And then?");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half of an answer");

    search(&mut visual, "lighthouse");
    keys(&mut visual, "down");
    activate_focused(&mut visual);

    assert!(is_generating(&view, &visual));
    assert_eq!(
        unopened_hit_line(&view, &visual),
        Some("Wait for the reply to finish")
    );
    assert!(rendered(&mut visual, UNOPENED_HIT_SELECTOR).is_some());
    assert_eq!(toast_count(&mut visual), 0, "the refusal is never a toast");

    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
    settle_stored_work(&mut visual);

    assert_eq!(
        unopened_hit_line(&view, &visual),
        None,
        "the results searched again once the reply ended replace the line"
    );
}

#[gpui::test]
async fn the_line_asking_to_end_an_edit_goes_only_once_the_edit_is_sent(cx: &mut TestAppContext) {
    const LINE: Option<&str> = Some("Save or cancel the edit first");
    let runtime = Runtime::new().expect("test runtime starts");
    for (edited, message, line_during_the_reply) in [(0, "", None), (1, "More", LINE)] {
        let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
        let _data_dir = isolated_data_dir();
        let (startup, _) = seeded_sessions(vec![("Crossroads", branched_session())]);
        let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
        focus_message(&mut visual, edited);
        keys(&mut visual, "e");
        visual.simulate_input(" again");
        search(&mut visual, "lighthouse");
        keys(&mut visual, "down");
        activate_focused(&mut visual);
        assert_eq!(unopened_hit_line(&view, &visual), LINE);

        type_message(&mut visual, message);
        click(&mut visual, SEND_SELECTOR);
        wait_for_draft(&view, &mut visual, "Half of an answer");
        settle_stored_work(&mut visual);

        assert_eq!(unopened_hit_line(&view, &visual), line_during_the_reply);
    }
}

/// A group of Ada and Bob in the middle of a round, with Ada's reply "A1" streaming, and a former
/// reply that names the lighthouse on a Branch not shown.
fn open_group_mid_round(
    cx: &mut TestAppContext,
    runtime: &Runtime,
) -> (Entity<AppView>, VisualTestContext, ScriptedReplies) {
    let replies = ScriptedReplies::start(runtime, &["Go east.", "A1", "B1"]);
    let messages = [
        (Role::User, None, "Which way?"),
        (Role::Assistant, Some(ADA), "Follow the lighthouse."),
    ];
    let (view, mut visual, _) = open_group_with(
        cx,
        Config::default(),
        &replies.api_url,
        GroupSetup::default(),
        &messages,
        None,
    );
    submit(&mut visual, "/retry");
    replies.release();
    wait_for_idle_chat(&view, &mut visual);
    send(&mut visual, "And then?");
    wait_for_draft(&view, &mut visual, "A1");
    settle_stored_work(&mut visual);
    (view, visual, replies)
}

#[gpui::test]
async fn why_a_hit_did_not_open_is_said_until_the_round_ends(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, replies) = open_group_mid_round(cx, &runtime);
    search(&mut visual, "lighthouse");
    click(&mut visual, leak(hit_row_selector(0)));
    let line = Some("Wait for the reply to finish");
    assert_eq!(unopened_hit_line(&view, &visual), line);

    replies.release();
    wait_for_draft(&view, &mut visual, "B1");
    settle_stored_work(&mut visual);

    assert_eq!(unopened_hit_line(&view, &visual), line, "Bob still replies");

    replies.release();
    wait_for_idle_chat(&view, &mut visual);

    assert_eq!(unopened_hit_line(&view, &visual), None);
}

#[gpui::test]
async fn a_search_and_the_deletion_of_a_hits_session_show_during_a_round(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let _data_dir = isolated_data_dir();
    let (view, mut visual, replies) = open_group_mid_round(cx, &runtime);
    let mut other = Session::default();
    other.tree.push(
        None,
        Message::new(Role::User, "A lighthouse on the coast".to_owned()),
    );
    let id = generate_session_id();
    other_connection()
        .insert_session(&id, &other, None)
        .expect("session is stored");
    replies.release();
    wait_for_draft(&view, &mut visual, "B1");
    settle_stored_work(&mut visual);

    search(&mut visual, "lighthouse");
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (2)")
    );

    ask_to_delete(&view, &mut visual, &id);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    settle_stored_work(&mut visual);

    assert!(is_generating(&view, &visual));
    assert_eq!(
        messages_heading(&view, &visual).as_deref(),
        Some("Messages (1)")
    );
    replies.release();
    wait_for_idle_chat(&view, &mut visual);
}

/// A session whose question has two replies that both name the harbour, with the first, "Go
/// west", the one stored as shown.
fn harbour_crossroads() -> Session {
    let mut session = Session::default();
    let question = session
        .tree
        .push(None, Message::new(Role::User, "Which way?".to_owned()));
    let west = session.tree.push(
        Some(question),
        Message::new(Role::Assistant, "Go west to the harbour.".to_owned()),
    );
    session.tree.push(
        Some(question),
        Message::new(
            Role::Assistant,
            "Follow the lighthouse to the harbour.".to_owned(),
        ),
    );
    session.tree.switch_to(west);
    session
}

/// Moves the cursor from the search field to the hit whose snippet holds `text`, with the
/// session rows of the query none, and enters it.
fn enter_hit_holding(view: &Entity<AppView>, visual: &mut VisualTestContext, text: &str) {
    let index = hit_rows(view, visual)
        .iter()
        .position(|row| row.label.contains(text))
        .unwrap_or_else(|| panic!("no hit holds {text}"));
    click(visual, SEARCH_FIELD_SELECTOR);
    for _ in 0..=index {
        keys(visual, "down");
    }
    activate_focused(visual);
}

#[gpui::test]
async fn revealing_a_hit_on_the_branch_drops_the_line_a_refused_hit_left(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_sessions(vec![("Crossroads", harbour_crossroads())]);
    let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
    type_message(&mut visual, "And then?");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half of an answer");
    search(&mut visual, "harbour");
    enter_hit_holding(&view, &mut visual, "lighthouse");
    assert_eq!(
        unopened_hit_line(&view, &visual),
        Some("Wait for the reply to finish")
    );

    enter_hit_holding(&view, &mut visual, "west");

    assert!(is_generating(&view, &visual));
    assert_eq!(focused_message(&view, &mut visual), Some(1));
    assert_eq!(unopened_hit_line(&view, &visual), None);
    assert_eq!(rendered(&mut visual, UNOPENED_HIT_SELECTOR), None);
    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn a_reasoning_hit_in_the_session_generating_opens_its_reasoning(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[("Thoughtful", &THOUGHTFUL)]);
    let (view, mut visual) =
        open_chatting_configured(cx, reasoning_config(), &stream.api_url, startup);
    type_message(&mut visual, "And then?");
    press_enter(&mut visual);
    wait_until(&mut visual, |visual| draft(&view, visual).is_some());
    assert!(!reasoning_open(&view, &visual, 1));

    jump_to_first_hit(&mut visual, "lighthouse");

    assert!(
        is_generating(&view, &visual),
        "the jump left the reply running"
    );
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
    assert_eq!(focused_message(&view, &mut visual), Some(1));
    assert!(reasoning_open(&view, &visual, 1));
    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn saying_why_a_hit_did_not_open_moves_no_hit_row(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let stream = ScriptedStream::start(&runtime, vec![phase(&["Half of", " an answer"])]);
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_sessions(vec![("Crossroads", harbour_crossroads())]);
    let (view, mut visual) = open_chatting(cx, &stream.api_url, startup);
    type_message(&mut visual, "And then?");
    press_enter(&mut visual);
    wait_for_draft(&view, &mut visual, "Half of an answer");
    search(&mut visual, "harbour");
    for window in [size(px(1200.), px(800.)), size(px(520.), px(400.))] {
        visual.simulate_resize(window);
        search(&mut visual, "harbour");
        let rows = |visual: &mut VisualTestContext| {
            [0, 1].map(|index| bounds_of(visual, leak(hit_row_selector(index))))
        };
        let rows_before = rows(&mut visual);
        let heading = bounds_of(&mut visual, MESSAGES_HEADING_SELECTOR);

        enter_hit_holding(&view, &mut visual, "lighthouse");

        assert_eq!(rows(&mut visual), rows_before, "{window:?}");
        assert_eq!(bounds_of(&mut visual, UNOPENED_HIT_SELECTOR), heading);
        assert_eq!(rendered(&mut visual, MESSAGES_HEADING_SELECTOR), None);
    }
    click(&mut visual, STOP_SELECTOR);
    wait_for_idle_chat(&view, &mut visual);
}

#[gpui::test]
async fn the_hits_left_after_a_gone_one_start_where_the_hits_started(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[
        ("Harbour", &HARBOUR),
        ("Coast", &[(Role::User, "A lighthouse on the coast")]),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "lighthouse");
    let first_before = bounds_of(&mut visual, leak(hit_row_selector(0)));
    other_connection()
        .delete_session(&ids[0])
        .expect("session is deleted");

    let harbour = hit_of(&view, &visual, "Harbour");
    click(&mut visual, leak(hit_row_selector(harbour)));

    assert!(rendered(&mut visual, UNOPENED_HIT_SELECTOR).is_some());
    assert_eq!(
        bounds_of(&mut visual, leak(hit_row_selector(0))).top(),
        first_before.top()
    );
}

/// Whether the matched pieces of hit row `index` are drawn on the theme's search colour at its
/// full strength, which a dimmed row is not.
fn match_drawn_at_full_strength(visual: &mut VisualTestContext, index: usize) -> bool {
    draw_again(visual);
    let row = bounds_of(visual, leak(hit_row_selector(index)));
    visual.update(|window, cx| {
        let matched = Background::from(snippet_colours(cx).matched_background);
        let row = row.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .any(|quad| quad.background == matched && row.union(&quad.bounds) == row)
    })
}

/// Whether hit row `index` is filled as a hovered one while the pointer is on it.
fn fills_under_the_pointer(visual: &mut VisualTestContext, index: usize) -> bool {
    hover(visual, leak(hit_row_selector(index)));
    draw_again(visual);
    let row = bounds_of(visual, leak(hit_row_selector(index)));
    let hovered = visual.update(|_, cx| Background::from(cx.theme().sidebar_accent.opacity(0.5)));
    fill_of(visual, row) == Some(hovered)
}

#[gpui::test]
async fn hits_of_a_query_the_field_has_left_are_dimmed_and_inert_until_the_answer(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded(&[
        ("Harbour", &HARBOUR),
        ("Elsewhere", &[(Role::User, "Hello")]),
    ]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "lighthouse");
    assert!(match_drawn_at_full_strength(&mut visual, 0));
    assert!(fills_under_the_pointer(&mut visual, 0));

    click(&mut visual, SEARCH_FIELD_SELECTOR);
    keys(&mut visual, "end");
    type_text(&mut visual, " keeper");

    assert!(!match_drawn_at_full_strength(&mut visual, 0));
    assert!(!fills_under_the_pointer(&mut visual, 0));
    click(&mut visual, leak(hit_row_selector(0)));
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[1].as_str()));
    type_text(&mut visual, "s");
    assert_eq!(
        query(&view, &visual),
        "lighthouse keepers",
        "the click left the keyboard in the field"
    );

    keys(&mut visual, "backspace");
    visual.executor().advance_clock(SEARCH_DELAY);
    settle_stored_work(&mut visual);

    assert!(match_drawn_at_full_strength(&mut visual, 0));
    click(&mut visual, leak(hit_row_selector(0)));
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
}

#[gpui::test]
async fn nothing_is_said_of_the_messages_until_their_search_answers(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded(&[("Harbour", &HARBOUR)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search(&mut visual, "zz");
    assert_eq!(messages_note(&view, &visual).as_deref(), Some(HINT));
    assert_eq!(rendered(&mut visual, NO_MATCHES_SELECTOR), None);

    for typed in ["z", "z"] {
        type_text(&mut visual, typed);

        assert_eq!(messages_note(&view, &visual), None);
        assert_eq!(rendered(&mut visual, NO_MATCHES_SELECTOR), None);

        visual.executor().advance_clock(SEARCH_DELAY);
        settle_stored_work(&mut visual);

        assert_eq!(messages_note(&view, &visual), None);
        assert!(rendered(&mut visual, NO_MATCHES_SELECTOR).is_some());
    }
}
