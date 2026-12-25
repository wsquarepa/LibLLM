//! The session list: opening and restoring sessions, rows, search, rename, the row menu
//! and delete.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::sessions_store::{self, NewChat, NewGroup};
use adamantine_core::config::Config;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::sampling::DEFAULT_SAMPLING_PRESET_ID;
use adamantine_core::session::Role;
use adamantine_gui::app_view::{
    AppView, FeedbackText, TOGGLE_SIDEBAR_KEYS, TOGGLE_SIDEBAR_SELECTOR, WORDMARK_SELECTOR,
};
use adamantine_gui::confirm::CONFIRM_ACCEPT_SELECTOR;
use adamantine_gui::keyboard::{NEW_ITEM_KEYS, NextItem, PANE_FOCUS_KEYS};
use adamantine_gui::launch::{self, Target};
use adamantine_gui::library::LIBRARY_SELECTOR;
use adamantine_gui::new_chat::NEW_CHAT_WIZARD_SELECTOR;
use adamantine_gui::panes::{CHAT_SELECTOR, SIDEBAR_SELECTOR};
use adamantine_gui::portrait::Thumbnail;
use adamantine_gui::row_menu::ROW_MENU_SELECTOR;
use adamantine_gui::sidebar::{
    CHATS_HEADING_SELECTOR, EMPTY_NEW_CHAT_SELECTOR, LIBRARY_BUTTON_SELECTOR, NEW_CHAT_SELECTOR,
    RENAME_INPUT_SELECTOR, SEARCH_FIELD_SELECTOR, SETTINGS_BUTTON_SELECTOR, Sidebar, age_selector,
    member_portrait_selector, more_members_selector, portrait_selector, preview_selector,
    row_selector, title_selector,
};
use adamantine_storage::db::Database;
use gpui::{
    Background, Entity, Modifiers, ScaledPixels, TestAppContext, VisualTestContext, point, px, size,
};
use gpui_component::Theme;
use tokio::runtime::Runtime;

use crate::support::*;

fn stored_name(id: &str) -> String {
    stored_sessions()
        .into_iter()
        .find(|summary| summary.id == id)
        .expect("the session is stored")
        .name
}

fn double_click_row(visual: &mut VisualTestContext, id: &str) {
    double_click(visual, leak(row_selector(id)));
}

fn is_renaming(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, cx| view.sidebar().read(cx).is_renaming())
}

fn begin_rename_by_double_click(view: &Entity<AppView>, visual: &mut VisualTestContext, id: &str) {
    double_click_row(visual, id);
    assert!(is_renaming(view, visual), "double-click starts a rename");
    assert!(rendered(visual, RENAME_INPUT_SELECTOR).is_some());
}

fn replace_edited_text(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_keystrokes("ctrl-a");
    visual.simulate_input(text);
}

#[gpui::test]
async fn launch_opens_the_most_recent_session_when_none_was_remembered(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 2), ("Beta", 0)]);

    let (view, visual) = open_visual_app_with(cx, startup);

    assert_eq!(listed_names(&view, &visual), ["Beta", "Alpha"]);
    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));
    assert_eq!(chat_shows(&view, &visual), Some(("Beta".to_owned(), 0)));
}

#[gpui::test]
async fn an_empty_store_opens_nothing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());

    assert_eq!(listed_names(&view, &visual), Vec::<String>::new());
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(chat_shows(&view, &visual), None);
    assert!(rendered(&mut visual, NEW_CHAT_SELECTOR).is_some());
}

#[gpui::test]
async fn selecting_a_row_opens_that_session_and_remembers_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 2), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    click_row(&mut visual, &ids[0]);

    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    assert_eq!(chat_shows(&view, &visual), Some(("Alpha".to_owned(), 2)));
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(ids[0].as_str())
    );
}

#[gpui::test]
async fn a_character_session_row_shows_a_two_by_three_portrait(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir).unwrap().database;
    let png = include_bytes!("../../../cli/tests/fixtures/ada-card.png");
    let path = dir.join("ada.png");
    std::fs::write(&path, png).unwrap();
    let (slug, _) = adamantine_app::characters::import_character(&db, &path).unwrap();
    let id = sessions_store::create_chat(
        &mut db,
        &NewChat {
            character: &slug,
            persona: None,
            sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
        },
    )
    .unwrap();
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    let row = rendered(&mut visual, leak(row_selector(&id))).unwrap();
    let portrait = rendered(&mut visual, leak(portrait_selector(&id)))
        .expect("a character portrait is rendered");
    assert!(row.contains(&portrait.origin));
    assert!(row.contains(&portrait.bottom_right()));
    assert_eq!(portrait.size.width * 1.5, portrait.size.height);
    let source = Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        png.to_vec(),
    ));
    assert!(view.read_with(&visual, |_, cx| cx.has_asset::<Thumbnail>(&source)));

    // Setting the picture re-encodes the imported PNG without the card metadata.
    let replacement = view.read_with(&visual, |view, _| {
        let db = view.database().unwrap();
        let chosen = adamantine_app::characters::encode_picture(png).unwrap();
        db.set_character_picture(&slug, &chosen).unwrap();
        db.load_character_picture(&slug).unwrap().unwrap()
    });
    assert_ne!(replacement, png);
    let new_source = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, replacement));
    assert!(!view.read_with(&visual, |_, cx| cx.has_asset::<Thumbnail>(&new_source)));
    click_row(&mut visual, &id);
    assert!(view.read_with(&visual, |_, cx| cx.has_asset::<Thumbnail>(&new_source)));
}

#[gpui::test]
async fn a_group_row_shows_two_overlapped_portraits_and_how_many_more(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let mut db = set_up_plaintext(&dir).unwrap().database;
    let png = include_bytes!("../../../cli/tests/fixtures/ada-card.png");
    let path = dir.join("ada.png");
    std::fs::write(&path, png).unwrap();
    let (pictured, _) = adamantine_app::characters::import_character(&db, &path).unwrap();
    let plain: Vec<_> = ["Bo", "Cy", "Di"]
        .into_iter()
        .map(|name| import_card(&db, &BOB_CARD.replace(BOB_NAME, name)))
        .collect();
    let four = [
        plain[0].clone(),
        pictured.clone(),
        plain[1].clone(),
        plain[2].clone(),
    ];
    let mut group = |members| {
        sessions_store::create_group(
            &mut db,
            &NewGroup {
                members,
                talkativeness: &Default::default(),
                chat_mode: ChatMode::default(),
                scenario: None,
                persona: None,
                sampling_preset: DEFAULT_SAMPLING_PRESET_ID,
            },
        )
        .unwrap()
    };
    let many = group(&four);
    let pair = group(&plain[..2]);
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));
    let more = |view: &Entity<AppView>, visual: &VisualTestContext, id: &str| {
        view.read_with(visual, |view, cx| {
            view.sidebar().read(cx).more_members_label(id)
        })
    };

    let row = bounds_of(&mut visual, leak(row_selector(&many)));
    let first = bounds_of(&mut visual, leak(member_portrait_selector(&many, 0)));
    let second = bounds_of(&mut visual, leak(member_portrait_selector(&many, 1)));
    let rest = bounds_of(&mut visual, leak(more_members_selector(&many)));
    let title = bounds_of(&mut visual, leak(title_selector(&many)));
    for part in [first, second, rest] {
        assert!(row.contains(&part.origin) && row.contains(&part.bottom_right()));
    }
    assert_eq!(first.size, size(px(32.), px(48.)));
    assert_eq!(second.size, first.size);
    assert!(first.left() < second.left() && second.left() < first.right());
    assert!(second.right() <= rest.left() && rest.right() <= title.left());
    assert_eq!(more(&view, &visual, &many).as_deref(), Some("+2"));
    assert!(view.read_with(&visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .character_picture(&pictured)
            .is_some()
    }));

    assert!(rendered(&mut visual, leak(member_portrait_selector(&pair, 1))).is_some());
    assert_eq!(
        rendered(&mut visual, leak(more_members_selector(&pair))),
        None
    );
    assert_eq!(more(&view, &visual, &pair), None);
}

#[gpui::test]
async fn slash_clear_creates_opens_and_stores_a_session(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    new_blank_chat(&mut visual);

    let stored = stored_sessions();
    assert_eq!(stored.len(), 2);
    let created = stored
        .iter()
        .find(|summary| summary.id != ids[0])
        .expect("a new session is stored");
    assert_eq!(listed_names(&view, &visual).len(), 2);
    assert_eq!(open_id(&view, &visual), Some(created.id.clone()));
    assert_eq!(chat_shows(&view, &visual), Some((created.name.clone(), 0)));
    assert!(rendered(&mut visual, leak(row_selector(&created.id))).is_some());
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(created.id.as_str())
    );
}

fn wizard_is_offered(view: &Entity<AppView>, visual: &VisualTestContext) -> bool {
    view.read_with(visual, |view, _| view.new_chat_wizard().is_some())
}

#[gpui::test]
async fn the_sidebar_is_laid_out_search_rows_and_footer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);

    let sidebar = bounds_of(&mut visual, SIDEBAR_SELECTOR);
    let search = bounds_of(&mut visual, SEARCH_FIELD_SELECTOR);
    let library_button = bounds_of(&mut visual, LIBRARY_BUTTON_SELECTOR);
    let new_chat = bounds_of(&mut visual, NEW_CHAT_SELECTOR);
    let row = bounds_of(&mut visual, leak(row_selector(&ids[0])));
    let gear = bounds_of(&mut visual, SETTINGS_BUTTON_SELECTOR);

    assert_eq!(sidebar.size.width, px(260.));
    for button in [library_button, new_chat, gear] {
        assert_eq!(button.size, size(px(32.), px(32.)));
    }
    assert_eq!(search.left() - sidebar.left(), px(16.));
    assert_eq!(search.top() - sidebar.top(), px(16.));
    assert_eq!(search.size.height, px(32.));
    assert_eq!(library_button.left() - search.right(), px(6.));
    assert_eq!(new_chat.left() - library_button.right(), px(6.));
    assert_eq!(library_button.top(), search.top());
    assert_eq!(new_chat.top(), search.top());
    assert_eq!(sidebar.right() - new_chat.right(), px(16.));
    assert_eq!(row.top() - search.bottom(), px(8.));
    assert!(row.bottom() <= gear.top());
    assert_eq!(sidebar.bottom() - gear.bottom(), px(16.));
}

#[gpui::test]
async fn the_header_controls_fit_in_the_narrowest_sidebar(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.window.sidebar_width = 1.;
    let (_view, mut visual) = open_visual_app_with_config(cx, config, plaintext_startup());

    let sidebar = bounds_of(&mut visual, SIDEBAR_SELECTOR);
    assert!(bounds_of(&mut visual, NEW_CHAT_SELECTOR).right() <= sidebar.right());
    let search = bounds_of(&mut visual, SEARCH_FIELD_SELECTOR);
    assert!(search.size.width >= px(90.), "{search:?}");
}

#[gpui::test]
async fn a_row_shows_its_portrait_title_last_message_and_age(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 2), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    let row = bounds_of(&mut visual, leak(row_selector(&ids[0])));
    let portrait = bounds_of(&mut visual, leak(portrait_selector(&ids[0])));
    let title = bounds_of(&mut visual, leak(title_selector(&ids[0])));
    let age = bounds_of(&mut visual, leak(age_selector(&ids[0])));
    let preview = bounds_of(&mut visual, leak(preview_selector(&ids[0])));
    let previous_row = bounds_of(&mut visual, leak(row_selector(&ids[1])));
    for part in [portrait, title, age, preview] {
        assert!(row.contains(&part.origin) && row.contains(&part.bottom_right()));
    }
    assert_eq!(row.top() - previous_row.bottom(), px(2.));
    assert_eq!(portrait.size, size(px(32.), px(48.)));
    assert_eq!(portrait.left() - row.left(), px(8.));
    assert_eq!(portrait.top() - row.top(), px(8.));
    assert_eq!(row.bottom() - portrait.bottom(), px(8.));
    assert_eq!(title.left() - portrait.right(), px(10.));
    assert_eq!(preview.top() - title.bottom(), px(1.));
    assert_eq!(preview.top(), age.top());
    assert_eq!(age.left() - preview.right(), px(6.));
    assert_eq!(row.right() - age.right(), px(8.));
    assert_eq!(rendered(&mut visual, leak(preview_selector(&ids[1]))), None);
    assert!(rendered(&mut visual, leak(portrait_selector(&ids[1]))).is_some());
    let age_alone = bounds_of(&mut visual, leak(age_selector(&ids[1])));
    assert_eq!(previous_row.right() - age_alone.right(), px(8.));
    let shown = view.read_with(&visual, |view, cx| {
        let rows = view.sidebar().read(cx).sessions();
        rows.iter()
            .map(|row| (row.preview.clone(), row.age_label()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        shown,
        [
            (None, "now".to_owned()),
            (Some("You: message 1".to_owned()), "now".to_owned())
        ]
    );
}

#[gpui::test]
async fn an_age_moves_on_within_a_minute_while_nothing_else_redraws_the_window(
    cx: &mut TestAppContext,
) {
    const UNTIL_THE_CARET_RESTS: u32 = 15;
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    activate_window(&mut visual);
    wait_seconds(&visual, UNTIL_THE_CARET_RESTS);
    view.read_with(&visual, |view, _| {
        view.database()
            .expect("the database is open")
            .execute_batch(
                "UPDATE sessions SET updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-52 seconds')",
            )
            .expect("the session is aged");
    });
    let sidebar = view.read_with(&visual, |view, _| view.sidebar().clone());
    sidebar.update(&mut visual, |sidebar, cx| {
        sidebar.show(stored_sessions(), None, HashMap::new(), cx);
    });
    visual.run_until_parked();
    let age = leak(age_selector(&ids[0]));
    let drawn_as_now = bounds_of(&mut visual, age).size.width;
    // Ages follow the real clock, which the test's own does not move.
    wait_until(&mut visual, |visual| {
        sidebar.read_with(visual, |sidebar, _| {
            sidebar.sessions()[0].age_label() == "1m"
        })
    });
    assert_eq!(bounds_of(&mut visual, age).size.width, drawn_as_now);

    advance_feedback_clock(&visual, Duration::from_secs(60));

    assert_ne!(bounds_of(&mut visual, age).size.width, drawn_as_now);
}

#[gpui::test]
async fn a_row_without_a_character_shows_a_monogram_of_its_name(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    let muted = visual.update(|_, cx| Theme::global(cx).muted);

    let portrait = bounds_of(&mut visual, leak(portrait_selector(&ids[0])));
    assert_eq!(portrait.size.width * 1.5, portrait.size.height);
    let tile = visual.update(|window, _| {
        let area = portrait.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.bounds == area)
            .map(|quad| quad.background)
    });
    let tile = tile.expect("the portrait paints a tile of its own");
    assert_ne!(tile, Background::from(muted), "not the grey user-icon tile");
}

#[gpui::test]
async fn a_rows_preview_follows_the_reply_that_arrives(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_chat(cx, &format!("{}/v1", server.uri()), &[]);

    send_message(&view, &mut visual, "Hello");

    let preview = view.read_with(&visual, |view, cx| {
        view.sidebar().read(cx).sessions()[0].preview.clone()
    });
    assert_eq!(preview.as_deref(), Some("Assistant: ok"));
}

#[gpui::test]
async fn the_toggle_collapses_and_expands_the_sidebar_without_moving(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let expanded = bounds_of(&mut visual, TOGGLE_SIDEBAR_SELECTOR);
    let wordmark = bounds_of(&mut visual, WORDMARK_SELECTOR);

    click(&mut visual, TOGGLE_SIDEBAR_SELECTOR);

    assert!(view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
    assert!(saved_config().window.sidebar_collapsed);
    assert_eq!(bounds_of(&mut visual, TOGGLE_SIDEBAR_SELECTOR), expanded);
    assert_eq!(bounds_of(&mut visual, WORDMARK_SELECTOR), wordmark);
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);

    click(&mut visual, TOGGLE_SIDEBAR_SELECTOR);

    assert!(!view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
    assert_eq!(bounds_of(&mut visual, TOGGLE_SIDEBAR_SELECTOR), expanded);
    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
}

#[gpui::test]
async fn the_title_bar_sits_above_the_sidebar_and_the_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());

    let toggle = bounds_of(&mut visual, TOGGLE_SIDEBAR_SELECTOR);
    let wordmark = bounds_of(&mut visual, WORDMARK_SELECTOR);
    let sidebar = bounds_of(&mut visual, SIDEBAR_SELECTOR);
    let chat = bounds_of(&mut visual, CHAT_SELECTOR);

    assert_eq!(toggle.size, size(px(32.), px(32.)));
    assert_eq!(wordmark.left() - toggle.right(), px(8.));
    assert!(toggle.bottom() <= sidebar.top());
    assert!(toggle.bottom() <= chat.top());
}

/// How many bordered quads surround the toggle closely: the focus ring the toolkit draws around
/// a focused button, and not the app view's own outline around the whole window.
fn ring_quads_around_toggle(visual: &mut VisualTestContext) -> usize {
    let toggle = bounds_of(visual, TOGGLE_SIDEBAR_SELECTOR);
    visual.update(|window, _| {
        let toggle = toggle.scale(window.scale_factor());
        let slack = toggle.size.width;
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                quad.border_widths.top > ScaledPixels(0.)
                    && quad.bounds.union(&toggle) == quad.bounds
                    && quad.bounds.size.width < toggle.size.width + slack
            })
            .count()
    })
}

#[gpui::test]
async fn clicking_the_toggle_does_not_leave_a_focus_ring_on_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let focused_before = visual.update(|window, cx| window.focused(cx));

    click(&mut visual, TOGGLE_SIDEBAR_SELECTOR);

    assert_eq!(
        visual.update(|window, cx| window.focused(cx)),
        focused_before,
        "a mouse click does not move the keyboard to the toggle"
    );
    assert_eq!(ring_quads_around_toggle(&mut visual), 0);

    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "shift-tab");
    assert!(
        ring_quads_around_toggle(&mut visual) > 0,
        "the keyboard reaching the toggle draws its ring"
    );
}

#[gpui::test]
async fn collapsing_the_sidebar_moves_a_focus_inside_it_to_the_composer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    click(&mut visual, SEARCH_FIELD_SELECTOR);
    assert!(!composer_focused(&view, &mut visual));

    keys(&mut visual, TOGGLE_SIDEBAR_KEYS);

    assert!(view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn the_library_button_opens_the_library(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());

    allow_library_reads(&visual);
    click(&mut visual, LIBRARY_BUTTON_SELECTOR);

    assert!(view.read_with(&visual, |view, _| view.library().is_some()));
    assert!(rendered(&mut visual, LIBRARY_SELECTOR).is_some());
}

#[gpui::test]
async fn the_new_chat_button_opens_the_wizard_and_stores_nothing_yet(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(rendered(&mut visual, EMPTY_NEW_CHAT_SELECTOR), None);

    allow_library_reads(&visual);
    click(&mut visual, NEW_CHAT_SELECTOR);

    wait_until(&mut visual, |visual| wizard_is_offered(&view, visual));
    assert!(rendered(&mut visual, NEW_CHAT_WIZARD_SELECTOR).is_some());
    assert_eq!(stored_sessions().len(), 1);
}

#[gpui::test]
async fn with_no_sessions_the_list_offers_one_new_chat(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let offered = bounds_of(&mut visual, EMPTY_NEW_CHAT_SELECTOR);
    assert!(offered.top() >= bounds_of(&mut visual, SEARCH_FIELD_SELECTOR).bottom());
    assert!(offered.bottom() <= bounds_of(&mut visual, SETTINGS_BUTTON_SELECTOR).top());

    allow_library_reads(&visual);
    click(&mut visual, EMPTY_NEW_CHAT_SELECTOR);

    wait_until(&mut visual, |visual| wizard_is_offered(&view, visual));
}

#[gpui::test]
async fn a_chat_made_from_the_empty_list_leaves_the_keyboard_working(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let dir = adamantine_config::data_dir();
    let db = set_up_plaintext(&dir)
        .expect("plaintext database is created")
        .database;
    import_card(&db, ANNOTATED_ADA_CARD);
    drop(db);
    let (view, mut visual) = open_visual_app_with(cx, launch::acquire(&Target::explicit(&dir)));

    allow_library_reads(&visual);
    // The sidebar's shortcut lands in the search field, and Tab passes its two buttons.
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "tab tab tab");
    // The third stop is the list's New session.
    activate_focused(&mut visual);
    wait_until(&mut visual, |visual| wizard_is_offered(&view, visual));
    wait_until(&mut visual, |visual| {
        wizard_value(&view, visual, |wizard, cx| {
            !wizard.card_labels(cx).is_empty()
        })
    });
    click(&mut visual, leak(new_chat_card(ADA_NAME)));
    for _ in 0..3 {
        keys(&mut visual, primary_enter());
    }
    assert!(!wizard_is_offered(&view, &visual));
    assert_eq!(rendered(&mut visual, EMPTY_NEW_CHAT_SELECTOR), None);
    assert_typing_reaches_the_composer(&view, &mut visual);
    keys(&mut visual, TOGGLE_SIDEBAR_KEYS);

    assert!(view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
}

fn shown_names(view: &Entity<AppView>, visual: &VisualTestContext) -> Vec<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .shown_sessions()
            .map(|summary| summary.name.clone())
            .collect()
    })
}

fn chats_heading(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, cx| view.sidebar().read(cx).chats_heading())
}

fn search_chats(visual: &mut VisualTestContext, query: &str) {
    click(visual, SEARCH_FIELD_SELECTOR);
    keys(visual, "ctrl-a backspace");
    visual.simulate_input(query);
    visual.run_until_parked();
}

/// Whether typing goes into the search field, shown by typing there.
fn typing_goes_to_the_search_field(view: &Entity<AppView>, visual: &mut VisualTestContext) -> bool {
    let query = |visual: &VisualTestContext| {
        view.read_with(visual, |view, cx| {
            view.sidebar().read(cx).query().to_owned()
        })
    };
    let before = query(visual);
    type_text(visual, "q");
    query(visual) == format!("{before}q")
}

#[gpui::test]
async fn the_search_field_filters_rows_by_name_under_the_chats_heading(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Dragon plans", 1), ("Castle", 1), ("A dragonfly", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(rendered(&mut visual, CHATS_HEADING_SELECTOR), None);
    let open = open_id(&view, &visual);

    search_chats(&mut visual, "DRAGON");

    assert_eq!(shown_names(&view, &visual), ["A dragonfly", "Dragon plans"]);
    assert_eq!(
        chats_heading(&view, &visual).as_deref(),
        Some("Sessions (2)")
    );
    let heading = bounds_of(&mut visual, CHATS_HEADING_SELECTOR);
    assert!(heading.top() >= bounds_of(&mut visual, SEARCH_FIELD_SELECTOR).bottom());
    assert!(heading.bottom() <= bounds_of(&mut visual, leak(row_selector(&ids[2]))).top());
    assert_eq!(rendered(&mut visual, leak(row_selector(&ids[1]))), None);
    assert!(rendered(&mut visual, leak(row_selector(&ids[0]))).is_some());
    assert_eq!(open_id(&view, &visual), open, "filtering opens nothing");
    assert_eq!(listed_names(&view, &visual).len(), 3);

    // Every row's last message says "message 0", which is not its name.
    search_chats(&mut visual, "message");

    assert_eq!(shown_names(&view, &visual), Vec::<String>::new());
    assert_eq!(
        chats_heading(&view, &visual),
        None,
        "a Sessions group with no session is left out"
    );
    assert_eq!(rendered(&mut visual, CHATS_HEADING_SELECTOR), None);
    assert_eq!(
        rendered(&mut visual, EMPTY_NEW_CHAT_SELECTOR),
        None,
        "a filter that matches nothing is not an empty list of sessions"
    );

    search_chats(&mut visual, "");

    assert_eq!(rendered(&mut visual, CHATS_HEADING_SELECTOR), None);
}

#[gpui::test]
async fn the_arrows_move_only_over_the_rows_the_filter_shows(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Keep one", 0), ("Hidden", 0), ("Keep two", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search_chats(&mut visual, "keep");

    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "down down");
    activate_focused(&mut visual);
    visual.run_until_parked();

    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[0].as_str()));
}

/// Counts the presses of Down that no list moved its cursor for, which go on to the app.
fn count_downs_handed_on(visual: &mut VisualTestContext) -> Rc<Cell<usize>> {
    let count = Rc::new(Cell::new(0));
    let counted = count.clone();
    visual.update(|_, cx| {
        cx.on_action(move |_: &NextItem, _| counted.set(counted.get() + 1));
    });
    count
}

#[gpui::test]
async fn down_on_the_last_session_hands_the_key_on(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("First", 0), ("Second", 0)]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    let handed_on = count_downs_handed_on(&mut visual);

    keys(&mut visual, "down down");
    assert_eq!(handed_on.get(), 0, "the cursor moved for both");
    keys(&mut visual, "down");

    assert_eq!(handed_on.get(), 1);
}

#[gpui::test]
async fn down_on_the_last_message_hands_the_key_on(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, _) = open_chat(
        cx,
        "http://127.0.0.1:9/v1",
        &[(Role::User, "Question"), (Role::Assistant, "Answer")],
    );
    keys(&mut visual, PANE_FOCUS_KEYS[1]);
    let handed_on = count_downs_handed_on(&mut visual);

    keys(&mut visual, "down down");
    assert_eq!(handed_on.get(), 0, "the cursor moved for both");
    keys(&mut visual, "down");

    assert_eq!(handed_on.get(), 1);
    assert_eq!(
        rows_showing_actions(&mut visual, 2),
        [1],
        "the last message keeps the focus"
    );
}

#[gpui::test]
async fn a_row_the_filter_hides_after_a_rename_leaves_the_keyboard_in_the_sidebar(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Keep me", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    search_chats(&mut visual, "keep");
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "down f2 ctrl-a");
    visual.simulate_input("Gone");

    press_enter(&mut visual);
    settle_stored_work(&mut visual);

    assert_eq!(listed_names(&view, &visual), ["Gone"]);
    assert_eq!(shown_names(&view, &visual), Vec::<String>::new());
    assert!(!is_renaming(&view, &visual));
    assert!(typing_goes_to_the_search_field(&view, &mut visual));
}

#[gpui::test]
async fn filtering_out_the_row_being_renamed_ends_the_rename(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    begin_rename_by_double_click(&view, &mut visual, &ids[0]);

    search_chats(&mut visual, "beta");

    assert!(!is_renaming(&view, &visual));
    search_chats(&mut visual, "");
    assert_eq!(rendered(&mut visual, RENAME_INPUT_SELECTOR), None);
}

#[gpui::test]
async fn ctrl_f_focuses_the_sidebar_search_from_anywhere_in_the_main_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 1), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    for (index, pane) in PANE_FOCUS_KEYS.into_iter().enumerate() {
        keys(&mut visual, pane);

        keys(&mut visual, filter_shortcut());
        visual.simulate_input("alp");
        visual.run_until_parked();

        assert_eq!(shown_names(&view, &visual), ["Alpha"], "from pane {index}");
        keys(&mut visual, "ctrl-a backspace");
    }
}

#[gpui::test]
async fn ctrl_f_brings_a_collapsed_sidebar_back_to_search_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let mut config = Config::default();
    config.window.sidebar_collapsed = true;
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);

    keys(&mut visual, filter_shortcut());
    visual.simulate_input("alp");
    visual.run_until_parked();

    assert!(!view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
    assert_eq!(shown_names(&view, &visual), ["Alpha"]);
}

#[gpui::test]
async fn ctrl_f_does_nothing_while_a_dialog_is_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let mut config = Config::default();
    config.window.sidebar_collapsed = true;
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    ask_to_delete(&view, &mut visual, &ids[0]);

    keys(&mut visual, filter_shortcut());
    visual.simulate_input("alp");
    visual.run_until_parked();

    assert!(dialog_open(&mut visual));
    assert!(view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
    assert_eq!(shown_names(&view, &visual), ["Beta", "Alpha"]);
}

#[gpui::test]
async fn double_clicking_a_row_renames_it_inline_on_enter(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 1), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    begin_rename_by_double_click(&view, &mut visual, &ids[0]);
    replace_edited_text(&mut visual, "  Dragon plans ");
    keys(&mut visual, "enter");

    assert!(!is_renaming(&view, &visual));
    assert_eq!(rendered(&mut visual, RENAME_INPUT_SELECTOR), None);
    assert_eq!(listed_names(&view, &visual), ["Beta", "Dragon plans"]);
    let stored: Vec<String> = stored_sessions().into_iter().map(|s| s.name).collect();
    assert_eq!(stored, ["Beta", "Dragon plans"]);
    assert_eq!(
        chat_shows(&view, &visual),
        Some(("Dragon plans".to_owned(), 1))
    );
}

#[gpui::test]
async fn a_stored_rename_leaves_the_rename_begun_since_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, PANE_FOCUS_KEYS[0]);
    press_unsettled(&mut visual, "down f2");
    replace_edited_text(&mut visual, "First");
    press_enter(&mut visual);

    press_unsettled(&mut visual, "escape down f2");
    replace_edited_text(&mut visual, "Second");
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    assert!(is_renaming(&view, &visual));
    keys(&mut visual, "enter");

    assert_eq!(listed_names(&view, &visual), ["First", "Second"]);
}

#[gpui::test]
async fn a_stored_rename_leaves_the_name_typed_since_into_the_same_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let (release, holder) = hold_write_lock();
    press_unsettled(&mut visual, PANE_FOCUS_KEYS[0]);
    press_unsettled(&mut visual, "down f2");
    replace_edited_text(&mut visual, "Wild");
    press_enter(&mut visual);

    press_unsettled(&mut visual, "escape f2");
    replace_edited_text(&mut visual, "Second!");
    release.send(()).expect("the lock holder is waiting");
    holder.join().expect("the lock holder ends");
    settle_stored_work(&mut visual);
    assert!(is_renaming(&view, &visual));
    keys(&mut visual, "enter");

    assert_eq!(listed_names(&view, &visual), ["Second!"]);
}

#[gpui::test]
async fn escape_cancels_an_inline_rename(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    begin_rename_by_double_click(&view, &mut visual, &ids[0]);
    replace_edited_text(&mut visual, "Never saved");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert!(!is_renaming(&view, &visual));
    assert_eq!(listed_names(&view, &visual), ["Alpha"]);
    assert_eq!(stored_sessions()[0].name, "Alpha");
}

#[gpui::test]
async fn an_empty_name_is_refused_and_the_rename_stays_open(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    begin_rename_by_double_click(&view, &mut visual, &ids[0]);
    replace_edited_text(&mut visual, "   ");
    let row = leak(row_selector(&ids[0]));
    let before = bounds_of(&mut visual, row);
    keys(&mut visual, "enter");

    assert_eq!(bounds_of(&mut visual, row), before);
    assert!(rendered(&mut visual, "sidebar-error").is_some());
    assert!(is_renaming(&view, &visual));
    let error = view.read_with(&visual, |view, cx| {
        view.sidebar().read(cx).error().map(str::to_owned)
    });
    assert!(error.is_some_and(|message| message.contains("empty")));
    assert_eq!(stored_sessions()[0].name, "Alpha");
}

fn menu_session(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    view.read_with(visual, |view, cx| {
        view.sidebar().read(cx).menu_session(cx).map(str::to_owned)
    })
}

/// Opens "First", "Second" and "Third", of which the last is listed first and open, and puts
/// the focus on the second row listed.
fn open_with_a_focused_row(
    cx: &mut TestAppContext,
) -> (Entity<AppView>, VisualTestContext, Vec<String>) {
    let (startup, ids) = seeded_startup(&[("First", 0), ("Second", 0), ("Third", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    activate_window(&mut visual);
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "down down");
    (view, visual, ids)
}

#[gpui::test]
async fn the_new_item_key_in_the_session_list_opens_the_new_chat_wizard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _ids) = open_with_a_focused_row(cx);
    allow_library_reads(&visual);

    keys(&mut visual, NEW_ITEM_KEYS);

    wait_until(&mut visual, |visual| wizard_is_offered(&view, visual));
    assert_eq!(stored_sessions().len(), 3, "nothing is stored yet");
}

#[gpui::test]
async fn the_new_item_key_in_an_empty_session_list_opens_the_new_chat_wizard(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    allow_library_reads(&visual);
    keys(&mut visual, PANE_FOCUS_KEYS[0]);

    keys(&mut visual, NEW_ITEM_KEYS);

    wait_until(&mut visual, |visual| wizard_is_offered(&view, visual));
}

#[gpui::test]
async fn shift_f10_and_the_menu_key_open_the_focused_rows_menu_at_the_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_a_focused_row(cx);
    let open = open_id(&view, &visual);

    for opener in ["shift-f10", "menu"] {
        keys(&mut visual, opener);

        assert_eq!(
            menu_session(&view, &visual).as_ref(),
            Some(&ids[1]),
            "{opener}"
        );
        let row = bounds_of(&mut visual, leak(row_selector(&ids[1])));
        let menu = bounds_of(&mut visual, ROW_MENU_SELECTOR);
        assert!(
            (menu.top() - row.top()).abs() < px(2.) && (menu.left() - row.left()).abs() < px(2.),
            "menu {menu:?}, row {row:?}"
        );

        keys(&mut visual, "escape");
        assert!(!menu_is_open(&mut visual));
        assert_eq!(menu_session(&view, &visual), None);
    }

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);

    assert!(is_renaming(&view, &visual), "the first entry is Rename");
    keys(&mut visual, "ctrl-a");
    visual.simulate_input("Renamed");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(listed_names(&view, &visual), ["Third", "Renamed", "First"]);
    assert_eq!(open_id(&view, &visual), open, "the menu opens no session");
}

#[gpui::test]
async fn delete_chosen_from_the_menu_asks_and_cancelling_returns_to_the_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_a_focused_row(cx);

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 2);

    assert!(dialog_open(&mut visual), "the second entry is Delete");
    assert!(!menu_is_open(&mut visual));
    keys(&mut visual, "escape");
    assert!(!dialog_open(&mut visual));
    assert_eq!(stored_sessions().len(), 3);
    keys(&mut visual, "f2");
    assert!(is_renaming(&view, &visual), "the row has the focus again");
    visual.simulate_input("Still second");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(stored_name(&ids[1]), "Still second");
}

#[gpui::test]
async fn right_click_opens_that_rows_menu_at_the_pointer_and_its_entries_click(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_a_focused_row(cx);
    let open = open_id(&view, &visual);
    keys(&mut visual, PANE_FOCUS_KEYS[2]);
    let position = bounds_of(&mut visual, leak(row_selector(&ids[0]))).center();

    right_click_at(&mut visual, position);

    assert_eq!(menu_session(&view, &visual).as_ref(), Some(&ids[0]));
    assert_eq!(
        open_id(&view, &visual),
        open,
        "right-click opens no session"
    );
    let menu = bounds_of(&mut visual, ROW_MENU_SELECTOR);
    assert!(
        (menu.top() - position.y).abs() < px(2.) && (menu.left() - position.x).abs() < px(2.),
        "menu {menu:?}, pointer {position:?}"
    );

    visual.simulate_click(
        point(menu.center().x, menu.top() + menu.size.height / 4.),
        Modifiers::none(),
    );
    visual.run_until_parked();

    assert!(!menu_is_open(&mut visual));
    assert!(is_renaming(&view, &visual), "clicking Rename renames");
    keys(&mut visual, "ctrl-a");
    visual.simulate_input("Clicked");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(stored_name(&ids[0]), "Clicked");
}

#[gpui::test]
async fn a_row_menu_closes_when_the_focus_leaves_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_with_a_focused_row(cx);
    keys(&mut visual, "shift-f10");
    assert!(menu_is_open(&mut visual));

    keys(&mut visual, PANE_FOCUS_KEYS[2]);

    assert!(!menu_is_open(&mut visual));
    assert_eq!(menu_session(&view, &visual), None);
}

#[gpui::test]
async fn a_row_menu_closes_when_its_row_goes_away(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, ids) = open_with_a_focused_row(cx);
    keys(&mut visual, "shift-f10");
    let sidebar = view.read_with(&visual, |view, _| view.sidebar().clone());

    sidebar.update(&mut visual, |sidebar, cx| {
        let remaining = sidebar
            .sessions()
            .iter()
            .filter(|session| session.id != ids[1])
            .cloned()
            .collect();
        sidebar.show(remaining, None, Default::default(), cx);
    });
    visual.run_until_parked();

    assert!(!menu_is_open(&mut visual));
    assert!(typing_goes_to_the_search_field(&view, &mut visual));
}

#[gpui::test]
async fn the_menu_keys_leave_the_rename_field_alone(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_with_a_focused_row(cx);
    keys(&mut visual, "f2");

    for opener in ["shift-f10", "menu"] {
        keys(&mut visual, opener);

        assert!(!menu_is_open(&mut visual), "{opener}");
        assert!(is_renaming(&view, &visual));
    }
}

fn delete_question(name: &str) -> FeedbackText {
    FeedbackText::Question {
        title: "Delete session",
        body: format!(
            "Delete the session \"{name}\"? Its messages are removed for good. This cannot be \
             undone."
        )
        .into(),
    }
}

#[gpui::test]
async fn delete_asks_first_and_cancelling_keeps_the_session(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    ask_to_delete(&view, &mut visual, &ids[0]);

    assert!(dialog_open(&mut visual));
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(shown.borrow().last(), Some(&delete_question("Alpha")));
    assert_eq!(
        stored_sessions().len(),
        2,
        "nothing is deleted before confirming"
    );

    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert_eq!(stored_sessions().len(), 2);
    assert_eq!(listed_names(&view, &visual), ["Beta", "Alpha"]);
}

#[gpui::test]
async fn a_delete_asked_by_key_starts_on_cancel_and_enter_does_not_confirm_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, ids) = open_with_a_focused_row(cx);

    keys(&mut visual, "delete");
    assert_eq!(shown.borrow().last(), Some(&delete_question("Second")));

    activate_focused(&mut visual);
    visual.run_until_parked();

    assert!(!dialog_open(&mut visual), "Enter pressed Cancel");
    assert_eq!(stored_sessions().len(), 3);

    keys(&mut visual, "delete");
    assert!(dialog_open(&mut visual), "the row has the focus again");
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    visual.run_until_parked();

    assert!(!dialog_open(&mut visual));
    assert_eq!(listed_names(&view, &visual), ["Third", "First"]);
    assert!(stored_sessions().iter().all(|summary| summary.id != ids[1]));
    keys(&mut visual, "delete");
    assert_eq!(
        shown.borrow().last(),
        Some(&delete_question("First")),
        "the focus moves to the row below the one that is gone"
    );
}

#[gpui::test]
async fn delete_session_confirmed_from_the_menu_removes_that_session(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual, _) = open_with_a_focused_row(cx);

    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 2);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(listed_names(&view, &visual), ["Third", "First"]);
    assert_eq!(stored_sessions().len(), 2);
    keys(&mut visual, "delete");
    assert_eq!(shown.borrow().last(), Some(&delete_question("First")));
}

#[gpui::test]
async fn confirming_a_delete_removes_the_session_and_opens_the_next(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));

    ask_to_delete(&view, &mut visual, &ids[1]);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert!(!dialog_open(&mut visual));
    assert_eq!(listed_names(&view, &visual), ["Alpha"]);
    let stored: Vec<String> = stored_sessions().into_iter().map(|s| s.name).collect();
    assert_eq!(stored, ["Alpha"]);
    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(ids[0].as_str())
    );

    ask_to_delete(&view, &mut visual, &ids[0]);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(stored_sessions(), Vec::new());
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(chat_shows(&view, &visual), None);
    assert_eq!(saved_config().window.last_session, None);
}

/// Opening one session and then another before the first has been read shows the second, even
/// though the first reading, of a long session, finishes last: it is dropped.
#[gpui::test]
async fn a_session_opened_after_another_stays_open_when_the_first_reading_finishes_last(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 3000), ("Beta", 0), ("Gamma", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    assert_eq!(open_id(&view, &visual), Some(ids[2].clone()));

    for id in [&ids[0], &ids[1]] {
        click_without_running_tasks(&mut visual, leak(row_selector(id)));
    }
    settle_stored_work(&mut visual);
    // A reading of Alpha that was not dropped would still be running on the runtime.
    std::thread::sleep(Duration::from_secs(3));
    visual.run_until_parked();

    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));
    assert_eq!(
        chat_shows(&view, &visual).map(|(name, _)| name),
        Some("Beta".to_owned())
    );
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(ids[1].as_str())
    );
}

#[gpui::test]
async fn the_last_open_session_is_reopened_after_a_restart(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 3), ("Beta", 0)]);
    let (window, view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    click_row(&mut visual, &ids[0]);
    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    close_app(window, view, visual, cx);

    let (view, visual) = relaunch(cx);

    assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
    assert_eq!(chat_shows(&view, &visual), Some(("Alpha".to_owned(), 3)));
}

#[gpui::test]
async fn a_remembered_session_that_cannot_open_stays_in_the_config(cx: &mut TestAppContext) {
    let data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 1), ("Beta", 0)]);
    std::fs::write(
        adamantine_config::config_path(),
        format!("[window]\nlast_session = \"{}\"\n", ids[0]),
    )
    .unwrap();
    rusqlite::Connection::open(data_dir.path().join("data.db"))
        .unwrap()
        .execute("UPDATE sessions SET model = x'00' WHERE id = ?1", [&ids[0]])
        .unwrap();

    let (view, visual) = open_visual_app_with_config(cx, saved_config(), startup);

    assert_eq!(listed_names(&view, &visual), ["Beta", "Alpha"]);
    assert_eq!(open_id(&view, &visual), None);
    assert_eq!(
        saved_config().window.last_session.as_deref(),
        Some(ids[0].as_str())
    );
}

#[gpui::test]
async fn a_remembered_session_that_is_gone_falls_back_to_the_most_recent(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (window, view) = open_app_with(cx, Config::default(), startup);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    click_row(&mut visual, &ids[0]);
    close_app(window, view, visual, cx);
    {
        let db = Database::open(&adamantine_config::data_dir().join("data.db"), None)
            .expect("the database opens");
        db.delete_session(&ids[0]).expect("session is deleted");
    }

    let (view, visual) = relaunch(cx);

    assert_eq!(open_id(&view, &visual), Some(ids[1].clone()));
}

#[gpui::test]
async fn sidebar_arrows_select_without_opening_and_enter_opens_the_focused_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("First session", 1), ("Second session", 2)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let ids = view.read_with(&visual, |view, cx| {
        view.sidebar()
            .read(cx)
            .sessions()
            .iter()
            .map(|s| s.id.clone())
            .collect::<Vec<_>>()
    });
    let originally_open = open_id(&view, &visual);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.simulate_keystrokes("down down");
    visual.run_until_parked();
    assert_eq!(open_id(&view, &visual), originally_open);
    activate_focused(&mut visual);
    assert_eq!(open_id(&view, &visual).as_deref(), Some(ids[1].as_str()));
    assert_typing_reaches_the_composer(&view, &mut visual);
}

#[gpui::test]
async fn a_click_on_a_row_puts_the_keyboard_in_the_composer(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 2), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);

    for opened in ["another session", "the open session"] {
        keys(&mut visual, PANE_FOCUS_KEYS[0]);
        click_row(&mut visual, &ids[0]);

        assert_eq!(open_id(&view, &visual), Some(ids[0].clone()));
        assert!(composer_focused(&view, &mut visual), "{opened}");
    }
}

#[gpui::test]
async fn keyboard_rename_keeps_focus_and_delete_asks_before_removing_the_session(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Original name", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[0]);
    visual.simulate_keystrokes("down f2");
    assert!(is_renaming(&view, &visual));
    visual.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    visual.simulate_input("Renamed session");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(listed_names(&view, &visual), ["Renamed session"]);
    assert!(!is_renaming(&view, &visual));
    visual.simulate_keystrokes("delete");
    visual.run_until_parked();
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(listed_names(&view, &visual), ["Renamed session"]);
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(listed_names(&view, &visual), ["Renamed session"]);
    keys(&mut visual, "delete");
    keys(&mut visual, "tab");
    activate_focused(&mut visual);
    visual.run_until_parked();
    assert!(listed_names(&view, &visual).is_empty());
    visual.simulate_keystrokes(PANE_FOCUS_KEYS[2]);
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert!(
            view.read(cx)
                .chat()
                .read(cx)
                .composer_focus(cx)
                .is_focused(window)
        );
    });
}

#[gpui::test]
async fn the_rename_field_is_outlined_in_the_titles_place_with_the_name_selected(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 2), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let row = bounds_of(&mut visual, leak(row_selector(&ids[0])));
    let title = bounds_of(&mut visual, leak(title_selector(&ids[0])));
    let next_row = bounds_of(&mut visual, leak(row_selector(&ids[1])));

    begin_rename_by_double_click(&view, &mut visual, &ids[0]);

    assert!(outlined(&mut visual, RENAME_INPUT_SELECTOR));
    let field = bounds_of(&mut visual, RENAME_INPUT_SELECTOR);
    let (border, tint_padding) = (px(1.), px(4.));
    assert_near(
        field.size.height - border * 2.,
        title.size.height.into(),
        "the height the name has",
    );
    assert_near(
        field.origin.y + border,
        title.origin.y.into(),
        "the name's top",
    );
    assert_near(
        field.origin.x + tint_padding,
        title.origin.x.into(),
        "where the name starts",
    );
    assert_near(
        field.size.width - tint_padding * 2.,
        title.size.width.into(),
        "the width the name has",
    );
    assert_eq!(
        bounds_of(&mut visual, leak(row_selector(&ids[0]))).size,
        row.size
    );
    assert_eq!(
        bounds_of(&mut visual, leak(row_selector(&ids[1]))).origin,
        next_row.origin
    );

    type_into_focus(&mut visual, "Gamma");
    press_enter(&mut visual);
    settle_stored_work(&mut visual);
    assert_eq!(stored_name(&ids[0]), "Gamma", "typing replaces the name");
}

/// Whether a quad outlined in the theme's ring colour is drawn over exactly `selector`.
fn outlined(visual: &mut VisualTestContext, selector: &'static str) -> bool {
    draw_again(visual);
    let element = bounds_of(visual, selector);
    visual.update(|window, cx| {
        let ring = Theme::global(cx).ring;
        let element = element.scale(window.scale_factor());
        window.painted_quads().into_iter().any(|quad| {
            quad.border_color == ring
                && quad.border_widths.top > ScaledPixels(0.)
                && quad.bounds == element
        })
    })
}

/// Deletes the focused row from the keyboard and confirms it.
fn delete_focused_row(visual: &mut VisualTestContext) {
    keys(visual, "delete");
    keys(visual, "tab");
    activate_focused(visual);
}

#[gpui::test]
async fn escape_from_a_rename_leaves_the_keyboard_on_the_renamed_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "down down f2");
    assert!(is_renaming(&view, &visual));

    keys(&mut visual, "escape");

    assert!(!is_renaming(&view, &visual));
    assert!(outlined(&mut visual, leak(row_selector(&ids[0]))));
    assert!(!outlined(&mut visual, SIDEBAR_SELECTOR));
}

#[gpui::test]
async fn deleting_from_the_keyboard_moves_it_to_the_neighbouring_row_then_the_search_field(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("First", 0), ("Second", 0), ("Third", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    keys(&mut visual, PANE_FOCUS_KEYS[0]);
    keys(&mut visual, "down down");

    delete_focused_row(&mut visual);

    assert_eq!(listed_names(&view, &visual), ["Third", "First"]);
    assert!(
        outlined(&mut visual, leak(row_selector(&ids[0]))),
        "the row below"
    );
    assert!(!outlined(&mut visual, SIDEBAR_SELECTOR));

    delete_focused_row(&mut visual);

    assert_eq!(listed_names(&view, &visual), ["Third"]);
    assert!(
        outlined(&mut visual, leak(row_selector(&ids[2]))),
        "the row above, as there is none below"
    );

    delete_focused_row(&mut visual);

    assert!(listed_names(&view, &visual).is_empty());
    assert!(typing_goes_to_the_search_field(&view, &mut visual));
}

/// Swaps in an empty sidebar behind the window's back, which only a sidebar drawn again shows.
fn empty_undrawn_sidebar(sidebar: &Entity<Sidebar>, visual: &mut VisualTestContext) {
    sidebar.update_in(visual, |sidebar, window, cx| {
        *sidebar = Sidebar::new(window, cx);
    });
}

#[gpui::test]
async fn a_change_in_the_chat_alone_does_not_draw_the_sidebar_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 1)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let row = leak(row_selector(&ids[0]));
    let (chat, sidebar) = view.read_with(&visual, |view, _| {
        (view.chat().clone(), view.sidebar().clone())
    });
    empty_undrawn_sidebar(&sidebar, &mut visual);

    chat.update(&mut visual, |_, cx| cx.notify());
    visual.run_until_parked();
    assert!(rendered(&mut visual, row).is_some());

    sidebar.update(&mut visual, |_, cx| cx.notify());
    visual.run_until_parked();
    assert!(rendered(&mut visual, row).is_none());
}

#[gpui::test]
async fn a_screen_reader_keeps_the_session_rows_while_only_the_chat_changes(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = seeded_startup(&[("Alpha", 1), ("Beta", 1)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    visual.simulate_accessibility_activation();
    draw_again(&mut visual);
    let chat = view.read_with(&visual, |view, _| view.chat().clone());

    chat.update(&mut visual, |_, cx| cx.notify());
    visual.run_until_parked();

    let spoken = visual
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("the accessibility tree is built");
    assert!(
        spoken.contains("Alpha") && spoken.contains("Beta"),
        "{spoken}"
    );
}
