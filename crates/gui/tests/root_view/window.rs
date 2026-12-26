//! The window itself: title, bundled fonts, backend status, pane layout, theme,
//! config saving and the ways to quit.

use std::ops::ControlFlow;
#[cfg(target_os = "linux")]
use std::sync::Arc;
use std::time::Duration;

use adamantine_app::data_operation::DataOperation;
use adamantine_app::sessions_store::create_session;
use adamantine_app::settings::Environment;
use adamantine_core::config::{Config, ThemeChoice};
use adamantine_gui::app_view::{
    BackendState, FEEDBACK_CLOSE_SELECTOR, FEEDBACK_MESSAGE_SELECTOR, FEEDBACK_TOAST_SELECTOR,
    MACROS_MIGRATED_SELECTOR, ModelStatus, Quit, REMEMBERED_DEVICE_SETTINGS_SELECTOR,
    TOGGLE_SIDEBAR_KEYS, TOGGLE_SIDEBAR_SELECTOR, ToggleSidebar, WORDMARK_SELECTOR,
};
use adamantine_gui::chat_view::{SEND_SELECTOR, START_CHARACTER_SELECTOR};
use adamantine_gui::confirm::UNSAVED_DISCARD_SELECTOR;
use adamantine_gui::keyboard::PANE_FOCUS_KEYS;
use adamantine_gui::panes::{CHAT_SELECTOR, SIDEBAR_SELECTOR};
use adamantine_gui::sidebar::{
    LIBRARY_BUTTON_SELECTOR, NEW_CHAT_SELECTOR, SEARCH_FIELD_SELECTOR, SETTINGS_BUTTON_SELECTOR,
};
#[cfg(target_os = "linux")]
use adamantine_gui::startup::init;
use adamantine_gui::startup::{
    APP_ID, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, WINDOW_TITLE, answer_quit_signal, set_app_menu,
    window_options,
};
#[cfg(target_os = "linux")]
use gpui::{Decorations, Tiling};
use gpui::{
    Focusable as _, Modifiers, MouseButton, OwnedMenuItem, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, point, px, size,
};
use gpui_component::{Theme, ThemeMode as ToolkitThemeMode};
use tokio::runtime::Runtime;
use wiremock::MockServer;

use crate::late_answers::open_app_with_settings_toast;
use crate::support::*;

#[gpui::test]
async fn root_view_reflects_mocked_backend(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = start_mock_backend(&runtime);
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();

    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());

    wait_until(&mut visual, |visual| {
        backend(&view, visual)
            == BackendState {
                model: ModelStatus::Ready(MOCK_MODEL.to_owned()),
                context_size: Some(MOCK_CONTEXT_SIZE),
            }
    });
}

#[gpui::test]
async fn a_backend_that_answers_the_model_request_with_not_found_is_reported_as_failed(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    cx.executor().allow_parking();
    let _data_dir = isolated_data_dir();

    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());

    wait_until(&mut visual, |visual| {
        matches!(backend(&view, visual).model, ModelStatus::Failed(_))
    });
    let state = backend(&view, &visual);
    let ModelStatus::Failed(reason) = &state.model else {
        panic!("the model probe did not fail: {state:?}");
    };
    assert!(reason.contains("404"), "{reason}");
    assert_eq!(state.context_size, None);
}

#[gpui::test]
fn window_declares_title_and_app_id(cx: &mut TestAppContext) {
    let options = cx.update(|cx| window_options(&Config::default().window, cx));
    assert_eq!(options.app_id.as_deref(), Some(APP_ID));
    assert_eq!(APP_ID, "dev.wsquarepa.Adamantine");
    let title = options.titlebar.and_then(|titlebar| titlebar.title);
    assert_eq!(title.as_deref(), Some(WINDOW_TITLE));
    assert_eq!(WINDOW_TITLE, "Adamantine Chat");
}

/// GPUI's test platform shapes no text, so this builds its context on the text system the Linux
/// app draws with. It holds no system fonts, so only a bundled face can answer.
#[cfg(target_os = "linux")]
#[test]
fn text_at_weights_400_500_600_and_700_is_shaped_by_four_different_bundled_faces() {
    let platform_text = gpui_renderer_wgpu::CosmicTextSystem::new_without_system_fonts("Noto Sans");
    let mut cx = gpui::HeadlessAppContext::new(Arc::new(platform_text));
    cx.update(|cx| init(cx).expect("GUI initialises"));
    let text_system = gpui::WindowTextSystem::new(Arc::clone(cx.text_system()));

    let shaped = [
        gpui::FontWeight::NORMAL,
        gpui::FontWeight::MEDIUM,
        gpui::FontWeight::SEMIBOLD,
        gpui::FontWeight::BOLD,
    ]
    .map(|weight| {
        let text = gpui::SharedString::from("Medium and SemiBold differ");
        let run = gpui::TextRun {
            len: text.len(),
            font: gpui::Font {
                weight,
                ..gpui::font("Noto Sans")
            },
            ..Default::default()
        };
        let line = text_system.shape_line(text, px(16.), &[run], None);
        let [face] = line.runs.as_slice() else {
            panic!("one face shapes the line at {weight:?}: {:?}", line.runs);
        };
        (face.font_id, line.width)
    });

    let faces: std::collections::HashSet<_> = shaped.iter().map(|(face, _)| *face).collect();
    assert_eq!(faces.len(), shaped.len(), "{shaped:?}");
    // Each heavier face of Noto Sans is wider, so no weight was given another's face.
    assert!(
        shaped.windows(2).all(|pair| pair[0].1 < pair[1].1),
        "{shaped:?}"
    );
}

#[gpui::test]
async fn the_sidebar_and_chat_fill_the_window_left_to_right(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_visual_app(cx, Config::default());

    let sidebar = rendered(&mut visual, SIDEBAR_SELECTOR).expect("the sidebar renders");
    let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    let window = visual.update(|window, _| window.viewport_size());

    assert!(sidebar.origin.x < chat.origin.x);
    assert_eq!(sidebar.size.width, px(260.));
    assert_eq!(chat.right(), window.width);
}

#[gpui::test]
async fn the_narrowest_window_keeps_the_chat_and_send_on_screen(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view, mut visual) = open_visual_app(cx, Config::default());

    // A floating Linux window uses 20 px on each side for its shadow.
    for frame in [0., 40.] {
        visual.simulate_resize(size(
            px(MIN_WINDOW_WIDTH - frame),
            px(MIN_WINDOW_HEIGHT - frame),
        ));
        visual.run_until_parked();

        let window = visual.update(|window, _| window.viewport_size());
        let sidebar = rendered(&mut visual, SIDEBAR_SELECTOR).expect("the sidebar renders");
        let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
        let send = rendered(&mut visual, SEND_SELECTOR).expect("Send renders");
        assert_eq!(chat.right(), window.width);
        assert!(
            chat.size.width >= px(320.),
            "the chat keeps its minimum width"
        );
        assert!(send.right() <= window.width, "Send is on screen");
        assert!(sidebar.size.width < px(260.));
    }
    visual.simulate_resize(size(px(1000.), px(700.)));
    visual.run_until_parked();

    let sidebar = rendered(&mut visual, SIDEBAR_SELECTOR).expect("the sidebar renders");
    assert_eq!(sidebar.size.width, px(260.), "the saved width comes back");
}

#[gpui::test]
async fn a_notification_leaves_the_sidebar_free_in_a_narrow_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _) = open_app_with_settings_toast(cx, |db| {
        create_session(db).expect("a session is created");
    });
    let session = open_id(&view, &visual).expect("a session is open");
    advance_feedback_clock(&visual, Duration::from_secs(1));

    for window in [NARROWEST, (600., MIN_WINDOW_HEIGHT)] {
        resize(&mut visual, window);
        click_row(&mut visual, &session);
        assert_eq!(open_id(&view, &visual).as_ref(), Some(&session));

        let chat = bounds_of(&mut visual, CHAT_SELECTOR);
        for button in [FEEDBACK_CLOSE_SELECTOR, REMEMBERED_DEVICE_SETTINGS_SELECTOR] {
            let button = bounds_of(&mut visual, button);
            assert_eq!(button.intersect(&chat), button, "{chat:?}");
        }
        let card = bounds_of(&mut visual, FEEDBACK_TOAST_SELECTOR);
        let new_chat = bounds_of(&mut visual, NEW_CHAT_SELECTOR);
        assert!(!card.intersects(&new_chat), "{card:?}, {new_chat:?}");
        click(&mut visual, NEW_CHAT_SELECTOR);
        assert_eq!(open_id(&view, &visual), None, "the start screen opens");
    }
}

#[gpui::test]
async fn a_notification_with_a_long_text_keeps_its_button_in_a_low_window(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    let macros = "[macros]\none = \"Say {{1}}\"\ntwo = \"Say {{1}}\"\nthree = \"Say {{1}}\"\n";
    std::fs::write(adamantine_config::config_path(), macros).expect("the config is written");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    wait_for_layout(&view, &mut visual);
    advance_feedback_clock(&visual, Duration::from_secs(1));

    resize(&mut visual, (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT));

    let card = bounds_of(&mut visual, FEEDBACK_TOAST_SELECTOR);
    let button = bounds_of(&mut visual, MACROS_MIGRATED_SELECTOR);
    assert!(card.bottom() < px(MIN_WINDOW_HEIGHT), "{card:?}");
    assert_eq!(button.intersect(&card), button, "{card:?}");
    let text = |visual: &mut VisualTestContext| bounds_of(visual, FEEDBACK_MESSAGE_SELECTOR);
    assert!(text(&mut visual).bottom() > button.top());
    visual.simulate_event(ScrollEvent {
        position: card.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-10_000.))),
        ..Default::default()
    });
    visual.run_until_parked();
    assert!(text(&mut visual).bottom() <= button.top());
    assert_eq!(bounds_of(&mut visual, MACROS_MIGRATED_SELECTOR), button);

    let scrolled = text(&mut visual);
    // The notification's close button is the last tab stop of the window.
    visual.update(|window, cx| {
        window.blur(cx);
        window.focus_prev(cx);
    });
    keys(&mut visual, "pageup");
    assert!(text(&mut visual).top() > scrolled.top());
}

#[gpui::test]
async fn collapsing_the_sidebar_hides_it_and_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, view, mut visual) = open_visual_app(cx, Config::default());
    let chat_before = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");

    visual.dispatch_action(ToggleSidebar);
    settle_config_writes(&mut visual);

    assert!(view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);
    let chat_after = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
    assert!(chat_after.size.width > chat_before.size.width);
    assert!(saved_config().window.sidebar_collapsed);

    visual.dispatch_action(ToggleSidebar);
    settle_config_writes(&mut visual);

    assert!(!view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
    assert!(!saved_config().window.sidebar_collapsed);
}

#[gpui::test]
async fn the_sidebar_toggle_is_bound_to_a_key(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());

    cx.simulate_keystrokes(window.into(), TOGGLE_SIDEBAR_KEYS);
    assert!(view.read_with(cx, |view, cx| view.sidebar_collapsed(cx)));
}

#[gpui::test]
async fn a_saved_collapsed_sidebar_is_restored_on_launch(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.window.sidebar_collapsed = true;

    let (_window, view, mut visual) = open_visual_app(cx, config);

    assert!(view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
    assert_eq!(rendered(&mut visual, SIDEBAR_SELECTOR), None);
    assert!(rendered(&mut visual, CHAT_SELECTOR).is_some());
}

#[gpui::test]
async fn resizing_the_window_saves_the_geometry_once_it_settles(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app(cx, Config::default());

    cx.simulate_window_resize(window.into(), size(px(1000.), px(700.)));
    cx.simulate_window_resize(window.into(), size(px(1100.), px(720.)));
    assert!(
        !adamantine_config::config_path().exists(),
        "geometry is written after the debounce, not on every resize"
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    settle_config_writes(cx);

    let saved = saved_config().window;
    assert_eq!((saved.width, saved.height), (1100.0, 720.0));
}

#[gpui::test]
async fn dragging_a_divider_saves_the_pane_width(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, _view, mut cx) = open_visual_app(cx, Config::default());
    let divider = point(px(260.), px(300.));

    cx.simulate_mouse_down(divider, MouseButton::Left, Modifiers::none());
    for x in [270., 300., 330.] {
        cx.simulate_mouse_move(point(px(x), px(300.)), MouseButton::Left, Modifiers::none());
    }
    cx.simulate_mouse_up(
        point(px(330.), px(300.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    settle_config_writes(&mut cx);

    assert_eq!(saved_config().window.sidebar_width, 330.0);
}

fn active_theme(cx: &mut TestAppContext) -> ToolkitThemeMode {
    cx.update(|cx| Theme::global(cx).mode)
}

#[gpui::test]
async fn switching_the_theme_switches_the_active_theme_and_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, view) = open_app(cx, Config::default());

    set_theme(cx, &view, ThemeChoice::Dark);
    assert_eq!(active_theme(cx), ToolkitThemeMode::Dark);
    assert_eq!(saved_config().appearance.theme, ThemeChoice::Dark);

    set_theme(cx, &view, ThemeChoice::Light);
    assert_eq!(active_theme(cx), ToolkitThemeMode::Light);
    assert_eq!(saved_config().appearance.theme, ThemeChoice::Light);
}

#[gpui::test]
async fn saved_theme_is_applied_on_launch(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = ThemeChoice::Dark;

    let (_window, _view) = open_app(cx, config);

    assert_eq!(active_theme(cx), ToolkitThemeMode::Dark);
}

#[gpui::test]
async fn the_default_theme_adopts_the_window_appearance(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, view) = open_app(cx, Config::default());
    set_theme(cx, &view, ThemeChoice::Dark);

    set_theme(cx, &view, ThemeChoice::Default);

    // The headless platform's windows report a light appearance.
    assert_eq!(active_theme(cx), ToolkitThemeMode::Light);
    assert_eq!(saved_config().appearance.theme, ThemeChoice::Default);
}

const HAND_EDITED_API_URL: &str = "http://hand-edited.test/v1";

fn hand_edit_api_url() {
    std::fs::write(
        adamantine_config::config_path(),
        format!("api_url = \"{HAND_EDITED_API_URL}\"\n"),
    )
    .expect("config.toml is writable");
}

#[gpui::test]
async fn saving_a_pane_toggle_keeps_edits_made_to_other_sections_while_running(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app(cx, Config::default());
    hand_edit_api_url();

    cx.dispatch_action(window.into(), ToggleSidebar);
    settle_config_writes(cx);

    let saved = saved_config();
    assert!(saved.window.sidebar_collapsed);
    assert_eq!(saved.api_url.as_deref(), Some(HAND_EDITED_API_URL));
}

#[gpui::test]
async fn saving_geometry_keeps_edits_made_to_other_sections_while_running(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app(cx, Config::default());
    hand_edit_api_url();

    cx.simulate_window_resize(window.into(), size(px(1000.), px(700.)));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    settle_config_writes(cx);

    let saved = saved_config();
    assert_eq!(saved.window.width, 1000.0);
    assert_eq!(saved.api_url.as_deref(), Some(HAND_EDITED_API_URL));
}

#[gpui::test]
async fn a_config_file_broken_while_running_is_not_overwritten(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());
    let broken = "tls_skip_verify = nope\n";
    std::fs::write(adamantine_config::config_path(), broken).expect("config.toml is writable");

    cx.dispatch_action(window.into(), ToggleSidebar);
    settle_config_writes(cx);

    assert!(view.read_with(cx, |view, cx| view.sidebar_collapsed(cx)));
    assert_eq!(
        std::fs::read_to_string(adamantine_config::config_path()).expect("config.toml is readable"),
        broken
    );
}

#[gpui::test]
async fn a_quit_signal_closes_through_the_app_view_without_asking_about_a_draft(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (window, view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    show_presets(&mut visual);
    edit_from_list(&mut visual, creative);
    type_into_focus(&mut visual, "!");
    toggle_sidebar(&view, &mut visual);

    let answered = cx.update(|cx| answer_quit_signal(window, cx));

    assert_eq!(answered, ControlFlow::Continue(()));
    // The window closes once the backup taken on closing is written, on the tokio runtime. The
    // test platform's quit does nothing, so only the app view's own way out closes it.
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert!(saved_config().window.sidebar_collapsed);
    assert_eq!(stored_preset(creative).name, "Creative");
}

#[gpui::test]
async fn the_menus_quit_asks_about_a_draft_then_backs_up_and_closes_the_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, _, creative) = startup_with_preset();
    let (window, _view, mut visual) = open_library(cx, startup, WIDE_WINDOW);
    cx.update(|cx| set_app_menu(cx, window));
    show_presets(&mut visual);
    edit_from_list(&mut visual, creative);
    type_into_focus(&mut visual, "!");
    let menus = cx.update(|cx| cx.get_menus()).expect("the app has a menu");
    let quit = menus
        .iter()
        .flat_map(|menu| &menu.items)
        .find_map(|item| match item {
            OwnedMenuItem::Action { name, action, .. } if name == "Quit Adamantine Chat" => {
                Some(action.boxed_clone())
            }
            _ => None,
        })
        .expect("the menu has Quit");

    cx.update(|cx| cx.dispatch_action(quit.as_ref()));
    visual.run_until_parked();
    assert!(guard_open(&mut visual));
    let backups = adamantine_config::data_dir()
        .join("backups")
        .join("index.json");
    assert!(!backups.exists(), "nothing has closed yet");
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);

    // The test platform's quit does nothing, so only the close flow closes the window.
    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert!(backups.exists());
    assert_eq!(stored_preset(creative).name, "Creative");
}

#[gpui::test]
async fn the_menus_quit_closes_a_window_that_is_not_active(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, _view, mut visual) = open_visual_app(cx, Config::default());
    cx.update(|cx| set_app_menu(cx, window));
    visual.deactivate_window();
    assert_eq!(cx.update(|cx| cx.active_window()), None);

    cx.update(|cx| cx.dispatch_action(&Quit));

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
}

/// On macOS a held Cmd+Q asks to quit again with each repeat of the key.
#[gpui::test]
async fn only_a_quit_without_the_platform_key_gives_up_the_closing_backup(cx: &mut TestAppContext) {
    for key_released in [false, true] {
        let _data_dir = isolated_data_dir();
        let (window, view) = open_app_with(cx, Config::default(), plaintext_startup());
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        settle_stored_work(&mut visual);
        cx.update(|cx| set_app_menu(cx, window));
        let running = view
            .read_with(&visual, |view, _| {
                view.data_operations().begin(DataOperation::RebuildIndex)
            })
            .expect("nothing else runs");
        visual.simulate_modifiers_change(Modifiers::command());

        for _ in 0..2 {
            cx.update(|cx| cx.dispatch_action(&Quit));
            visual.run_until_parked();
        }

        assert_eq!(cx.update(|cx| cx.windows().len()), 1);
        if key_released {
            visual.simulate_modifiers_change(Modifiers::none());
            cx.update(|cx| cx.dispatch_action(&Quit));
            visual.run_until_parked();
            assert!(
                cx.update(|cx| cx.windows().is_empty()),
                "Quit chosen with the pointer closes at once"
            );
        }
        drop(running);
        if !key_released {
            wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
            assert_eq!(indexed_points_newest_first().len(), 1);
        }
    }
}

#[gpui::test]
async fn a_quit_from_the_platform_saves_a_geometry_change_still_waiting_to_be_written(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app(cx, Config::default());
    cx.simulate_window_resize(window.into(), size(px(1000.), px(700.)));
    assert!(!adamantine_config::config_path().exists());

    cx.quit();

    let saved = saved_config().window;
    assert_eq!((saved.width, saved.height), (1000.0, 700.0));
}

/// The size a window opens with does not count the shadow it draws around itself.
#[cfg(target_os = "linux")]
#[gpui::test]
async fn the_saved_geometry_leaves_out_the_shadow_on_the_sides_that_have_one(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app(cx, Config::default());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let origin = visual.update(|window, _| window.bounds().origin);
    let left_tiled = Tiling {
        left: true,
        ..Tiling::default()
    };

    for (tiling, outer, inner) in [
        (Tiling::default(), 1240., 1200.),
        (left_tiled, 1340., 1320.),
    ] {
        cx.simulate_window_decorations_change(window.into(), Decorations::Client { tiling });
        draw_again(&mut visual);
        cx.simulate_window_resize(window.into(), size(px(outer), px(840.)));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        settle_config_writes(cx);

        let saved = saved_config().window;
        assert_eq!((saved.width, saved.height), (inner, 800.));
        assert_eq!(
            (saved.x, saved.y),
            (Some(origin.x.as_f32()), Some(origin.y.as_f32())),
            "the next launch opens the outer edge where this one had it"
        );
    }
}

#[cfg(target_os = "linux")]
#[gpui::test]
async fn a_window_opens_at_the_saved_size_without_counting_its_shadow(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, _view, mut visual) = open_visual_app(cx, Config::default());
    cx.simulate_window_decorations_change(
        window.into(),
        Decorations::Client {
            tiling: Tiling::default(),
        },
    );

    draw_next_frame(&mut visual);

    let outer = visual.update(|window, _| window.bounds().size);
    assert_eq!(outer, size(px(1240.), px(840.)));
}

#[gpui::test]
async fn a_quit_signal_for_a_window_that_is_gone_ends_the_watch(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view, visual) = open_visual_app(cx, Config::default());
    close_app(window, view, visual, cx);

    let answered = cx.update(|cx| answer_quit_signal(window, cx));

    assert_eq!(answered, ControlFlow::Break(()));
}

#[gpui::test]
async fn pane_shortcuts_move_focus_and_expand_collapsed_panes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.window.sidebar_collapsed = true;
    let (view, mut visual) = open_visual_app_with_config(cx, config, plaintext_startup());
    for (index, key) in PANE_FOCUS_KEYS.into_iter().enumerate() {
        let before = visual.update(|window, cx| window.focused(cx));
        visual.simulate_keystrokes(key);
        visual.run_until_parked();
        let after = visual.update(|window, cx| window.focused(cx));
        assert_ne!(before, after, "{key} must move focus to its pane");
        visual.update(|window, cx| {
            let view = view.read(cx);
            let focused = match index {
                // The sidebar hands the keyboard on to its search field, inside it.
                0 => view
                    .sidebar()
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx),
                1 => view.chat().read(cx).focus_handle(cx).is_focused(window),
                2 => view.chat().read(cx).composer_focus(cx).is_focused(window),
                _ => unreachable!(),
            };
            assert!(focused, "{key} must focus the requested pane");
        });
    }
    assert!(!view.read_with(&visual, |view, cx| view.sidebar_collapsed(cx)));
    assert!(rendered(&mut visual, SIDEBAR_SELECTOR).is_some());
}

/// Runs `open`, waits for the modal it asks for and closes that with Escape.
fn open_and_close_a_modal(
    visual: &mut VisualTestContext,
    open: impl FnOnce(&mut VisualTestContext),
) {
    allow_library_reads(visual);
    open(visual);
    wait_until(visual, dialog_open);
    keys(visual, "escape");
    assert!(!dialog_open(visual));
}

#[gpui::test]
async fn closing_a_modal_opened_by_mouse_puts_the_keyboard_in_the_composer_or_a_field_typed_in(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (startup, ids) = seeded_startup(&[("Alpha", 0), ("Beta", 0)]);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let searched = |visual: &VisualTestContext| {
        view.read_with(visual, |view, cx| {
            view.sidebar().read(cx).query().to_owned()
        })
    };

    for button in [
        SETTINGS_BUTTON_SELECTOR,
        LIBRARY_BUTTON_SELECTOR,
        START_CHARACTER_SELECTOR,
    ] {
        click_row(&mut visual, &ids[0]);
        if button == START_CHARACTER_SELECTOR {
            press_new_chat_button(&mut visual);
        }
        open_and_close_a_modal(&mut visual, |visual| click(visual, button));
        assert_typing_reaches_the_composer(&view, &mut visual);

        click(&mut visual, SEARCH_FIELD_SELECTOR);
        open_and_close_a_modal(&mut visual, |visual| click(visual, button));
        type_text(&mut visual, "a");
        assert_eq!(searched(&visual), "a", "{button}");
        keys(&mut visual, "backspace");
    }
}

#[gpui::test]
async fn the_window_draws_no_ring_around_itself_while_nothing_inside_has_the_focus(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    // At startup the focus rests on the app's root.
    let (_window, _view, mut visual) = open_visual_app(cx, Config::default());
    let ring = visual.update(|_, cx| Theme::global(cx).ring);

    let rings_around_the_window = visual.update(|window, _| {
        let viewport = gpui::Bounds::new(gpui::Point::default(), window.viewport_size())
            .scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.border_color == ring && quad.bounds == viewport)
            .count()
    });

    assert_eq!(rings_around_the_window, 0);
}

#[gpui::test]
fn window_options_hide_the_os_title_bar_and_ask_for_client_decorations(cx: &mut TestAppContext) {
    let options = cx.update(|cx| window_options(&Config::default().window, cx));
    let titlebar = options.titlebar.expect("the window declares its title bar");
    assert!(titlebar.appears_transparent);
    assert!(options.app_owns_titlebar_drag);
    assert_eq!(
        options.window_decorations,
        Some(gpui::WindowDecorations::Client)
    );
}

#[gpui::test]
async fn the_title_bar_shows_the_wordmark_but_no_sidebar_toggle_on_the_first_run_screen(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, first_run_startup());
    first_run_screen(&view, &visual);

    assert!(rendered(&mut visual, WORDMARK_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, TOGGLE_SIDEBAR_SELECTOR), None);
}

#[gpui::test]
async fn the_title_bar_shows_the_wordmark_but_no_sidebar_toggle_on_the_unlock_screen(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, encrypted_dir_startup());
    unlock_screen(&view, &visual);

    assert!(rendered(&mut visual, WORDMARK_SELECTOR).is_some());
    assert_eq!(rendered(&mut visual, TOGGLE_SIDEBAR_SELECTOR), None);
}

/// The Close control of a client-decorated Linux window takes the path the OS's close request
/// takes, which writes the closing backup, instead of removing the window outright.
#[cfg(target_os = "linux")]
#[gpui::test]
async fn the_close_control_closes_through_the_close_guard(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, _view) = open_app_with(cx, Config::default(), plaintext_startup());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    settle_stored_work(&mut visual);
    cx.simulate_window_decorations_change(
        window.into(),
        Decorations::Client {
            tiling: Tiling::default(),
        },
    );
    draw_again(&mut visual);
    let sidebar = bounds_of(&mut visual, SIDEBAR_SELECTOR);
    let chat = bounds_of(&mut visual, CHAT_SELECTOR);
    let backups = adamantine_config::data_dir()
        .join("backups")
        .join("index.json");
    assert!(!backups.exists());

    let control = point(chat.right() - px(17.), sidebar.top() - px(17.));
    visual.simulate_click(control, Modifiers::none());

    wait_until(&mut visual, |_| cx.update(|cx| cx.windows().is_empty()));
    assert!(backups.exists(), "the close went through the close backup");
}
