//! The Settings dialog: its sections and search, general settings, the connection and
//! authentication.

use std::cell::RefCell;
use std::time::Duration;

use adamantine_app::data_operation::DataOperation;
use adamantine_app::probes::ConnectionReport;
use adamantine_app::settings::{Environment, NumberSetting, PromptKind, SettingChange};
use adamantine_core::config::{
    Auth, AuthKind, ChatWidth, Config, FilesConfig, SummarizationConfig, ThemeChoice,
};
use adamantine_core::preset::PresetKind;
use adamantine_core::preset::{
    DEEPSEEK_REASONING_PRESET_ID, DEFAULT_CONTEXT_PRESET_ID, DEFAULT_INSTRUCT_PRESET_ID,
    InstructPreset, OFF_REASONING_PRESET_ID, builtin_instruct_presets,
};
use adamantine_core::session::Role;
use adamantine_gui::app_view::{
    ATTACH_FILES_KEYS, AppView, CLOSE_WITHOUT_BACKUP_SELECTOR, FEEDBACK_CLOSE_SELECTOR,
    FEEDBACK_DETAILS_SELECTOR, FeedbackText, ModelStatus, OPEN_SETTINGS_KEYS,
};
use adamantine_gui::chat_view::{ATTACH_SELECTOR, DOCK_SELECTOR};
use adamantine_gui::confirm::{CONFIRM_ACCEPT_SELECTOR, CONFIRM_CANCEL_SELECTOR};
use adamantine_gui::keyboard::PANE_FOCUS_KEYS;
use adamantine_gui::library::context_editor::ContextEditor;
use adamantine_gui::library::editor::{
    EDITOR_CANCEL_SELECTOR, EDITOR_NAME_SELECTOR, EDITOR_SAVE_SELECTOR,
};
use adamantine_gui::library::instruct_editor::InstructEditor;
use adamantine_gui::library::persona_editor::PersonaEditor;
use adamantine_gui::library::reasoning_editor::ReasoningEditor;
use adamantine_gui::panes::CHAT_SELECTOR;
use adamantine_gui::settings_modal::{
    BACK_UP_NOW_SELECTOR, BACKUPS_ENABLED_SELECTOR, BREADCRUMB_SELECTOR, CHAT_WIDTH_SELECTOR,
    CLOSE_SELECTOR, CONDENSING_ENABLED_SELECTOR, ConnectionTest, DEFAULT_PERSONA_EDIT_SELECTOR,
    DEFAULT_PERSONA_MARKER_SELECTOR, DEFAULT_PERSONA_SELECTOR, EMPTY_SEARCH_SELECTOR,
    FILES_ENABLED_SELECTOR, FORGET_DISMISSED_TEMPLATES_SELECTOR, Field, NAV_SELECTOR,
    RAIL_SELECTOR, REBUILD_INDEX_SELECTOR, Row, SEARCH_SELECTOR, SEND_WITH_ENTER_SELECTOR,
    SERVER_TEMPLATE_MATCH_SELECTOR, SETTINGS_SELECTOR, SUMMARY_API_URL_SELECTOR, Section,
    TEST_CONNECTION_SELECTOR, THEME_SELECT_EDIT_SELECTOR, THEME_SELECTOR, TLS_SELECTOR,
    chat_width_option_selector, default_persona_option_selector, number_selector,
    option_title_selector, preset_edit_selector, preset_option_selector, preset_select_selector,
    prompt_expand_selector, prompt_reset_selector, prompt_selector, section_selector,
    settings_description_selector, settings_note_selector, settings_row_selector,
    settings_status_details_selector, settings_status_selector, theme_option_selector,
};
use adamantine_gui::sidebar::{SEARCH_FIELD_SELECTOR, SETTINGS_BUTTON_SELECTOR};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use adamantine_protocol::client::ApiClient;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px, size};
use gpui_component::{Theme, ThemeMode as ToolkitThemeMode};
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use wiremock::matchers::{basic_auth, header, method, path, query_param};
use wiremock::{Match, Mock, MockServer, ResponseTemplate};

use crate::fake_servers::*;
use crate::support::*;

/// What the row itself says of a refused text.
fn refusal_in_row(view: &Entity<AppView>, visual: &VisualTestContext, row: Row) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        settings.refusal_in_row(row).map(str::to_owned)
    })
}

fn current_client(view: &Entity<AppView>, visual: &VisualTestContext) -> ApiClient {
    view.read_with(visual, |view, cx| {
        view.client(cx).cloned().expect("a client is built")
    })
}

#[gpui::test]
async fn the_gear_opens_settings_over_the_panes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    assert_eq!(rendered(&mut visual, SETTINGS_SELECTOR), None);

    click(&mut visual, SETTINGS_BUTTON_SELECTOR);
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
    assert!(
        rendered(&mut visual, CHAT_SELECTOR).is_some(),
        "the panes stay behind the modal"
    );
}

#[gpui::test]
async fn slash_config_returns_to_the_composer_when_settings_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);

    submit(&mut visual, "/config");
    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn settings_with_the_sidebar_collapsed_returns_to_what_was_focused(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    toggle_sidebar(&view, &mut visual);
    focus_composer(&mut visual);

    open_settings(&mut visual);
    keys(&mut visual, "escape");

    assert!(composer_focused(&view, &mut visual));
}

#[gpui::test]
async fn settings_opens_on_its_search_field_and_traps_tab(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    type_text(&mut visual, "theme");
    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.query(cx)),
        "theme",
        "typing goes into the search field"
    );

    for section in [Section::General, Section::Connection] {
        click(&mut visual, section_selector(section));
        click(&mut visual, SEARCH_SELECTOR);
        for key in ["tab", "shift-tab"] {
            for press in 0..16 {
                keys(&mut visual, key);
                assert!(
                    settings_has_focus(&view, &mut visual),
                    "{key} number {press} left Settings in {section:?}"
                );
            }
        }
    }
}

#[gpui::test]
async fn the_filter_shortcut_returns_to_the_settings_search_field(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);

    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "tls");

    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.query(cx)),
        "tls"
    );
}

const SECTION_ROWS: [(Section, &str, &[Row]); 6] = [
    (
        Section::General,
        "Settings / General",
        &[Row::SendWithEnter, Row::ShowThinking],
    ),
    (
        Section::Connection,
        "Settings / Connection",
        &[
            Row::ApiUrl,
            Row::TlsSkipVerify,
            Row::TestConnection,
            Row::Authentication,
        ],
    ),
    (Section::Appearance, "Settings / Appearance", &[Row::Theme]),
    (
        Section::Generation,
        "Settings / Generation",
        &[
            Row::DefaultPreset(PresetKind::Instruct),
            Row::DefaultPreset(PresetKind::Context),
            Row::DefaultPreset(PresetKind::Reasoning),
            Row::ServerTemplateMatch,
            Row::DismissedTemplates,
            Row::FilesEnabled,
            Row::Number(NumberSetting::PerFileBytes),
            Row::Number(NumberSetting::PerMessageBytes),
            Row::Prompt(PromptKind::File),
            Row::Number(NumberSetting::ContextSize),
            Row::CondensingEnabled,
            Row::Number(NumberSetting::TriggerPercent),
            Row::Number(NumberSetting::KeptMessages),
            Row::SummaryApiUrl,
            Row::Prompt(PromptKind::Session),
            Row::Number(NumberSetting::MaxConsecutiveReplies),
            Row::Prompt(PromptKind::SpeakerNudge),
        ],
    ),
    (
        Section::DataSecurity,
        "Settings / Data & security",
        &[
            Row::BackupsEnabled,
            Row::BackUpNow,
            Row::Number(NumberSetting::KeepAllDays),
            Row::Number(NumberSetting::KeepDailyDays),
            Row::Number(NumberSetting::KeepWeeklyDays),
            Row::Number(NumberSetting::RebaseThresholdPercent),
            Row::Number(NumberSetting::RebaseHardCeiling),
            Row::BackupPoints,
        ],
    ),
    (
        Section::About,
        "Settings / About",
        &[Row::Version, Row::UpdateChannel],
    ),
];

#[gpui::test]
async fn each_rail_section_shows_its_rows_under_a_breadcrumb(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    assert_eq!(breadcrumb(&view, &visual), "Settings / General");

    for (section, trail, rows) in SECTION_ROWS {
        click(&mut visual, section_selector(section));
        assert_eq!(breadcrumb(&view, &visual), trail);
        assert!(rendered(&mut visual, BREADCRUMB_SELECTOR).is_some());
        for (_, _, others) in SECTION_ROWS {
            for row in others {
                assert_eq!(
                    row_shown(&mut visual, *row),
                    rows.contains(row),
                    "{row:?} in {section:?}"
                );
            }
        }
    }
}

#[gpui::test]
async fn the_settings_rail_moves_between_sections_with_the_arrow_keys(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::General);

    keys(&mut visual, "down down");
    assert_eq!(breadcrumb(&view, &visual), "Settings / Appearance");
    keys(&mut visual, "up");
    assert_eq!(breadcrumb(&view, &visual), "Settings / Connection");
    assert!(row_shown(&mut visual, Row::ApiUrl));
}

#[gpui::test]
async fn a_search_filters_the_rows_of_the_open_section(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    type_text(&mut visual, "thinking");

    assert!(row_shown(&mut visual, Row::ShowThinking));
    assert!(!row_shown(&mut visual, Row::SendWithEnter));
    assert!(!row_shown(&mut visual, Row::Theme));
}

#[gpui::test]
async fn narrow_settings_keep_the_persona_label_and_both_controls_readable(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    visual.simulate_resize(size(
        px(MIN_WINDOW_WIDTH - 40.),
        px(MIN_WINDOW_HEIGHT - 40.),
    ));
    visual.run_until_parked();
    open_settings(&mut visual);
    type_text(&mut visual, "default persona");

    let label = bounds_of(&mut visual, "settings-title-Default persona");
    let select = bounds_of(&mut visual, DEFAULT_PERSONA_SELECTOR);
    let edit = bounds_of(&mut visual, DEFAULT_PERSONA_EDIT_SELECTOR);
    let row = bounds_of(
        &mut visual,
        leak(settings_row_selector(Row::DefaultPersona)),
    );
    assert!(label.bottom() <= select.top(), "{label:?}, {select:?}");
    assert!(
        select.right() <= edit.left() && edit.right() <= row.right(),
        "{select:?}, {edit:?}, {row:?}"
    );
}

/// Resizes the window to the smallest it can be.
fn resize_to_minimum(visual: &mut VisualTestContext) {
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();
}

#[gpui::test]
async fn edit_buttons_stand_left_of_their_select_while_it_ends_the_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Generation);

    let row = bounds_of(
        &mut visual,
        leak(settings_row_selector(Row::DefaultPreset(
            PresetKind::Instruct,
        ))),
    );
    let select = bounds_of(&mut visual, preset_select_selector(PresetKind::Instruct));
    let edit = bounds_of(
        &mut visual,
        leak(preset_edit_selector(PresetKind::Instruct)),
    );
    let without_edit = bounds_of(&mut visual, SERVER_TEMPLATE_MATCH_SELECTOR);
    assert_eq!(select.right(), row.right());
    assert_eq!(without_edit.right(), row.right());
    assert_eq!(select.left() - edit.right(), px(8.));

    resize_to_minimum(&mut visual);
    let row = bounds_of(
        &mut visual,
        leak(settings_row_selector(Row::DefaultPreset(
            PresetKind::Instruct,
        ))),
    );
    let select = bounds_of(&mut visual, preset_select_selector(PresetKind::Instruct));
    let edit = bounds_of(
        &mut visual,
        leak(preset_edit_selector(PresetKind::Instruct)),
    );
    assert_eq!(
        select.left(),
        row.left(),
        "a wrapped select starts its line"
    );
    assert_eq!(edit.left() - select.right(), px(8.));
}

#[gpui::test]
async fn a_select_with_edit_comes_first_exactly_when_its_row_wraps(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Generation);
    let edit_selector = leak(preset_edit_selector(PresetKind::Instruct));
    let mut seen = Vec::new();

    // The window widths across which the row starts to wrap.
    for width in 690_u16..=790 {
        visual.simulate_resize(size(px(f32::from(width)), px(800.)));
        visual.run_until_parked();
        let row = bounds_of(
            &mut visual,
            leak(settings_row_selector(Row::DefaultPreset(
                PresetKind::Instruct,
            ))),
        );
        let select = bounds_of(&mut visual, preset_select_selector(PresetKind::Instruct));
        let edit = bounds_of(&mut visual, edit_selector);
        // A control on a line of its own starts it; beside its text it ends the row.
        let wrapped = select.left().min(edit.left()) == row.left();
        assert_eq!(select.left() < edit.left(), wrapped, "width {width}");
        seen.push(wrapped);
    }

    assert!(seen.contains(&true) && seen.contains(&false), "{seen:?}");
}

#[gpui::test]
async fn every_edit_button_says_what_it_opens(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_with_themes(cx, Config::default(), [paper()]);
    let tooltip_of = |visual: &mut VisualTestContext, button: &'static str, text| {
        hover(visual, button);
        visual
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        visual.run_until_parked();
        assert!(rendered(visual, text).is_some(), "{button}: {text}");
    };

    open_settings_at(&mut visual, Section::General);
    tooltip_of(
        &mut visual,
        DEFAULT_PERSONA_EDIT_SELECTOR,
        "Choose a persona to edit it",
    );
    click(&mut visual, section_selector(Section::Appearance));
    tooltip_of(
        &mut visual,
        THEME_SELECT_EDIT_SELECTOR,
        "Edit a copy in the Library",
    );
    click(&mut visual, THEME_SELECTOR);
    click(&mut visual, leak(theme_option_selector(&custom("Paper"))));
    tooltip_of(
        &mut visual,
        THEME_SELECT_EDIT_SELECTOR,
        "Edit in the Library",
    );
    click(&mut visual, section_selector(Section::Generation));
    tooltip_of(
        &mut visual,
        leak(preset_edit_selector(PresetKind::Instruct)),
        "Edit in the Library",
    );
}

#[gpui::test]
async fn a_prompt_box_runs_under_its_buttons_over_the_whole_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    find_setting(&mut visual, "file summary prompt");
    let expand = leak(prompt_expand_selector(PromptKind::File));
    let reset = leak(prompt_reset_selector(PromptKind::File));

    for minimum in [false, true] {
        if minimum {
            resize_to_minimum(&mut visual);
        }
        let row = bounds_of(
            &mut visual,
            leak(settings_row_selector(Row::Prompt(PromptKind::File))),
        );
        let area = bounds_of(&mut visual, prompt_selector(PromptKind::File));
        let buttons = [
            bounds_of(&mut visual, expand),
            bounds_of(&mut visual, reset),
        ];
        assert_eq!((area.left(), area.right()), (row.left(), row.right()));
        assert!(area.top() - buttons[0].bottom() >= px(8.), "{area:?}");
        assert_eq!(buttons[1].left() - buttons[0].right(), px(8.));

        click(&mut visual, expand);
        assert!(
            bounds_of(&mut visual, prompt_selector(PromptKind::File))
                .size
                .height
                > area.size.height
        );
        assert_eq!(
            [
                bounds_of(&mut visual, expand),
                bounds_of(&mut visual, reset)
            ],
            buttons,
            "Collapse stands where Expand did, and moves nothing beside it"
        );
        click(&mut visual, expand);
    }
}

#[gpui::test]
async fn a_wrapped_control_stands_clear_of_its_text_and_a_result_starts_where_the_text_does(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    take_points(1);
    let (view, mut visual) = open_visual_app_with(cx, startup);
    resize_to_minimum(&mut visual);
    open_settings_at(&mut visual, Section::DataSecurity);
    let description = bounds_of(
        &mut visual,
        leak(settings_description_selector(
            "Use this when backup points are missing from the list",
        )),
    );
    let button = bounds_of(&mut visual, REBUILD_INDEX_SELECTOR);
    assert!(
        description.size.height > px(20.),
        "two lines: {description:?}"
    );
    assert_eq!(button.top() - description.bottom(), px(8.));

    click_in_settings(&mut visual, REBUILD_INDEX_SELECTOR);
    wait_until(&mut visual, |visual| {
        rebuild_result(&view, visual).is_some()
    });

    let status = bounds_of(
        &mut visual,
        leak(settings_status_selector(Row::RebuildIndex)),
    );
    let button = bounds_of(&mut visual, REBUILD_INDEX_SELECTOR);
    assert_eq!(
        button.top() - status.top(),
        description.size.height + px(8.)
    );
}

#[gpui::test]
async fn a_control_of_a_row_with_only_a_title_is_level_with_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let per_file = number_selector(NumberSetting::PerFileBytes);
    let levels = |visual: &mut VisualTestContext, title: &str, control: &'static str| {
        let title = bounds_of(visual, leak(format!("settings-title-{title}")));
        let control = bounds_of(visual, control);
        let apart = control.center().y - title.center().y;
        assert!(apart.abs() <= px(0.5), "{title:?} {control:?}");
    };

    open_settings_at(&mut visual, Section::Connection);
    levels(&mut visual, "Test connection", TEST_CONNECTION_SELECTOR);
    choose_auth(&mut visual, AuthKind::Basic);
    levels(&mut visual, "Username", Field::BasicUsername.selector());
    click(&mut visual, section_selector(Section::DataSecurity));
    levels(&mut visual, "Back up now", BACK_UP_NOW_SELECTOR);
    click(&mut visual, section_selector(Section::Generation));
    scroll_settings_to(&mut visual, per_file);
    levels(&mut visual, "Per-file limit (KB)", per_file);

    // Nothing moves for the reason that comes to stand under the title.
    let row = leak(settings_row_selector(Row::Number(
        NumberSetting::PerFileBytes,
    )));
    let before = (
        bounds_of(&mut visual, row),
        bounds_of(&mut visual, per_file),
    );
    type_into(&mut visual, per_file, "abc");
    let status = settings_status_selector(Row::Number(NumberSetting::PerFileBytes));
    assert!(rendered(&mut visual, leak(status)).is_some());
    assert_eq!(
        (
            bounds_of(&mut visual, row),
            bounds_of(&mut visual, per_file)
        ),
        before
    );
}

#[gpui::test]
async fn a_wrapped_control_under_a_title_stands_clear_of_the_room_for_a_reason(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    resize_to_minimum(&mut visual);
    open_settings_at(&mut visual, Section::Generation);
    let per_file = number_selector(NumberSetting::PerFileBytes);
    scroll_settings_to(&mut visual, per_file);

    let title = bounds_of(&mut visual, "settings-title-Per-file limit (KB)");
    let input = bounds_of(&mut visual, per_file);
    let room = px(2.) + px(18.);
    assert_eq!(input.top() - (title.bottom() + room), px(8.));
}

#[gpui::test]
async fn settings_is_laid_out_as_its_design_frame(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    let mut shown = |selector: &'static str| {
        rendered(&mut visual, selector).unwrap_or_else(|| panic!("{selector} is not rendered"))
    };

    let dialog = shown("dialog-0");
    assert_eq!(dialog.size, size(px(1020.), px(680.)));

    let nav = shown(NAV_SELECTOR);
    assert_eq!(nav.size, size(px(210.), px(678.)));
    assert_eq!(nav.left(), dialog.left() + px(1.));

    let search = shown(SEARCH_SELECTOR);
    assert_eq!(search.size, size(px(185.), px(32.)));
    assert_eq!(search.origin, nav.origin + point(px(12.), px(12.)));

    let general = shown(section_selector(Section::General));
    let connection = shown(section_selector(Section::Connection));
    assert_eq!(general.size, size(px(185.), px(33.)));
    assert_eq!(general.left(), search.left());
    assert_eq!(general.top(), search.bottom() + px(12.));
    assert_eq!(connection.top(), general.bottom() + px(2.));
    let about = shown(section_selector(Section::About));
    let rail = shown(RAIL_SELECTOR);
    assert!(
        rail.bottom() - about.bottom() < px(8.),
        "the keyboard frame goes round the sections only: {rail:?} {about:?}"
    );

    let close = shown(CLOSE_SELECTOR);
    assert_eq!(close.size, size(px(32.), px(32.)));
    assert_eq!(close.top(), nav.top() + px(12.));
    assert_eq!(close.right(), dialog.right() - px(1.) - px(20.));
    assert_eq!(shown(BREADCRUMB_SELECTOR).left(), nav.right() + px(20.));

    let enter = shown(leak(settings_row_selector(Row::SendWithEnter)));
    let thinking = shown(leak(settings_row_selector(Row::ShowThinking)));
    assert_eq!(enter.size, size(px(768.), px(60.)));
    assert_eq!(enter.left(), nav.right() + px(20.));
    assert_eq!(enter.top(), nav.top() + px(56.) + px(8.));
    assert_eq!(thinking.top(), enter.bottom() + px(4.));

    assert_eq!(shown(SEND_WITH_ENTER_SELECTOR).right(), enter.right());
}

#[gpui::test]
async fn settings_rows_reserve_the_supporting_line_only_where_it_is_used(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    for (section, _, rows) in SECTION_ROWS {
        click(&mut visual, section_selector(section));
        // The backup point list is as tall as its points.
        for &row in rows
            .iter()
            .filter(|&&row| !matches!(row, Row::BackupPoints | Row::Prompt(_)))
        {
            let bounds =
                rendered(&mut visual, leak(settings_row_selector(row))).expect("row is shown");
            // A row that says nothing under its title keeps no line there.
            if matches!(
                row,
                Row::ShowThinking
                    | Row::Authentication
                    | Row::TlsSkipVerify
                    | Row::FilesEnabled
                    | Row::ServerTemplateMatch
                    | Row::Version
            ) {
                assert!(bounds.size.height < px(60.), "{row:?}: {bounds:?}");
            } else {
                assert_eq!(bounds.size.height, px(60.), "{row:?}");
            }
        }
    }
}

#[gpui::test]
async fn the_theme_select_lists_default_light_dark_then_the_custom_themes_at_the_row_height(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_with_themes(cx, Config::default(), [paper(), night()]);
    open_settings_at(&mut visual, Section::Appearance);

    click(&mut visual, THEME_SELECTOR);

    let [default, light, dark, night, paper] = [
        ThemeChoice::Default,
        ThemeChoice::Light,
        ThemeChoice::Dark,
        custom("Night"),
        custom("Paper"),
    ]
    .map(|choice| {
        rendered(&mut visual, leak(theme_option_selector(&choice))).expect("the choice is listed")
    });
    assert_eq!(light.top() - default.top(), px(31.));
    assert_eq!(dark.top() - light.top(), px(31.));
    assert_eq!(night.top() - dark.top(), px(31.));
    assert_eq!(paper.top() - night.top(), px(31.));
}

#[gpui::test]
async fn the_send_with_enter_description_says_what_the_keys_do_now(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    let on = leak(settings_description_selector(
        "Shift+Enter inserts a new line",
    ));
    let off = if cfg!(target_os = "macos") {
        leak(settings_description_selector(
            "Cmd+Enter sends, and Enter inserts a new line",
        ))
    } else {
        leak(settings_description_selector(
            "Ctrl+Enter sends, and Enter inserts a new line",
        ))
    };
    assert!(rendered(&mut visual, on).is_some());
    assert!(rendered(&mut visual, off).is_none());

    click(&mut visual, SEND_WITH_ENTER_SELECTOR);

    assert!(rendered(&mut visual, off).is_some());
    assert!(rendered(&mut visual, on).is_none());
}

/// The headings of each section. A section whose rows are all one group names none.
const SECTION_HEADINGS: [(Section, &[&str]); 6] = [
    (Section::General, &[]),
    (
        Section::Connection,
        &["settings-heading-Server", "settings-heading-Authentication"],
    ),
    (Section::Appearance, &[]),
    (
        Section::Generation,
        &[
            "settings-heading-Default presets",
            "settings-heading-Server template",
            "settings-heading-Attachments",
            "settings-heading-Context",
            "settings-heading-Group chats",
        ],
    ),
    (
        Section::DataSecurity,
        &[
            "settings-heading-Backups",
            "settings-heading-Retention",
            "settings-heading-Backup points",
        ],
    ),
    (Section::About, &[]),
];

#[gpui::test]
async fn each_settings_section_names_its_groups_only_when_it_has_more_than_one(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    for (section, headings) in SECTION_HEADINGS {
        click(&mut visual, section_selector(section));
        for (_, others) in SECTION_HEADINGS {
            for heading in others {
                assert_eq!(
                    rendered(&mut visual, heading).is_some(),
                    headings.contains(heading),
                    "{heading} in {section:?}"
                );
            }
        }
    }

    keys(&mut visual, filter_shortcut());
    type_text(&mut visual, "tls");
    assert!(rendered(&mut visual, "settings-heading-Server").is_some());
    assert!(rendered(&mut visual, "settings-heading-Authentication").is_none());
}

#[gpui::test]
async fn searching_filters_rows_across_sections_and_the_header_names_none(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    type_text(&mut visual, "preset");
    assert_eq!(breadcrumb(&view, &visual), "Settings");
    assert!(row_shown(
        &mut visual,
        Row::DefaultPreset(PresetKind::Instruct)
    ));
    assert!(!row_shown(&mut visual, Row::Theme));

    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "VER");
    assert!(
        row_shown(&mut visual, Row::TlsSkipVerify),
        "any case matches, also a row's group heading"
    );
    assert!(
        row_shown(&mut visual, Row::ServerTemplateMatch),
        "sections are combined"
    );
    assert!(!row_shown(&mut visual, Row::Theme));
    assert_eq!(breadcrumb(&view, &visual), "Settings");

    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "restore");
    assert!(row_shown(&mut visual, Row::BackupPoints));

    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "no such setting");
    assert!(rendered(&mut visual, EMPTY_SEARCH_SELECTOR).is_some());
    assert_eq!(breadcrumb(&view, &visual), "Settings");

    click(&mut visual, section_selector(Section::About));
    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.query(cx)),
        "",
        "choosing a section ends the search"
    );
    assert_eq!(breadcrumb(&view, &visual), "Settings / About");
    assert!(row_shown(&mut visual, Row::UpdateChannel));
}

#[gpui::test]
async fn a_search_that_matches_the_open_section_keeps_it_selected(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::About);
    keys(&mut visual, filter_shortcut());

    type_text(&mut visual, "ver");
    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, "backspace");

    assert_eq!(breadcrumb(&view, &visual), "Settings / About");
}

#[gpui::test]
async fn the_default_preset_selects_list_names_save_identities_and_shape_the_next_prompt(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &mock_backend_url(&server), &[]);
    let chatml = builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "ChatML")
        .expect("ChatML is built in")
        .id;
    open_settings_at(&mut visual, Section::Generation);
    let settings = settings_modal(&view, &visual);
    assert_eq!(
        settings.read_with(&visual, |s, _| s
            .preset_names(PresetKind::Reasoning)
            .to_vec()),
        ["DeepSeek", "Off"]
    );
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.chosen_preset(PresetKind::Instruct, cx)),
        Some(DEFAULT_INSTRUCT_PRESET_ID)
    );

    for (kind, id) in [
        (PresetKind::Instruct, chatml),
        (PresetKind::Context, DEFAULT_CONTEXT_PRESET_ID),
        (PresetKind::Reasoning, DEEPSEEK_REASONING_PRESET_ID),
    ] {
        pick(
            &mut visual,
            preset_select_selector(kind),
            preset_option_selector(id),
        );
        assert_eq!(
            settings.read_with(&visual, |s, cx| s.chosen_preset(kind, cx)),
            Some(id)
        );
    }

    let saved = saved_config();
    assert_eq!(saved.instruct_preset, Some(chatml.to_string()));
    assert_eq!(
        saved.reasoning_preset,
        Some(DEEPSEEK_REASONING_PRESET_ID.to_string())
    );
    keys(&mut visual, "escape");
    send_message(&view, &mut visual, "hi");
    let prompts = completion_prompts(&runtime, &server);
    assert!(prompts[0].contains("<|im_start|>"), "{}", prompts[0]);
}

#[gpui::test]
async fn a_long_preset_name_stays_on_one_line_inside_its_option(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    stored_database()
        .rename_preset::<InstructPreset>(
            DEFAULT_INSTRUCT_PRESET_ID,
            "A preset name far longer than the select Mistral V3-Tekken",
        )
        .expect("the name is lengthened");
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::Generation);

    click(&mut visual, preset_select_selector(PresetKind::Instruct));

    let option_selector = preset_option_selector(DEFAULT_INSTRUCT_PRESET_ID);
    let option = bounds_of(&mut visual, leak(option_selector.clone()));
    let title = bounds_of(&mut visual, leak(option_title_selector(&option_selector)));
    assert!(
        title.left() >= option.left() && title.right() <= option.right(),
        "{title:?} {option:?}"
    );
    assert!(
        title.top() >= option.top() && title.bottom() <= option.bottom(),
        "{title:?} {option:?}"
    );
}

#[gpui::test]
async fn an_instruct_preset_chosen_in_the_saved_config_shapes_the_next_turn_without_a_restart(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, &mock_backend_url(&server), &[]);
    send_message(&view, &mut visual, "first");
    let chatml = builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "ChatML")
        .expect("ChatML is built in")
        .id;

    adamantine_config::save(&Config {
        instruct_preset: Some(chatml.to_string()),
        ..saved_config()
    })
    .expect("config is saved");
    send_message(&view, &mut visual, "second");

    let prompts = completion_prompts(&runtime, &server);
    assert!(!prompts[0].contains("<|im_start|>"), "{}", prompts[0]);
    assert!(prompts[1].contains("<|im_start|>"), "{}", prompts[1]);
}

#[gpui::test]
async fn the_send_with_enter_switch_starts_on_saves_and_changes_what_the_composer_does(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = chat_server(&runtime);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat(cx, &mock_backend_url(&server), &[]);
    open_settings(&mut visual);
    let settings = settings_modal(&view, &visual);
    assert!(settings.read_with(&visual, |s, cx| s.sends_with_enter(cx)));

    click(&mut visual, SEND_WITH_ENTER_SELECTOR);
    assert!(!settings.read_with(&visual, |s, cx| s.sends_with_enter(cx)));
    assert!(!saved_config().composer.send_with_enter);
    keys(&mut visual, "escape");
    type_message(&mut visual, "one");
    press_enter(&mut visual);
    visual.run_until_parked();
    assert_eq!(composer_text(&view, &visual), "one\n");
    assert_eq!(stored_messages(&id), Vec::new());

    open_settings(&mut visual);
    click(&mut visual, SEND_WITH_ENTER_SELECTOR);
    assert!(saved_config().composer.send_with_enter);
    keys(&mut visual, "escape");
    focus_composer(&mut visual);
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "two");
    press_shift_enter(&mut visual);
    assert_eq!(composer_text(&view, &visual), "two\n");
    assert_eq!(stored_messages(&id), Vec::new());
    press_enter(&mut visual);
    wait_for_idle_chat(&view, &mut visual);
    wait_until(&mut visual, |_| stored_messages(&id).len() == 2);
}

#[gpui::test]
async fn about_shows_the_version_and_that_a_local_build_has_no_channel(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::About);

    let about = settings_modal(&view, &visual).read_with(&visual, |s, _| s.about().clone());
    assert_eq!(about.version, "4.0.0");
    assert_eq!(about.channel, "None (local build)");
}

#[gpui::test]
async fn a_value_typed_but_not_entered_is_saved_when_settings_closes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    click(&mut visual, Field::ApiUrl.selector());
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "http://left-in-place.test/v1");

    keys(&mut visual, "escape");

    assert!(!dialog_open(&mut visual));
    assert_eq!(
        saved_config().api_url.as_deref(),
        Some("http://left-in-place.test/v1")
    );
    assert_eq!(
        current_client(&view, &visual).shown_models_url(),
        "http://left-in-place.test/v1/models"
    );
}

#[gpui::test]
async fn enter_on_a_focused_settings_button_activates_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    // From the search field: the rail, then the Close button.
    keys(&mut visual, "tab tab");
    activate_focused(&mut visual);

    assert!(!dialog_open(&mut visual));
}

#[gpui::test]
async fn a_bearer_token_chosen_in_settings_is_sent_with_the_next_request(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header(
                "authorization",
                format!("Bearer {BEARER_TOKEN}").as_str(),
            ))
            .respond_with(models_response())
            .mount(&server),
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    let unauthenticated = current_client(&view, &visual);
    assert!(
        runtime
            .block_on(unauthenticated.fetch_model_name())
            .is_err(),
        "the mock only answers requests carrying the token"
    );

    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Bearer);
    type_into(&mut visual, Field::BearerToken.selector(), BEARER_TOKEN);

    assert_eq!(
        saved_config().auth,
        Auth::Bearer {
            token: BEARER_TOKEN.to_owned()
        }
    );
    let rebuilt = current_client(&view, &visual);
    assert_eq!(
        runtime
            .block_on(rebuilt.fetch_model_name())
            .expect("the rebuilt client carries the token"),
        MOCK_MODEL
    );
}

fn not_started(view: &Entity<AppView>, visual: &VisualTestContext, row: Row) -> Option<String> {
    settings_modal(view, visual).read_with(visual, |settings, _| {
        settings.not_started(row).map(str::to_owned)
    })
}

#[gpui::test]
async fn a_refused_value_the_test_does_not_read_does_not_keep_it_from_running(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Generation);
    let per_file = number_selector(NumberSetting::PerFileBytes);
    type_into(&mut visual, per_file, "abc");
    click(&mut visual, section_selector(Section::Connection));

    click(&mut visual, TEST_CONNECTION_SELECTOR);
    let settings = settings_modal(&view, &visual);
    wait_until(&mut visual, |visual| {
        settings.read_with(visual, |s, _| *s.connection_test() != ConnectionTest::Idle)
    });

    assert_eq!(not_started(&view, &visual, Row::TestConnection), None);
    assert_eq!(settings_error(&view, &visual), None);
    assert!(
        refusal(&view, &visual, Row::Number(NumberSetting::PerFileBytes)).is_some(),
        "the field keeps its own message"
    );
}

/// Presses "Test connection" and returns the report once it has arrived.
fn test_the_connection(view: &Entity<AppView>, visual: &mut VisualTestContext) -> ConnectionTest {
    let settings = settings_modal(view, visual);
    click(visual, TEST_CONNECTION_SELECTOR);
    wait_until(visual, |visual| {
        matches!(
            settings.read_with(visual, |s, _| s.connection_test().clone()),
            ConnectionTest::Done(_)
        )
    });
    settings.read_with(visual, |s, _| s.connection_test().clone())
}

fn reachable() -> ConnectionTest {
    ConnectionTest::Done(ConnectionReport::Reachable {
        model: MOCK_MODEL.to_owned(),
    })
}

/// Serves the model list only to requests that satisfy `credential`, then chooses `kind` in
/// Settings, types `fields` and checks that the connection test and the saved config carry them.
fn auth_typed_in_settings_is_sent_with_requests(
    cx: &mut TestAppContext,
    credential: impl Match + 'static,
    kind: AuthKind,
    fields: &[(Field, &str)],
    saved: Auth,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(credential)
            .respond_with(models_response())
            .mount(&server),
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    assert!(
        test_the_connection(&view, &mut visual) != reachable(),
        "the mock only answers requests carrying the credential"
    );

    choose_auth(&mut visual, kind);
    for (field, text) in fields {
        type_into(&mut visual, field.selector(), text);
    }

    assert_eq!(saved_config().auth, saved);
    assert_eq!(test_the_connection(&view, &mut visual), reachable());
}

#[gpui::test]
async fn credentials_pasted_with_their_line_ends_are_saved_without(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (startup, _) = startup_with_roles(&[]);
    let (_view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Basic);

    for (field, pasted) in [
        (Field::BasicUsername, "alice\n"),
        (Field::BasicPassword, " two words \r\n"),
    ] {
        click(&mut visual, field.selector());
        paste_into_focus(&mut visual, pasted);
        press(&mut visual, "enter");
    }

    assert_eq!(
        saved_config().auth,
        Auth::Basic {
            username: "alice".to_owned(),
            password: " two words ".to_owned(),
        }
    );
}

#[gpui::test]
async fn basic_auth_typed_in_settings_is_sent_with_requests(cx: &mut TestAppContext) {
    auth_typed_in_settings_is_sent_with_requests(
        cx,
        basic_auth("alice", BEARER_TOKEN),
        AuthKind::Basic,
        &[
            (Field::BasicUsername, "alice"),
            (Field::BasicPassword, BEARER_TOKEN),
        ],
        Auth::Basic {
            username: "alice".to_owned(),
            password: BEARER_TOKEN.to_owned(),
        },
    );
}

#[gpui::test]
async fn a_custom_header_typed_in_settings_is_sent_with_requests(cx: &mut TestAppContext) {
    auth_typed_in_settings_is_sent_with_requests(
        cx,
        header("x-api-key", BEARER_TOKEN),
        AuthKind::Header,
        &[
            (Field::HeaderName, "x-api-key"),
            (Field::HeaderValue, BEARER_TOKEN),
        ],
        Auth::Header {
            name: "x-api-key".to_owned(),
            value: BEARER_TOKEN.to_owned(),
        },
    );
}

#[gpui::test]
async fn a_query_parameter_typed_in_settings_is_sent_with_requests(cx: &mut TestAppContext) {
    auth_typed_in_settings_is_sent_with_requests(
        cx,
        query_param("api_key", BEARER_TOKEN),
        AuthKind::Query,
        &[
            (Field::QueryName, "api_key"),
            (Field::QueryValue, BEARER_TOKEN),
        ],
        Auth::Query {
            name: "api_key".to_owned(),
            value: BEARER_TOKEN.to_owned(),
        },
    );
}

#[gpui::test]
async fn a_field_left_by_pressing_test_connection_is_saved_before_the_test(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    runtime.block_on(
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header(
                "authorization",
                format!("Bearer {BEARER_TOKEN}").as_str(),
            ))
            .respond_with(models_response())
            .mount(&server),
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Bearer);
    click(&mut visual, Field::BearerToken.selector());
    visual.simulate_input(BEARER_TOKEN);
    visual.run_until_parked();
    assert_ne!(
        saved_config().auth,
        Auth::Bearer {
            token: BEARER_TOKEN.to_owned()
        },
        "typing alone saves nothing"
    );

    let report = test_the_connection(&view, &mut visual);

    assert_eq!(report, reachable());
    assert_eq!(
        saved_config().auth,
        Auth::Bearer {
            token: BEARER_TOKEN.to_owned()
        }
    );
}

#[gpui::test]
async fn every_auth_mode_shows_its_own_fields(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let expectations = [
        (AuthKind::None, vec![]),
        (
            AuthKind::Basic,
            vec![Field::BasicUsername, Field::BasicPassword],
        ),
        (AuthKind::Bearer, vec![Field::BearerToken]),
        (
            AuthKind::Header,
            vec![Field::HeaderName, Field::HeaderValue],
        ),
        (AuthKind::Query, vec![Field::QueryName, Field::QueryValue]),
    ];

    for (kind, shown) in expectations {
        choose_auth(&mut visual, kind);
        assert_eq!(saved_config().auth.kind(), kind);
        for field in Field::AUTH {
            assert_eq!(
                rendered(&mut visual, field.selector()).is_some(),
                shown.contains(&field),
                "{field:?} under {kind}"
            );
        }
    }
}

#[gpui::test]
async fn secret_fields_are_masked_and_url_is_not(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);

    assert!(!settings.read_with(&visual, |s, cx| s.is_masked(Field::ApiUrl, cx)));
    for field in [
        Field::BasicPassword,
        Field::BearerToken,
        Field::HeaderValue,
        Field::QueryValue,
    ] {
        assert!(
            settings.read_with(&visual, |s, cx| s.is_masked(field, cx)),
            "{field:?}"
        );
    }
}

#[gpui::test]
async fn test_connection_reports_the_model_on_success(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, models_response());
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);
    assert_eq!(
        settings.read_with(&visual, |s, _| s.connection_test().clone()),
        ConnectionTest::Idle
    );

    click(&mut visual, TEST_CONNECTION_SELECTOR);
    wait_until(&mut visual, |visual| {
        !matches!(
            settings.read_with(visual, |s, _| s.connection_test().clone()),
            ConnectionTest::Running
        )
    });

    let test = settings.read_with(&visual, |s, _| s.connection_test().clone());
    assert_eq!(
        test,
        ConnectionTest::Done(ConnectionReport::Reachable {
            model: MOCK_MODEL.to_owned()
        })
    );
    assert!(
        test.message()
            .expect("a result is shown")
            .contains(MOCK_MODEL)
    );
}

#[gpui::test]
async fn a_test_result_goes_once_the_settings_it_tested_are_no_longer_in_use(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, models_response());
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    let result = test_the_connection(&view, &mut visual);
    let shown = |visual: &VisualTestContext| {
        settings_modal(&view, visual).read_with(visual, |s, _| s.connection_test().clone())
    };

    type_without_leaving(&mut visual, Field::ApiUrl.selector(), "http://other.test");
    assert_eq!(shown(&visual), result, "nothing is saved yet");
    click(&mut visual, TLS_SELECTOR);

    assert_eq!(shown(&visual), ConnectionTest::Idle);
}

#[gpui::test]
async fn a_test_still_running_with_old_settings_is_dropped(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, models_response());
    let held = HeldReplies::start(&runtime, &server, |request| {
        request.starts_with("GET /v1/models ")
    });
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_chatting(cx, &held.api_url, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);
    click(&mut visual, TEST_CONNECTION_SELECTOR);
    assert_eq!(
        settings.read_with(&visual, |s, _| s.connection_test().clone()),
        ConnectionTest::Running
    );

    click(&mut visual, TLS_SELECTOR);
    assert_eq!(
        settings.read_with(&visual, |s, _| s.connection_test().clone()),
        ConnectionTest::Idle,
        "Test can be pressed again"
    );
    held.release();
    // The changed connection is probed again, and that answer is held and released together
    // with the one of the test.
    wait_until(&mut visual, |visual| {
        backend(&view, visual).model == ModelStatus::Ready(MOCK_MODEL.to_owned())
    });
    let_dropped_work_end(&mut visual);

    assert_eq!(
        settings.read_with(&visual, |s, _| s.connection_test().clone()),
        ConnectionTest::Idle
    );
}

#[gpui::test]
async fn test_connection_reports_the_url_and_status_on_failure(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(
        &runtime,
        &server,
        ResponseTemplate::new(401).set_body_string("no key"),
    );
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);

    click(&mut visual, TEST_CONNECTION_SELECTOR);
    wait_until(&mut visual, |visual| {
        !matches!(
            settings.read_with(visual, |s, _| s.connection_test().clone()),
            ConnectionTest::Running
        )
    });

    let message = settings
        .read_with(&visual, |s, _| s.connection_test().message())
        .expect("a result is shown");
    assert!(
        message.contains(&format!("{}/models", mock_backend_url(&server))),
        "{message}"
    );
    assert!(message.contains("401"), "{message}");
}

#[gpui::test]
async fn a_url_set_by_the_environment_is_read_only_and_names_the_variable(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let environment = Environment::from_lookup(|name| {
        (name == "ADAMANTINE_API_URL").then(|| "http://from-env.test/v1".to_owned())
    });
    let (window, view) = open_app_in(cx, Config::default(), plaintext_startup(), environment);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);

    let shown = settings.read_with(&visual, |s, cx| s.field(Field::ApiUrl, cx));
    assert_eq!(shown.value, "http://from-env.test/v1");
    assert_eq!(
        shown.locked_by.as_deref(),
        Some("Set by ADAMANTINE_API_URL")
    );
    let note = leak(settings_note_selector("Set by ADAMANTINE_API_URL"));
    assert!(rendered(&mut visual, note).is_some());

    type_into(
        &mut visual,
        Field::ApiUrl.selector(),
        "http://typed.test/v1",
    );

    let after = settings.read_with(&visual, |s, cx| s.field(Field::ApiUrl, cx));
    assert_eq!(after.value, "http://from-env.test/v1");
    assert_eq!(saved_config().api_url, None);
    assert_eq!(
        current_client(&view, &visual).shown_models_url(),
        "http://from-env.test/v1/models"
    );
}

#[gpui::test]
async fn editing_the_url_saves_it_and_rebuilds_the_client(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);

    type_into(
        &mut visual,
        Field::ApiUrl.selector(),
        "http://typed.test/v1",
    );

    assert_eq!(
        saved_config().api_url.as_deref(),
        Some("http://typed.test/v1")
    );
    assert_eq!(
        current_client(&view, &visual).shown_models_url(),
        "http://typed.test/v1/models"
    );
}

#[gpui::test]
async fn a_refused_value_does_not_keep_the_others_typed_with_it_from_being_saved(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Bearer);
    for (field, text) in [(Field::ApiUrl, "not a url"), (Field::BearerToken, "typed")] {
        click(&mut visual, field.selector());
        keys(&mut visual, "ctrl-a");
        visual.simulate_input(text);
        visual.run_until_parked();
    }

    click(&mut visual, TEST_CONNECTION_SELECTOR);

    let error = refusal(&view, &visual, Row::ApiUrl).expect("the refusal is shown");
    assert_eq!(error, "API URL must start with http:// or https://");
    assert_eq!(
        not_started(&view, &visual, Row::TestConnection).as_deref(),
        Some("Not started: API URL must start with http:// or https://")
    );
    assert!(
        rendered(
            &mut visual,
            leak(settings_status_selector(Row::TestConnection))
        )
        .is_some(),
        "the row of the pressed button says it"
    );
    assert_eq!(settings_error(&view, &visual), None);
    let saved = saved_config();
    assert_eq!(saved.api_url, None);
    assert_eq!(
        saved.auth,
        Auth::Bearer {
            token: "typed".to_owned()
        }
    );
}

#[gpui::test]
async fn an_invalid_url_is_refused_inline_and_not_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let settings = settings_modal(&view, &visual);

    type_into(&mut visual, Field::ApiUrl.selector(), "not a url");

    let error = refusal(&view, &visual, Row::ApiUrl).expect("the refusal is shown");
    assert_eq!(error, "API URL must start with http:// or https://");
    assert_eq!(
        refusal_in_row(&view, &visual, Row::ApiUrl).as_deref(),
        Some("Must start with http:// or https://"),
        "the title stands right above"
    );
    assert_eq!(settings_error(&view, &visual), None);
    assert_eq!(saved_config().api_url, None);
    let shown = settings.read_with(&visual, |s, cx| s.field(Field::ApiUrl, cx));
    assert_eq!(shown.value, "not a url");
}

#[gpui::test]
async fn skipping_tls_verification_is_saved_when_ticked(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);

    click(&mut visual, TLS_SELECTOR);

    assert!(saved_config().tls_skip_verify);
}

/// The share of the chat pane's width the composer's column takes, in percent.
fn dock_share(visual: &mut VisualTestContext) -> f32 {
    let chat = rendered(visual, CHAT_SELECTOR).expect("the chat renders");
    let dock = rendered(visual, DOCK_SELECTOR).expect("the dock renders");
    let centered = (dock.left() - chat.left() - (chat.right() - dock.right())).abs() <= px(1.);
    assert!(centered, "the dock is centered: {dock:?} in {chat:?}");
    dock.size.width / chat.size.width * 100.
}

#[gpui::test]
async fn the_chat_width_chosen_in_settings_resizes_the_column_live_and_is_saved(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    // Wide enough for every share to be above the narrowest column.
    visual.simulate_resize(size(px(1600.), px(800.)));
    visual.run_until_parked();
    assert!(
        (dock_share(&mut visual) - 60.).abs() < 0.5,
        "Medium is the default"
    );
    open_settings_at(&mut visual, Section::Appearance);

    for (width, percent) in [
        (ChatWidth::Thin, 40.),
        (ChatWidth::Wide, 80.),
        (ChatWidth::Medium, 60.),
    ] {
        pick(
            &mut visual,
            CHAT_WIDTH_SELECTOR,
            chat_width_option_selector(width).to_owned(),
        );

        let share = dock_share(&mut visual);
        assert!((share - percent).abs() < 0.5, "{width:?} shows {share}%");
        assert_eq!(saved_config().appearance.chat_width, width);
    }
}

#[gpui::test]
async fn the_column_takes_what_a_narrow_pane_has_up_to_a_readable_width(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.chat_width = ChatWidth::Thin;
    let (_view, mut visual) = open_visual_app_with_config(cx, config, plaintext_startup());
    let mut dock_in_pane = |window_width: f32| {
        visual.simulate_resize(size(px(window_width), px(MIN_WINDOW_HEIGHT)));
        visual.run_until_parked();
        let chat = rendered(&mut visual, CHAT_SELECTOR).expect("the chat renders");
        let dock = rendered(&mut visual, DOCK_SELECTOR).expect("the dock renders");
        (dock.size.width, chat.size.width - px(4.))
    };

    let (dock, pane) = dock_in_pane(MIN_WINDOW_WIDTH);
    assert_eq!(dock, pane, "all of the narrowest pane");
    let (dock, pane) = dock_in_pane(900.);
    assert!(px(480.) < pane);
    assert_eq!(dock, px(480.), "more than Thin's share of {pane}");
}

#[gpui::test]
async fn the_theme_chosen_in_settings_applies_live_and_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Appearance);

    pick_theme(&mut visual, &ThemeChoice::Dark);

    assert_eq!(
        visual.update(|_, cx| Theme::global(cx).mode),
        ToolkitThemeMode::Dark
    );
    assert_eq!(saved_config().appearance.theme, ThemeChoice::Dark);
    assert_eq!(
        view.read_with(&visual, |v, cx| v.theme_choice(cx).clone()),
        ThemeChoice::Dark
    );
}

fn paper() -> Value {
    json!({ "name": "Paper", "mode": "light", "colors": { "background": "#fdf6e3" } })
}

fn night() -> Value {
    json!({ "name": "Night", "mode": "dark", "colors": { "background": "#002b36" } })
}

fn active_theme_name(visual: &mut VisualTestContext) -> String {
    visual.update(|_, cx| Theme::global(cx).theme_name().to_string())
}

#[gpui::test]
async fn the_select_lists_every_custom_theme_in_name_order_and_shows_the_chosen_one(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let ash = json!({ "name": "Ash", "mode": "light" });
    let mut config = Config::default();
    config.appearance.theme = custom("night");
    let (view, mut visual) = open_with_themes(cx, config, [paper(), night(), ash]);

    open_settings_at(&mut visual, Section::Appearance);

    let settings = settings_modal(&view, &visual);
    let (names, chosen) = settings.read_with(&visual, |settings, cx| {
        (settings.theme_names().to_vec(), settings.chosen_theme(cx))
    });
    assert_eq!(names, ["Ash", "Night", "Paper"]);
    assert_eq!(
        chosen,
        Some(custom("Night")),
        "the option shown carries the theme's own spelling"
    );
    click(&mut visual, THEME_SELECTOR);
    for choice in [custom("Paper"), custom("Night"), ThemeChoice::Light] {
        assert!(rendered(&mut visual, leak(theme_option_selector(&choice))).is_some());
    }
}

#[gpui::test]
async fn an_appearance_pick_saves_the_choice_and_shows_the_theme(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_themes(cx, Config::default(), [paper(), night()]);
    open_settings_at(&mut visual, Section::Appearance);

    pick_theme(&mut visual, &custom("Paper"));

    assert_eq!(active_theme_name(&mut visual), "Paper");
    assert_eq!(saved_config().appearance.theme, custom("Paper"));

    pick_theme(&mut visual, &custom("Night"));

    assert_eq!(active_theme_name(&mut visual), "Night");
    assert_eq!(saved_config().appearance.theme, custom("Night"));
    let chosen =
        settings_modal(&view, &visual).read_with(&visual, |settings, cx| settings.chosen_theme(cx));
    assert_eq!(chosen, Some(custom("Night")));

    pick_theme(&mut visual, &ThemeChoice::Default);

    assert_eq!(active_theme_name(&mut visual), "Light");
    assert_eq!(saved_config().appearance.theme, ThemeChoice::Default);
}

/// Opens Settings with `name` chosen over a themes folder whose only file, Night, does not build.
fn assert_unavailable_choice_is_marked(cx: &mut TestAppContext, name: &str) {
    let _data_dir = isolated_data_dir();
    let broken_night = json!({
        "name": "Night",
        "mode": "dark",
        "colors": { "background": "midnight" }
    });
    let mut config = Config::default();
    config.appearance.theme = custom(name);
    let (view, mut visual) = open_with_themes(cx, config, [broken_night]);
    open_settings_at(&mut visual, Section::Appearance);
    let shown = |visual: &mut VisualTestContext| {
        settings_modal(&view, visual).read_with(visual, |settings, cx| {
            (
                settings.theme_names().to_vec(),
                settings.chosen_theme(cx),
                settings.unavailable_theme(cx).map(str::to_owned),
            )
        })
    };

    assert_eq!(
        shown(&mut visual),
        (Vec::new(), None, Some(name.to_owned())),
        "the chosen name is shown, never replaced by the built-in that stands in"
    );
    assert!(rendered(&mut visual, leak(settings_status_selector(Row::Theme))).is_some());
    let below = leak(settings_row_selector(Row::ChatWidth));
    let marked = bounds_of(&mut visual, below);

    pick_theme(&mut visual, &ThemeChoice::Light);

    assert_eq!(
        shown(&mut visual),
        (Vec::new(), Some(ThemeChoice::Light), None)
    );
    assert!(rendered(&mut visual, leak(settings_status_selector(Row::Theme))).is_none());
    assert_eq!(bounds_of(&mut visual, below), marked);
}

#[gpui::test]
async fn a_chosen_theme_that_is_missing_shows_in_the_select_with_an_error_marker(
    cx: &mut TestAppContext,
) {
    assert_unavailable_choice_is_marked(cx, "Paper");
}

#[gpui::test]
async fn a_chosen_theme_that_is_invalid_shows_in_the_select_with_an_error_marker(
    cx: &mut TestAppContext,
) {
    assert_unavailable_choice_is_marked(cx, "Night");
}

fn open_with_saved_auth(
    cx: &mut TestAppContext,
    auth: Auth,
) -> (Entity<AppView>, VisualTestContext) {
    let startup = plaintext_startup();
    adamantine_config::save(&Config {
        auth,
        ..Config::default()
    })
    .expect("config is saved");
    let (window, view) = open_app_in(cx, Config::default(), startup, Environment::default());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    open_settings_at(&mut visual, Section::Connection);
    (view, visual)
}

#[gpui::test]
async fn an_app_whose_test_names_no_server_asks_a_closed_address(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    let (view, visual) = open_with_saved_auth(cx, Auth::None);

    assert_eq!(shown_field(&view, &visual, Field::ApiUrl), CLOSED_API_URL);
}

fn saved_config_text() -> String {
    std::fs::read_to_string(adamantine_config::config_path()).expect("config.toml is readable")
}

#[gpui::test]
async fn a_summarize_mode_left_from_3x_loads_and_is_dropped_by_the_next_save(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    std::fs::write(
        adamantine_config::config_path(),
        "[files]\nsummarize_mode = \"eager\"\nsummary_prompt = \"Be brief.\"\n",
    )
    .expect("config.toml is written");
    let config = adamantine_config::load().expect("the config loads");
    let (window, _view) = open_app_in(cx, config, startup, Environment::default());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    open_settings(&mut visual);

    click(&mut visual, SEND_WITH_ENTER_SELECTOR);

    let saved = saved_config_text();
    assert!(!saved.contains("summarize_mode"), "{saved}");
    assert!(saved.contains("summary_prompt = \"Be brief.\""), "{saved}");
}

#[gpui::test]
async fn cancelling_a_mode_switch_keeps_the_saved_credentials(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let bearer = Auth::Bearer {
        token: BEARER_TOKEN.to_owned(),
    };
    let (view, mut visual) = open_with_saved_auth(cx, bearer.clone());
    let before = saved_config_text();

    choose_auth(&mut visual, AuthKind::None);

    assert!(dialog_open(&mut visual), "the switch asks first");
    assert_eq!(saved_config_text(), before);
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(saved_config_text(), before);
    assert_eq!(saved_config().auth, bearer);
    assert!(rendered(&mut visual, Field::BearerToken.selector()).is_some());
    let settings = settings_modal(&view, &visual);
    let shown = settings.read_with(&visual, |s, cx| s.field(Field::BearerToken, cx));
    assert_eq!(shown.value, BEARER_TOKEN);
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.selected_auth(cx)),
        Some(AuthKind::Bearer),
        "the select goes back to the saved mode"
    );
    assert!(rendered(&mut visual, SETTINGS_SELECTOR).is_some());
}

#[gpui::test]
async fn confirming_a_mode_switch_deletes_the_saved_credentials(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (_view, mut visual) = open_with_saved_auth(
        cx,
        Auth::Bearer {
            token: BEARER_TOKEN.to_owned(),
        },
    );

    choose_auth(&mut visual, AuthKind::None);
    assert!(
        matches!(
            shown.borrow().last(),
            Some(FeedbackText::Question { body, .. }) if body.contains("Bearer")
        ),
        "the question names what is lost: {:?}",
        shown.borrow()
    );
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(saved_config().auth, Auth::None);
    assert_eq!(rendered(&mut visual, Field::BearerToken.selector()), None);
}

#[gpui::test]
async fn switching_away_from_a_mode_without_secrets_is_immediate(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_saved_auth(
        cx,
        Auth::Bearer {
            token: String::new(),
        },
    );

    choose_auth(&mut visual, AuthKind::Basic);

    assert_eq!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR), None);
    assert_eq!(saved_config().auth.kind(), AuthKind::Basic);
}

#[gpui::test]
async fn an_invalid_header_name_is_refused_inline_and_not_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_saved_auth(
        cx,
        Auth::Header {
            name: String::new(),
            value: String::new(),
        },
    );
    let before = saved_config_text();

    type_into(&mut visual, Field::HeaderName.selector(), "bad name");

    let error =
        refusal(&view, &visual, Row::AuthField(Field::HeaderName)).expect("the refusal is shown");
    assert!(error.starts_with("Header name must be "), "{error}");
    assert_eq!(saved_config_text(), before);
}

#[gpui::test]
async fn the_tls_switch_keeps_an_api_url_still_being_typed(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    type_without_leaving(
        &mut visual,
        Field::ApiUrl.selector(),
        "http://typed.test/v1",
    );

    click(&mut visual, TLS_SELECTOR);

    assert!(saved_config().tls_skip_verify);
    assert_eq!(
        saved_config().api_url.as_deref(),
        Some("http://typed.test/v1")
    );
}

#[gpui::test]
async fn the_attachments_switch_and_limits_are_saved_to_config(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    find_setting(&mut visual, "allow attachments");
    click(&mut visual, FILES_ENABLED_SELECTOR);
    assert!(!saved_config().files.enabled);
    click(&mut visual, FILES_ENABLED_SELECTOR);
    assert!(saved_config().files.enabled);

    find_setting(&mut visual, "per-file");
    let per_file = number_selector(NumberSetting::PerFileBytes);
    assert_eq!(input_text(&mut visual, per_file), "512", "in KB");
    type_into(&mut visual, per_file, " 1024 ");
    assert_eq!(saved_config().files.per_file_bytes, 1_048_576);

    find_setting(&mut visual, "per-message");
    type_into(
        &mut visual,
        number_selector(NumberSetting::PerMessageBytes),
        "2000",
    );
    assert_eq!(saved_config().files.per_message_bytes, 2_048_000);
}

#[gpui::test]
async fn the_context_values_are_saved_to_config(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);

    find_setting(&mut visual, "context size");
    type_into(
        &mut visual,
        number_selector(NumberSetting::ContextSize),
        "8192",
    );
    find_setting(&mut visual, "condense");
    click(&mut visual, CONDENSING_ENABLED_SELECTOR);
    find_setting(&mut visual, "condense at");
    type_into(
        &mut visual,
        number_selector(NumberSetting::TriggerPercent),
        "100",
    );
    find_setting(&mut visual, "kept verbatim");
    type_into(
        &mut visual,
        number_selector(NumberSetting::KeptMessages),
        "6",
    );
    find_setting(&mut visual, "summary api");
    type_into(
        &mut visual,
        SUMMARY_API_URL_SELECTOR,
        "http://summary.test/v1",
    );

    let saved = saved_config().summarization;
    assert_eq!(saved.context_size, 8192);
    assert!(!saved.enabled);
    assert_eq!(saved.trigger_percent, 100);
    assert_eq!(saved.keep_last, 6);
    assert_eq!(saved.api_url.as_deref(), Some("http://summary.test/v1"));

    type_into(&mut visual, SUMMARY_API_URL_SELECTOR, "");
    assert_eq!(saved_config().summarization.api_url, None);
}

#[gpui::test]
async fn an_out_of_range_limit_is_refused_inline_and_not_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    let config_file = || std::fs::read(adamantine_config::config_path()).ok();
    let before = config_file();

    let refused = [
        (
            "condense at",
            NumberSetting::TriggerPercent,
            "0",
            "Condense at % of context",
        ),
        (
            "condense at",
            NumberSetting::TriggerPercent,
            "101",
            "Condense at % of context",
        ),
        (
            "condense at",
            NumberSetting::TriggerPercent,
            "-5",
            "Condense at % of context",
        ),
        (
            "kept verbatim",
            NumberSetting::KeptMessages,
            "0",
            "Messages kept verbatim",
        ),
        (
            "context size",
            NumberSetting::ContextSize,
            "0",
            "Context size",
        ),
        (
            "per-file",
            NumberSetting::PerFileBytes,
            "0",
            "Per-file limit (KB)",
        ),
        (
            "per-file",
            NumberSetting::PerFileBytes,
            "-1",
            "Per-file limit (KB)",
        ),
        (
            "per-message",
            NumberSetting::PerMessageBytes,
            "0",
            "Per-message limit (KB)",
        ),
        (
            "per-message",
            NumberSetting::PerMessageBytes,
            "many",
            "Per-message limit (KB)",
        ),
    ];
    for (query, number, text, title) in refused {
        find_setting(&mut visual, query);
        type_into(&mut visual, number_selector(number), text);

        let error = refusal(&view, &visual, Row::Number(number)).expect("the refusal is shown");
        assert!(
            error.starts_with(&format!("{title} must be a whole number ")),
            "{error}"
        );
        assert_eq!(config_file(), before, "{text:?} was saved");
    }
}

#[gpui::test]
async fn max_consecutive_replies_shows_and_saves_the_group_chat_cap_from_1_to_50(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let cap = number_selector(NumberSetting::MaxConsecutiveReplies);
    open_settings(&mut visual);
    find_setting(&mut visual, "max consecutive replies");
    assert_eq!(input_text(&mut visual, cap), "6");

    for (typed, saved) in [("1", 1), (" 50 ", 50), ("12", 12)] {
        type_into(&mut visual, cap, typed);
        assert_eq!(saved_config().group_chat.max_consecutive_turns, saved);
    }
    for refused in ["0", "51", "-1", "many", ""] {
        type_into(&mut visual, cap, refused);

        let error = refusal(
            &view,
            &visual,
            Row::Number(NumberSetting::MaxConsecutiveReplies),
        )
        .expect("the refusal is shown");
        assert_eq!(
            error,
            format!("Max consecutive replies must be a whole number from 1 to 50, not {refused:?}")
        );
        assert_eq!(
            refusal_in_row(
                &view,
                &visual,
                Row::Number(NumberSetting::MaxConsecutiveReplies)
            )
            .as_deref(),
            Some("Must be a whole number from 1 to 50"),
            "the field shows what was typed"
        );
        assert_eq!(saved_config().group_chat.max_consecutive_turns, 12);
    }

    keys(&mut visual, "escape");
    open_settings(&mut visual);
    find_setting(&mut visual, "max consecutive replies");
    assert_eq!(input_text(&mut visual, cap), "12");
}

#[gpui::test]
async fn a_hand_edited_cap_above_50_shows_as_the_50_the_chain_uses(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.group_chat.max_consecutive_turns = 99;
    let startup = plaintext_startup();
    adamantine_config::save(&config).expect("config is saved");
    let (_, mut visual) = open_visual_app_with_config(cx, config, startup);
    let cap = number_selector(NumberSetting::MaxConsecutiveReplies);
    open_settings(&mut visual);
    find_setting(&mut visual, "max consecutive replies");

    assert_eq!(input_text(&mut visual, cap), "50");
}

#[gpui::test]
async fn the_speaker_nudge_is_saved_emptied_to_disable_it_and_reset(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let nudge = prompt_selector(PromptKind::SpeakerNudge);
    let shown = |visual: &VisualTestContext| {
        settings_modal(&view, visual)
            .read_with(visual, |s, cx| s.prompt_text(PromptKind::SpeakerNudge, cx))
    };
    open_settings(&mut visual);
    find_setting(&mut visual, "speaker nudge");
    activate_window(&mut visual);
    assert_eq!(shown(&visual), "[Write the next reply only as {{char}}.]");
    let reset = leak(prompt_reset_selector(PromptKind::SpeakerNudge));
    click(&mut visual, reset);
    assert_eq!(
        rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR),
        None,
        "there is nothing to reset"
    );

    click(&mut visual, nudge);
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "[Only {{char}} speaks.]");
    keys(&mut visual, filter_shortcut());
    assert_eq!(
        saved_config().group_chat.nudge_prompt,
        "[Only {{char}} speaks.]"
    );

    click(&mut visual, nudge);
    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, "backspace");
    keys(&mut visual, "escape");
    assert_eq!(saved_config().group_chat.nudge_prompt, "");

    open_settings(&mut visual);
    find_setting(&mut visual, "speaker nudge");
    assert_eq!(shown(&visual), "");
    assert_eq!(settings_error(&view, &visual), None);

    click(&mut visual, reset);
    assert_eq!(saved_config().group_chat.nudge_prompt, "", "it asks first");
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(
        saved_config().group_chat.nudge_prompt,
        "[Write the next reply only as {{char}}.]"
    );
}

#[gpui::test]
async fn an_invalid_summary_url_is_refused_inline_and_names_its_own_setting(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    find_setting(&mut visual, "summary api");

    type_into(&mut visual, SUMMARY_API_URL_SELECTOR, "not a url");

    let error = refusal(&view, &visual, Row::SummaryApiUrl).expect("the refusal is shown");
    assert!(error.starts_with("Summary API URL must start "), "{error}");
    assert_eq!(saved_config().summarization.api_url, None);
}

#[gpui::test]
async fn a_prompt_is_saved_on_leaving_expanded_and_reset_to_its_default(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let feedback = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    find_setting(&mut visual, "file summary prompt");
    activate_window(&mut visual);

    click(&mut visual, prompt_selector(PromptKind::File));
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "Two lines");
    keys(&mut visual, "enter");
    type_text(&mut visual, "of advice.");
    assert_eq!(
        saved_config().files.summary_prompt,
        FilesConfig::default().summary_prompt,
        "nothing is saved while the field is being typed in"
    );
    keys(&mut visual, filter_shortcut());
    assert_eq!(saved_config().files.summary_prompt, "Two lines\nof advice.");

    let collapsed = rendered(&mut visual, prompt_selector(PromptKind::File)).expect("shown");
    click(&mut visual, leak(prompt_expand_selector(PromptKind::File)));
    let expanded = rendered(&mut visual, prompt_selector(PromptKind::File)).expect("shown");
    assert!(expanded.size.height > collapsed.size.height);
    click(&mut visual, leak(prompt_expand_selector(PromptKind::File)));
    let collapsed_again = rendered(&mut visual, prompt_selector(PromptKind::File)).expect("shown");
    assert_eq!(collapsed_again.size.height, collapsed.size.height);

    click(&mut visual, leak(prompt_reset_selector(PromptKind::File)));
    assert!(
        matches!(
            feedback.borrow().last(),
            Some(FeedbackText::Question { body, .. })
                if body == "Replace your file summary prompt with the default?"
        ),
        "{:?}",
        feedback.borrow()
    );
    click(&mut visual, CONFIRM_CANCEL_SELECTOR);
    assert_eq!(saved_config().files.summary_prompt, "Two lines\nof advice.");

    click(&mut visual, leak(prompt_reset_selector(PromptKind::File)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(
        saved_config().files.summary_prompt,
        FilesConfig::default().summary_prompt
    );
    let shown = settings_modal(&view, &visual)
        .read_with(&visual, |s, cx| s.prompt_text(PromptKind::File, cx));
    assert_eq!(shown, FilesConfig::default().summary_prompt);
}

#[gpui::test]
async fn the_session_prompt_is_saved_reset_and_refused_when_blank(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    find_setting(&mut visual, "session summary prompt");
    activate_window(&mut visual);

    click(&mut visual, prompt_selector(PromptKind::Session));
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "Be terse.");
    keys(&mut visual, filter_shortcut());
    assert_eq!(saved_config().summarization.prompt, "Be terse.");

    click(&mut visual, prompt_selector(PromptKind::Session));
    keys(&mut visual, "ctrl-a");
    keys(&mut visual, "backspace");
    keys(&mut visual, filter_shortcut());
    let error =
        refusal(&view, &visual, Row::Prompt(PromptKind::Session)).expect("the refusal is shown");
    assert!(
        error.starts_with("Session summary prompt cannot be empty"),
        "{error}"
    );
    let status = leak(settings_status_selector(Row::Prompt(PromptKind::Session)));
    assert!(rendered(&mut visual, status).is_some());
    assert_eq!(saved_config().summarization.prompt, "Be terse.");

    click(
        &mut visual,
        leak(prompt_reset_selector(PromptKind::Session)),
    );
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert_eq!(
        saved_config().summarization.prompt,
        SummarizationConfig::default().prompt
    );
    assert_eq!(
        refusal(&view, &visual, Row::Prompt(PromptKind::Session)),
        None
    );
    assert!(rendered(&mut visual, status).is_none());
}

/// Sets the limit in the open Settings, which is closed afterwards as a user leaves it.
fn set_limit(visual: &mut VisualTestContext, query: &str, number: NumberSetting, text: &str) {
    open_settings(visual);
    find_setting(visual, query);
    type_into(visual, number_selector(number), text);
    keys(visual, "escape");
}

#[gpui::test]
async fn turning_attachments_off_in_settings_ends_every_way_of_attaching_and_on_restores_them(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual, _id) = open_chat(cx, "http://127.0.0.1:9/v1", &[]);
    assert!(rendered(&mut visual, ATTACH_SELECTOR).is_some());

    open_settings(&mut visual);
    find_setting(&mut visual, "allow attachments");
    click(&mut visual, FILES_ENABLED_SELECTOR);
    keys(&mut visual, "escape");

    assert_eq!(rendered(&mut visual, ATTACH_SELECTOR), None);
    focus_composer(&mut visual);
    press(&mut visual, ATTACH_FILES_KEYS);
    assert!(!visual.did_prompt_for_paths(), "the shortcut does nothing");
    assert_eq!(
        chat_note(&view, &visual).as_deref(),
        Some("Attachments are turned off.")
    );

    open_settings(&mut visual);
    find_setting(&mut visual, "allow attachments");
    click(&mut visual, FILES_ENABLED_SELECTOR);
    keys(&mut visual, "escape");

    assert!(rendered(&mut visual, ATTACH_SELECTOR).is_some());
}

#[gpui::test]
async fn the_trigger_set_in_settings_changes_when_the_next_send_condenses(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, "Fine.");
    summaries(&runtime, &server, summary_reply(), None);
    let _data_dir = isolated_data_dir();
    let texts = [long("one"), long("two"), long("three"), long("four")];
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[
            (Role::User, &texts[0]),
            (Role::Assistant, &texts[1]),
            (Role::User, &texts[2]),
            (Role::Assistant, &texts[3]),
        ],
    );

    set_limit(
        &mut visual,
        "condense at",
        NumberSetting::TriggerPercent,
        "100",
    );
    send(&mut visual, "Go on");
    wait_for_idle_chat(&view, &mut visual);
    assert!(stored_summaries(&id).is_empty(), "100% is not reached");
    assert!(prompts(&runtime, &server, false).is_empty());

    set_limit(
        &mut visual,
        "condense at",
        NumberSetting::TriggerPercent,
        "30",
    );
    send(&mut visual, "And then");
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());
    wait_for_idle_chat(&view, &mut visual);
    assert_eq!(stored_summaries(&id).len(), 1, "30% is crossed");
}

#[gpui::test]
async fn the_kept_messages_set_in_settings_change_how_much_is_condensed(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, &long("story").repeat(3));
    summaries(&runtime, &server, summary_reply(), None);
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );

    set_limit(
        &mut visual,
        "kept verbatim",
        NumberSetting::KeptMessages,
        "1",
    );
    send(&mut visual, "Tell me a story");
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());

    assert_eq!(
        stored_summaries(&id),
        [(SUMMARY.to_owned(), Some(2), vec![3])],
        "one kept message leaves the question above the summary, where two kept leave it below"
    );
}

#[gpui::test]
async fn turning_condensing_off_in_settings_stops_it_at_once(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, &long("story").repeat(3));
    summaries(&runtime, &server, summary_reply(), None);
    let _data_dir = isolated_data_dir();
    let (view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );

    open_settings(&mut visual);
    find_setting(&mut visual, "condense");
    click(&mut visual, CONDENSING_ENABLED_SELECTOR);
    keys(&mut visual, "escape");
    send(&mut visual, "Tell me a story");
    wait_for_idle_chat(&view, &mut visual);

    assert!(stored_summaries(&id).is_empty());
    assert!(prompts(&runtime, &server, false).is_empty());
}

#[gpui::test]
async fn the_summary_url_and_prompt_set_in_settings_shape_the_next_summary_request(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = streaming_backend(&runtime, &long("story").repeat(3));
    let summarizer = start_mock_backend(&runtime);
    summaries(&runtime, &summarizer, summary_reply(), None);
    let _data_dir = isolated_data_dir();
    let (_view, mut visual, id) = open_chat_configured(
        cx,
        condensing(),
        &mock_backend_url(&server),
        &[(Role::User, "Hello"), (Role::Assistant, "Hi")],
    );

    open_settings(&mut visual);
    find_setting(&mut visual, "summary api");
    type_into(
        &mut visual,
        SUMMARY_API_URL_SELECTOR,
        &mock_backend_url(&summarizer),
    );
    find_setting(&mut visual, "session summary prompt");
    activate_window(&mut visual);
    click(&mut visual, prompt_selector(PromptKind::Session));
    keys(&mut visual, "ctrl-a");
    type_text(&mut visual, "Answer in haiku.");
    keys(&mut visual, "escape");
    send(&mut visual, "Tell me a story");
    wait_until(&mut visual, |_| !stored_summaries(&id).is_empty());

    assert!(prompts(&runtime, &server, false).is_empty());
    let asked = conversation_prompts(&runtime, &summarizer);
    assert_eq!(asked.len(), 1);
    assert!(asked[0].contains("Answer in haiku."), "{}", asked[0]);
}

#[gpui::test]
async fn reset_clears_the_refusal_of_a_blank_prompt_even_when_the_default_is_already_saved(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    find_setting(&mut visual, "file summary prompt");
    activate_window(&mut visual);
    click(&mut visual, prompt_selector(PromptKind::File));
    keys(&mut visual, "ctrl-a");
    keys(&mut visual, "backspace");
    keys(&mut visual, filter_shortcut());
    assert!(
        refusal(&view, &visual, Row::Prompt(PromptKind::File)).is_some(),
        "the blank prompt is refused"
    );
    let default = FilesConfig::default().summary_prompt;
    assert_eq!(saved_config().files.summary_prompt, default);

    click(&mut visual, leak(prompt_reset_selector(PromptKind::File)));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(refusal(&view, &visual, Row::Prompt(PromptKind::File)), None);
    let shown = settings_modal(&view, &visual)
        .read_with(&visual, |s, cx| s.prompt_text(PromptKind::File, cx));
    assert_eq!(shown, default);
}

/// The Library's fixture, with the personas Charles and Dana and no default persona.
fn default_persona_startup() -> adamantine_gui::launch::Startup {
    let (startup, _) = library_startup();
    import_persona(&stored_database(), "Dana", "A reader.");
    startup
}

#[gpui::test]
async fn the_default_persona_select_lists_none_and_the_personas_and_saves_a_choice_at_once(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = default_persona_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let (charles, dana) = (persona_id("Charles"), persona_id("Dana"));
    open_settings_at(&mut visual, Section::General);
    let settings = settings_modal(&view, &visual);

    assert_eq!(
        settings.read_with(&visual, |s, _| s.persona_names()),
        ["Charles", "Dana"]
    );
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.chosen_default_persona(cx)),
        Some(None)
    );
    assert!(rendered(&mut visual, DEFAULT_PERSONA_MARKER_SELECTOR).is_none());

    pick(
        &mut visual,
        DEFAULT_PERSONA_SELECTOR,
        default_persona_option_selector(Some(&dana)),
    );
    assert_eq!(saved_config().default_persona, Some(dana.clone()));
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.chosen_default_persona(cx)),
        Some(Some(dana))
    );

    pick(
        &mut visual,
        DEFAULT_PERSONA_SELECTOR,
        default_persona_option_selector(Some(&charles)),
    );
    assert_eq!(saved_config().default_persona, Some(charles));
    pick(
        &mut visual,
        DEFAULT_PERSONA_SELECTOR,
        default_persona_option_selector(None),
    );
    assert_eq!(saved_config().default_persona, None);
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.chosen_default_persona(cx)),
        Some(None)
    );
}

#[gpui::test]
async fn a_refused_default_persona_write_says_why_and_keeps_the_shown_choice(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = default_persona_startup();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::General);
    let broken = "tls_skip_verify = nope\n";
    std::fs::write(adamantine_config::config_path(), broken).expect("config.toml is writable");

    pick(
        &mut visual,
        DEFAULT_PERSONA_SELECTOR,
        default_persona_option_selector(Some(&persona_id("Dana"))),
    );

    let error = settings_error(&view, &visual).expect("the refusal is shown");
    assert!(error.contains("config.toml"), "{error}");
    assert_eq!(
        std::fs::read_to_string(adamantine_config::config_path()).expect("readable"),
        broken,
        "the file is left as it was"
    );
    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.chosen_default_persona(cx)),
        Some(None),
        "the select still shows what is saved"
    );
}

#[gpui::test]
async fn a_default_persona_that_is_not_stored_is_marked_and_has_nothing_to_edit(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = default_persona_startup();
    adamantine_config::save(&Config {
        default_persona: Some(adamantine_core::persona::PersonaId::generate()),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::General);

    assert!(rendered(&mut visual, DEFAULT_PERSONA_MARKER_SELECTOR).is_some());
    assert_eq!(
        settings_modal(&view, &visual).read_with(&visual, |s, cx| s.chosen_default_persona(cx)),
        None,
        "no option is shown as chosen"
    );
    click(&mut visual, DEFAULT_PERSONA_EDIT_SELECTOR);
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_some()));
    assert!(library_closed(&view, &visual));
}

#[gpui::test]
async fn edit_beside_the_default_persona_opens_the_library_at_its_editor_without_showing_another_section(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = default_persona_startup();
    let dana = persona_id("Dana");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::General);
    pick(
        &mut visual,
        DEFAULT_PERSONA_SELECTOR,
        default_persona_option_selector(Some(&dana)),
    );

    let states = watch_library(&view, &mut visual, |library| {
        library.editor::<PersonaEditor>().is_some()
    });
    click(&mut visual, DEFAULT_PERSONA_EDIT_SELECTOR);
    wait_until(&mut visual, |visual| {
        !view.read_with(visual, |view, _| view.work_busy())
    });
    let frames = states.seen();

    assert!(view.read_with(&visual, |view, _| view.library().is_some()));
    assert!(
        frames
            .iter()
            .all(|frame| *frame == (adamantine_gui::library::Kind::Persona, true)),
        "{frames:?}"
    );
}

#[gpui::test]
async fn an_editor_in_place_of_settings_hands_on_the_focus_settings_was_to_give_back(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = default_persona_startup();
    adamantine_config::save(&Config {
        default_persona: Some(persona_id("Dana")),
        ..Config::default()
    })
    .expect("config is saved");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    let from_the_search_field: fn(&mut VisualTestContext) = |visual| {
        click(visual, SEARCH_FIELD_SELECTOR);
        click(visual, SETTINGS_BUTTON_SELECTOR);
    };
    let from_a_row: fn(&mut VisualTestContext) = |visual| {
        keys(visual, PANE_FOCUS_KEYS[0]);
        keys(visual, "down");
        keys(visual, OPEN_SETTINGS_KEYS);
    };
    for (origin, open) in [("search", from_the_search_field), ("row", from_a_row)] {
        open(&mut visual);
        // Where the focus is to return is known once Settings closes.
        keys(&mut visual, "escape");
        let focused = visual.update(|window, cx| window.focused(cx));
        assert!(!composer_focused(&view, &mut visual), "{origin}");

        open(&mut visual);
        click(&mut visual, DEFAULT_PERSONA_EDIT_SELECTOR);
        wait_until(&mut visual, |visual| {
            rendered(visual, EDITOR_CANCEL_SELECTOR).is_some()
        });
        click(&mut visual, EDITOR_CANCEL_SELECTOR);
        assert!(view.read_with(&visual, |view, _| view.settings_modal().is_some()));
        keys(&mut visual, "escape");

        assert!(!dialog_open(&mut visual));
        assert_eq!(
            visual.update(|window, cx| window.focused(cx)),
            focused,
            "{origin}"
        );
    }
}

#[gpui::test]
async fn edit_beside_the_default_persona_opens_its_editor_and_finishing_returns_to_settings(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = default_persona_startup();
    let dana = persona_id("Dana");
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::General);

    click(&mut visual, DEFAULT_PERSONA_EDIT_SELECTOR);
    assert!(
        view.read_with(&visual, |view, _| view.settings_modal().is_some()),
        "Edit… has no persona to open while none is the default"
    );
    assert!(library_closed(&view, &visual));

    pick(
        &mut visual,
        DEFAULT_PERSONA_SELECTOR,
        default_persona_option_selector(Some(&dana)),
    );
    click(&mut visual, DEFAULT_PERSONA_EDIT_SELECTOR);

    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Personas / Dana")
    );
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "Dana Scully");
    press(&mut visual, adamantine_gui::keyboard::SAVE_DRAFT_KEYS);
    assert!(library_closed(&view, &visual), "Save closes the Library");
    assert_eq!(breadcrumb(&view, &visual), "Settings / General");
    assert_eq!(
        stored_database()
            .find_persona("Dana Scully")
            .expect("read")
            .map(|(id, _)| id),
        Some(dana.clone())
    );
    assert_eq!(
        saved_config().default_persona,
        Some(dana),
        "a rename keeps the default persona"
    );

    click(&mut visual, DEFAULT_PERSONA_EDIT_SELECTOR);
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(library_closed(&view, &visual), "Cancel closes it too");
    assert_eq!(breadcrumb(&view, &visual), "Settings / General");
}

#[gpui::test]
async fn edit_beside_the_instruct_default_opens_its_editor_and_closing_it_returns_to_settings(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let chatml = builtin_instruct_presets()
        .into_iter()
        .find(|stored| stored.preset.name == "ChatML")
        .expect("ChatML is built in")
        .id;
    open_settings_at(&mut visual, Section::Generation);
    pick(
        &mut visual,
        preset_select_selector(PresetKind::Instruct),
        preset_option_selector(chatml),
    );

    click_in_settings(
        &mut visual,
        leak(preset_edit_selector(PresetKind::Instruct)),
    );
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| {
            view.library()
                .is_some_and(|library| library.read(cx).editor::<InstructEditor>().is_some())
        })
    });

    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Instruct presets / ChatML")
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(library_closed(&view, &visual));
    assert_eq!(breadcrumb(&view, &visual), "Settings / Generation");
}

#[gpui::test]
async fn a_refused_default_preset_write_says_why_and_shows_the_saved_preset(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Generation);
    let settings = settings_modal(&view, &visual);
    let saved = settings.read_with(&visual, |s, cx| s.chosen_preset(PresetKind::Reasoning, cx));
    assert!(saved.is_some(), "the saved preset is shown");
    assert_ne!(saved, Some(DEEPSEEK_REASONING_PRESET_ID));
    let broken = "tls_skip_verify = nope\n";
    std::fs::write(adamantine_config::config_path(), broken).expect("config.toml is writable");

    pick(
        &mut visual,
        preset_select_selector(PresetKind::Reasoning),
        preset_option_selector(DEEPSEEK_REASONING_PRESET_ID),
    );

    let error = settings_error(&view, &visual).expect("the refusal is shown");
    assert!(error.contains("config.toml"), "{error}");
    assert_eq!(
        std::fs::read_to_string(adamantine_config::config_path()).expect("readable"),
        broken,
        "the file is left as it was"
    );
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.chosen_preset(PresetKind::Reasoning, cx)),
        saved,
        "the select shows the saved preset again"
    );
}

#[gpui::test]
async fn choices_made_before_the_first_is_written_are_all_saved_in_order(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Generation);
    let choose_without_waiting = |visual: &mut VisualTestContext, kind, id: uuid::Uuid| {
        for selector in [
            preset_select_selector(kind),
            leak(preset_option_selector(id)),
        ] {
            let bounds = rendered(visual, selector).expect("the select is drawn");
            visual.simulate_click(bounds.center(), Modifiers::none());
            visual.run_until_parked();
        }
    };

    let instruct = builtin_instruct_presets()
        .into_iter()
        .find(|preset| preset.id != DEFAULT_INSTRUCT_PRESET_ID)
        .expect("there is another built-in")
        .id;
    let held = HeldConfigWrite::new();

    choose_without_waiting(
        &mut visual,
        PresetKind::Reasoning,
        DEEPSEEK_REASONING_PRESET_ID,
    );
    choose_without_waiting(&mut visual, PresetKind::Instruct, instruct);
    choose_without_waiting(&mut visual, PresetKind::Reasoning, OFF_REASONING_PRESET_ID);
    assert!(held.release());
    settle_stored_work(&mut visual);

    let saved = saved_config();
    assert_eq!(saved.instruct_preset, Some(instruct.to_string()));
    assert_eq!(
        saved.reasoning_preset,
        Some(OFF_REASONING_PRESET_ID.to_string())
    );
    assert_eq!(
        settings_modal(&view, &visual)
            .read_with(&visual, |s, cx| s.chosen_preset(PresetKind::Reasoning, cx)),
        Some(OFF_REASONING_PRESET_ID)
    );
}

#[gpui::test]
async fn a_default_preset_that_is_not_stored_warns_naming_the_one_used_until_another_is_chosen(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let config = Config {
        instruct_preset: Some(uuid::Uuid::new_v4().to_string()),
        ..Config::default()
    };
    let startup = plaintext_startup();
    adamantine_config::save(&config).expect("config is saved");
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    open_settings_at(&mut visual, Section::Generation);
    let settings = settings_modal(&view, &visual);

    assert_eq!(
        settings.read_with(&visual, |s, cx| s.preset_warning(PresetKind::Instruct, cx)),
        Some("The chosen preset no longer exists; using \"Mistral V3-Tekken\"".to_owned())
    );
    assert!(
        rendered(
            &mut visual,
            leak(settings_status_selector(Row::DefaultPreset(
                PresetKind::Instruct
            )))
        )
        .is_some()
    );
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.preset_warning(PresetKind::Context, cx)),
        None
    );
    let below = leak(settings_row_selector(Row::DefaultPreset(
        PresetKind::Context,
    )));
    let warned = bounds_of(&mut visual, below);

    pick(
        &mut visual,
        preset_select_selector(PresetKind::Instruct),
        preset_option_selector(DEFAULT_INSTRUCT_PRESET_ID),
    );
    assert_eq!(
        settings.read_with(&visual, |s, cx| s.preset_warning(PresetKind::Instruct, cx)),
        None
    );
    assert_eq!(
        rendered(
            &mut visual,
            leak(settings_status_selector(Row::DefaultPreset(
                PresetKind::Instruct
            )))
        ),
        None
    );
    assert_eq!(bounds_of(&mut visual, below), warned);
}

#[gpui::test]
async fn edit_beside_the_context_default_opens_its_editor_and_closing_it_returns_to_settings(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Generation);

    click_in_settings(&mut visual, leak(preset_edit_selector(PresetKind::Context)));
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| {
            view.library()
                .is_some_and(|library| library.read(cx).editor::<ContextEditor>().is_some())
        })
    });

    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Context presets / Default")
    );
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(library_closed(&view, &visual));
    assert_eq!(breadcrumb(&view, &visual), "Settings / Generation");
}

#[gpui::test]
async fn edit_beside_the_reasoning_default_opens_its_editor_once_every_kind_is_listed(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Generation);
    pick(
        &mut visual,
        preset_select_selector(PresetKind::Reasoning),
        preset_option_selector(DEEPSEEK_REASONING_PRESET_ID),
    );

    click_in_settings(
        &mut visual,
        leak(preset_edit_selector(PresetKind::Reasoning)),
    );
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| {
            view.library()
                .is_some_and(|library| library.read(cx).editor::<ReasoningEditor>().is_some())
        })
    });

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Reasoning presets / DeepSeek")
    );
    let library = view.read_with(&visual, |view, _| view.library().cloned().unwrap());
    let listed = library.read_with(&visual, |library, _| library.rail_labels());
    for kind in ["Instruct presets", "Context presets", "Reasoning presets"] {
        assert!(
            listed
                .iter()
                .any(|label| label.starts_with(&format!("{kind}, "))
                    && *label != format!("{kind}, 0")),
            "{listed:?}"
        );
    }
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert_eq!(breadcrumb(&view, &visual), "Settings / Generation");
}

#[gpui::test]
async fn edit_says_why_when_the_presets_could_not_be_read(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    corrupt_the_default_instruct_preset();
    let (view, mut visual) = open_visual_app_with(cx, startup);
    open_settings_at(&mut visual, Section::Generation);

    click_in_settings(
        &mut visual,
        leak(preset_edit_selector(PresetKind::Instruct)),
    );

    assert_toast_text(&shown, "Could not open the preset editor");
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_some()));
    assert!(library_closed(&view, &visual));
}

#[gpui::test]
async fn saving_the_instruct_default_edited_from_settings_stores_it_and_returns_to_settings(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Generation);
    click_in_settings(
        &mut visual,
        leak(preset_edit_selector(PresetKind::Instruct)),
    );
    wait_until(&mut visual, |visual| {
        view.read_with(visual, |view, cx| {
            view.library()
                .is_some_and(|library| library.read(cx).editor::<InstructEditor>().is_some())
        })
    });
    click(&mut visual, EDITOR_NAME_SELECTOR);
    press(&mut visual, SELECT_ALL_KEYS);
    type_into_focus(&mut visual, "My Tekken");

    click(&mut visual, EDITOR_SAVE_SELECTOR);
    wait_until(&mut visual, |visual| library_closed(&view, visual));

    assert_eq!(breadcrumb(&view, &visual), "Settings / Generation");
    assert_eq!(
        stored_database()
            .get_preset::<InstructPreset>(DEFAULT_INSTRUCT_PRESET_ID)
            .expect("the default is stored")
            .preset
            .name,
        "My Tekken"
    );
}

#[gpui::test]
async fn a_connection_test_keeps_its_row_the_height_it_had_and_gives_a_failure_under_details(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    mock_models(&runtime, &server, ResponseTemplate::new(401));
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);
    let row = leak(settings_row_selector(Row::TestConnection));
    let idle = bounds_of(&mut visual, row);

    let report = test_the_connection(&view, &mut visual);

    assert_eq!(bounds_of(&mut visual, row), idle);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    draw_next_frame(&mut visual);
    click_in_settings(
        &mut visual,
        leak(settings_status_details_selector(Row::TestConnection)),
    );
    let message = report.message().expect("a result is shown");
    assert_eq!(message.lines().next(), Some("The server answered 401"));
    assert_report_text(&shown, "Test connection", &[&message]);
}

#[gpui::test]
async fn a_connection_test_with_nothing_listening_leads_with_that_and_not_the_address(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    // Nothing listens on the discard port.
    let address = "http://127.0.0.1:9/v1";
    let (view, mut visual) = open_chatting(cx, address, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);

    let message = test_the_connection(&view, &mut visual)
        .message()
        .expect("a result is shown");

    let (first, rest) = message.split_once('\n').expect("the rest is under Details");
    assert_eq!(
        first,
        "Could not reach the server: nothing is running at this address"
    );
    assert!(rest.contains(address), "{rest}");
}

#[gpui::test]
async fn a_connection_test_says_a_token_that_cannot_be_sent_in_a_plain_sentence(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let auth = Auth::Bearer {
        token: "hunter2\n".to_owned(),
    };
    let (view, mut visual) = open_with_saved_auth(cx, auth);

    let message = test_the_connection(&view, &mut visual)
        .message()
        .expect("a result is shown");

    let (first, rest) = message.split_once('\n').expect("the rest is under Details");
    assert_eq!(
        first,
        "The header value or token has a character that cannot be sent, such as a line break"
    );
    assert!(rest.contains("invalid header value"), "{rest}");
}

#[gpui::test]
async fn a_refused_connection_test_leads_with_the_servers_reason(cx: &mut TestAppContext) {
    let runtime = Runtime::new().expect("test runtime starts");
    let server = runtime.block_on(MockServer::start());
    let body = json!({ "error": { "code": 500, "message": "Internal error" } });
    let refusal = ResponseTemplate::new(500).set_body_json(body);
    mock_models(&runtime, &server, refusal);
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_pointing_at(cx, &server, Environment::default());
    open_settings_at(&mut visual, Section::Connection);

    let message = test_the_connection(&view, &mut visual)
        .message()
        .expect("a result is shown");

    let (first, rest) = message.split_once('\n').expect("the rest is under Details");
    assert_eq!(first, "The server answered 500: Internal error");
    for named in [server.uri().as_str(), r#""message":"Internal error""#] {
        assert!(rest.contains(named), "{named:?} is not in {rest:?}");
    }
}

#[gpui::test]
async fn a_refused_text_stays_in_its_field_with_the_reason_beside_it_and_moves_no_row(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    open_settings_at(&mut visual, Section::Connection);
    let rows: Vec<_> = [Row::ApiUrl, Row::Authentication, Row::TlsSkipVerify]
        .map(|row| leak(settings_row_selector(row)))
        .into();
    let before: Vec<_> = rows.iter().map(|row| bounds_of(&mut visual, row)).collect();

    type_into(&mut visual, Field::ApiUrl.selector(), "localhost 8080");

    let after: Vec<_> = rows.iter().map(|row| bounds_of(&mut visual, row)).collect();
    assert_eq!(after, before);
    assert_eq!(shown_field(&view, &visual, Field::ApiUrl), "localhost 8080");
    let reason = refusal(&view, &visual, Row::ApiUrl).expect("the refusal is shown");
    assert!(rendered(&mut visual, leak(settings_status_selector(Row::ApiUrl))).is_some());
    assert_eq!(settings_error(&view, &visual), None);

    click(&mut visual, section_selector(Section::General));
    assert!(rendered(&mut visual, leak(settings_status_selector(Row::ApiUrl))).is_none());
    click(&mut visual, section_selector(Section::Connection));
    assert_eq!(refusal(&view, &visual, Row::ApiUrl).as_ref(), Some(&reason));
    draw_next_frame(&mut visual);
    click(
        &mut visual,
        leak(settings_status_details_selector(Row::ApiUrl)),
    );
    let in_row = refusal_in_row(&view, &visual, Row::ApiUrl).expect("the row says it");
    assert_report_text(&shown, "API URL", &[&in_row]);
}

/// Types `text` into the input at `selector` in place of its text, without committing it and
/// without waiting for the writes under way.
fn type_unsettled(visual: &mut VisualTestContext, selector: &'static str, text: &str) {
    activate_window(visual);
    click_unsettled(visual, selector);
    visual.simulate_keystrokes(SELECT_ALL_KEYS);
    visual.simulate_input(text);
    visual.run_until_parked();
}

fn shown_field(view: &Entity<AppView>, visual: &VisualTestContext, field: Field) -> String {
    settings_modal(view, visual).read_with(visual, |settings, cx| settings.field(field, cx).value)
}

#[gpui::test]
async fn text_typed_while_the_write_of_another_setting_runs_is_kept(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Basic);
    click(&mut visual, section_selector(Section::Appearance));
    let held = HeldConfigWrite::new();

    click_unsettled(&mut visual, THEME_SELECTOR);
    click_unsettled(&mut visual, leak(theme_option_selector(&ThemeChoice::Dark)));
    click_unsettled(&mut visual, section_selector(Section::Connection));
    type_unsettled(&mut visual, Field::BasicUsername.selector(), "ada");
    assert!(held.release());
    settle_stored_work(&mut visual);

    assert_eq!(saved_config().appearance.theme, ThemeChoice::Dark);
    assert_eq!(shown_field(&view, &visual, Field::BasicUsername), "ada");
}

#[gpui::test]
async fn text_typed_on_after_it_was_entered_survives_the_write_of_what_was_entered(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let held = HeldConfigWrite::new();

    type_unsettled(&mut visual, Field::ApiUrl.selector(), "http://a.test/v1");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    visual.simulate_input("/more");
    visual.run_until_parked();
    assert!(held.release());
    settle_stored_work(&mut visual);

    assert_eq!(saved_config().api_url.as_deref(), Some("http://a.test/v1"));
    assert_eq!(
        shown_field(&view, &visual, Field::ApiUrl),
        "http://a.test/v1/more"
    );
}

#[gpui::test]
async fn an_entered_text_shows_as_it_was_saved_and_is_not_written_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let url = Field::ApiUrl.selector();
    let default = input_text(&mut visual, url);
    let kept = number_selector(NumberSetting::KeptMessages);

    type_into(&mut visual, url, " http://a.test/v1 ");
    assert_eq!(
        shown_field(&view, &visual, Field::ApiUrl),
        "http://a.test/v1"
    );
    type_into(&mut visual, url, "");
    assert_eq!(shown_field(&view, &visual, Field::ApiUrl), default);
    find_setting(&mut visual, "kept verbatim");
    type_into(&mut visual, kept, "007");
    assert_eq!(input_text(&mut visual, kept), "7");

    let edited_by_hand = format!("{}# by hand\n", saved_config_text());
    std::fs::write(adamantine_config::config_path(), &edited_by_hand).expect("config is written");
    keys(&mut visual, "escape");
    assert_eq!(saved_config_text(), edited_by_hand);
}

#[gpui::test]
async fn text_typed_back_to_what_failed_to_be_written_is_kept(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    choose_auth(&mut visual, AuthKind::Basic);
    let readable = saved_config_text();
    let held = HeldConfigWrite::new();
    type_unsettled(&mut visual, Field::ApiUrl.selector(), "http://a.test/v1");
    press_unsettled(&mut visual, "enter");
    visual.simulate_input("/more");
    visual.run_until_parked();
    std::fs::write(adamantine_config::config_path(), "api_url = nope").expect("config is broken");
    assert!(held.release());
    settle_stored_work(&mut visual);
    std::fs::write(adamantine_config::config_path(), readable).expect("config is repaired");

    type_unsettled(&mut visual, Field::ApiUrl.selector(), "http://a.test/v1");
    visual.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.change_setting(SettingChange::Theme(ThemeChoice::Dark), window, cx);
        });
    });
    settle_stored_work(&mut visual);

    assert_eq!(saved_config().appearance.theme, ThemeChoice::Dark);
    assert_eq!(
        shown_field(&view, &visual, Field::ApiUrl),
        "http://a.test/v1"
    );
}

#[gpui::test]
async fn only_the_text_entered_last_is_answered_beside_its_row(cx: &mut TestAppContext) {
    const REFUSED: &str = "localhost 8080";
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let saved = shown_field(&view, &visual, Field::ApiUrl);
    for (first, last) in [(REFUSED, saved.as_str()), ("http://a.test/v1", REFUSED)] {
        let held = HeldConfigWrite::new();

        for text in [first, last] {
            type_unsettled(&mut visual, Field::ApiUrl.selector(), text);
            press_unsettled(&mut visual, "enter");
        }
        assert!(held.release());
        settle_stored_work(&mut visual);

        assert_eq!(shown_field(&view, &visual, Field::ApiUrl), last);
        assert_eq!(
            refusal(&view, &visual, Row::ApiUrl).is_some(),
            last == REFUSED,
            "{first:?}, then {last:?}"
        );
    }
}

#[gpui::test]
async fn a_refusal_for_a_row_no_longer_offered_shows_in_the_header(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let basic = Auth::Basic {
        username: String::new(),
        password: String::new(),
    };
    let (view, mut visual) = open_with_saved_auth(cx, basic);
    adamantine_config::save(&Config {
        auth: Auth::Bearer {
            token: String::new(),
        },
        ..Config::default()
    })
    .expect("config is saved");

    type_into(&mut visual, Field::BasicUsername.selector(), "ada");

    let error = settings_error(&view, &visual).expect("the header says why");
    assert!(
        error.starts_with("Not saved: Username does not apply to "),
        "{error}"
    );
}

#[gpui::test]
async fn a_text_refused_after_settings_closed_is_reported_as_not_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    for reopened in [true, false] {
        open_settings_at(&mut visual, Section::Connection);
        type_unsettled(&mut visual, Field::ApiUrl.selector(), "localhost 8080");
        let held = HeldConfigWrite::new();
        press_unsettled(&mut visual, "escape");
        if reopened {
            press_unsettled(&mut visual, OPEN_SETTINGS_KEYS);
        }
        assert!(held.release());
        settle_stored_work(&mut visual);

        assert_eq!(sidebar_error(&view, &visual), None);
        if reopened {
            assert_eq!(refusal(&view, &visual, Row::ApiUrl), None);
            let error = settings_error(&view, &visual).expect("the refusal is reported");
            assert!(
                error.starts_with("Not saved: API URL must start"),
                "{error}"
            );
        }
        assert_eq!(toast_count(&mut visual), usize::from(!reopened));
    }

    let report = report_of_the_toast(&mut visual, &shown, "Setting not saved");
    assert!(report.starts_with("API URL must start"), "{report}");

    open_settings_at(&mut visual, Section::Connection);
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert_eq!(toast_count(&mut visual), 0);
}

/// What the Details of the only toast say, which is the last one shown and called `title`.
fn report_of_the_toast(
    visual: &mut VisualTestContext,
    shown: &RefCell<Vec<FeedbackText>>,
    title: &'static str,
) -> String {
    assert_eq!(toast_count(visual), 1);
    assert_toast_text(shown, title);
    advance_feedback_clock(visual, Duration::from_secs(1));
    click(visual, FEEDBACK_DETAILS_SELECTOR);
    let Some(FeedbackText::Report {
        title: reported,
        body,
    }) = shown.borrow_mut().pop()
    else {
        panic!("Details shows a report");
    };
    assert_eq!(reported, title);
    keys(visual, "escape");
    advance_feedback_clock(visual, Duration::from_secs(1));
    body.to_string()
}

#[gpui::test]
async fn an_action_not_started_after_settings_closed_is_reported_under_that_title(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    type_without_leaving(&mut visual, Field::ApiUrl.selector(), "localhost 8080");
    click(&mut visual, section_selector(Section::DataSecurity));
    let held = HeldConfigWrite::new();
    let days = number_selector(NumberSetting::KeepAllDays);
    type_without_leaving(&mut visual, days, "many");
    click_unsettled(&mut visual, BACK_UP_NOW_SELECTOR);
    press_unsettled(&mut visual, "escape");

    assert!(held.release());
    settle_stored_work(&mut visual);

    assert_eq!(sidebar_error(&view, &visual), None);
    let report = report_of_the_toast(&mut visual, &shown, "Not started");
    assert!(
        report.starts_with("Back up now: Keep all (days) must be "),
        "{report}"
    );
    assert!(report.contains("Not saved: API URL must "), "{report}");
}

#[gpui::test]
async fn a_write_that_fails_whole_after_settings_closed_names_the_setting(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    type_unsettled(
        &mut visual,
        Field::ApiUrl.selector(),
        "http://localhost:8080",
    );
    std::fs::write(adamantine_config::config_path(), "[backup\n").expect("config is damaged");

    press_unsettled(&mut visual, "escape");
    settle_stored_work(&mut visual);

    assert_eq!(sidebar_error(&view, &visual), None);
    let report = report_of_the_toast(&mut visual, &shown, "Setting not saved");
    assert!(report.starts_with("API URL: failed to parse "), "{report}");
}

#[gpui::test]
async fn a_text_whose_whole_write_failed_is_marked_in_its_row_until_it_is_saved(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let config = std::fs::read(adamantine_config::config_path()).unwrap_or_default();
    std::fs::write(adamantine_config::config_path(), "[backup\n").expect("config is damaged");
    let url = "http://typed.test/v1";
    type_without_leaving(&mut visual, Field::ApiUrl.selector(), url);
    let places = |visual: &mut VisualTestContext| {
        [Row::ApiUrl, Row::TlsSkipVerify]
            .map(|row| bounds_of(visual, leak(settings_row_selector(row))))
    };
    let before = places(&mut visual);
    keys(&mut visual, "tab");
    settle_stored_work(&mut visual);
    std::fs::write(adamantine_config::config_path(), config).expect("config is repaired");

    click(&mut visual, TLS_SELECTOR);
    settle_stored_work(&mut visual);

    let refusal = |view, visual: &VisualTestContext| {
        settings_modal(view, visual).read_with(visual, |settings, _| {
            settings.refusal(Row::ApiUrl).map(str::to_owned)
        })
    };
    let reason = refusal(&view, &visual).expect("the row says that the text is not saved");
    assert!(reason.starts_with("API URL: failed to parse "), "{reason}");
    assert_eq!(shown_field(&view, &visual, Field::ApiUrl), url);
    assert_eq!(places(&mut visual), before, "no row moves");

    click(&mut visual, Field::ApiUrl.selector());
    keys(&mut visual, "tab");
    settle_stored_work(&mut visual);
    assert_eq!(refusal(&view, &visual), None);
    assert_eq!(saved_config().api_url.as_deref(), Some(url));
}

#[gpui::test]
async fn a_switch_that_could_not_be_saved_is_named_by_its_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::DataSecurity);
    let held = HeldConfigWrite::new();
    click_unsettled(&mut visual, BACKUPS_ENABLED_SELECTOR);
    press_unsettled(&mut visual, "escape");
    // The write waits for the held one, so it finds the file damaged with Settings closed.
    std::fs::write(adamantine_config::config_path(), "[backup\n").expect("config is damaged");
    assert!(held.release());
    settle_stored_work(&mut visual);

    assert_eq!(sidebar_error(&view, &visual), None);
    let report = report_of_the_toast(&mut visual, &shown, "Setting not saved");
    assert!(
        report.starts_with("Automatic backups: failed to parse "),
        "{report}"
    );
}

#[gpui::test]
async fn the_setting_not_saved_toast_goes_once_that_setting_is_saved(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let held = HeldConfigWrite::new();
    type_unsettled(&mut visual, Field::ApiUrl.selector(), "localhost 8080");
    press_unsettled(&mut visual, "escape");
    assert!(held.release());
    settle_stored_work(&mut visual);
    assert_eq!(toast_count(&mut visual), 1);
    assert_toast_text(&shown, "Setting not saved");

    let good_url = "http://localhost:8080".to_owned();
    for (change, toasts) in [
        (SettingChange::Theme(ThemeChoice::Dark), 1),
        (SettingChange::ApiUrl(good_url), 0),
    ] {
        visual.update(|window, cx| {
            view.update(cx, |view, cx| view.change_setting(change, window, cx));
        });
        settle_stored_work(&mut visual);
        advance_feedback_clock(&visual, Duration::from_secs(1));
        assert_eq!(toast_count(&mut visual), toasts);
    }
}

#[gpui::test]
async fn a_change_saved_right_after_a_refused_one_leaves_the_toast_about_that(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    let held = HeldConfigWrite::new();
    type_unsettled(&mut visual, Field::ApiUrl.selector(), "localhost 8080");
    click_unsettled(&mut visual, TLS_SELECTOR);
    press_unsettled(&mut visual, "escape");
    assert!(held.release());
    settle_stored_work(&mut visual);
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert!(saved_config().tls_skip_verify);
    let report = report_of_the_toast(&mut visual, &shown, "Setting not saved");
    assert!(report.starts_with("API URL must "), "{report}");
}

/// Saves `change` as a dialog other than Settings would, and lets a toast that is over fade.
fn save_with_settings_closed(
    view: &Entity<AppView>,
    visual: &mut VisualTestContext,
    change: SettingChange,
) {
    visual.update(|window, cx| {
        view.update(cx, |view, cx| view.change_setting(change, window, cx));
    });
    settle_stored_work(visual);
    advance_feedback_clock(visual, Duration::from_secs(1));
}

fn keep_all_days(days: &str) -> SettingChange {
    SettingChange::Number(NumberSetting::KeepAllDays, days.to_owned())
}

#[gpui::test]
async fn the_toast_names_every_setting_not_saved_until_each_is_saved(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    for at_once in [true, false] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
        if at_once {
            open_settings_at(&mut visual, Section::Connection);
            let held = HeldConfigWrite::new();
            type_unsettled(&mut visual, Field::ApiUrl.selector(), "localhost 8080");
            click_unsettled(&mut visual, section_selector(Section::DataSecurity));
            let days = number_selector(NumberSetting::KeepAllDays);
            type_unsettled(&mut visual, days, "many");
            press_unsettled(&mut visual, "escape");
            assert!(held.release());
            settle_stored_work(&mut visual);
        } else {
            let url = SettingChange::ApiUrl("localhost 8080".to_owned());
            for refused in [url, keep_all_days("many")] {
                save_with_settings_closed(&view, &mut visual, refused);
            }
        }

        let report = report_of_the_toast(&mut visual, &shown, "Setting not saved");
        let lines: Vec<_> = report.lines().collect();
        assert_eq!(lines.len(), 2, "{report}");
        assert!(lines[0].starts_with("API URL must start "), "{report}");
        assert!(lines[1].starts_with("Keep all (days) must be "), "{report}");

        save_with_settings_closed(&view, &mut visual, keep_all_days("7"));
        let report = report_of_the_toast(&mut visual, &shown, "Setting not saved");
        assert!(report.starts_with("API URL must start "), "{report}");
        assert!(!report.contains("Keep all (days)"), "{report}");

        let url = SettingChange::ApiUrl("http://localhost:8080".to_owned());
        save_with_settings_closed(&view, &mut visual, url);
        assert_eq!(toast_count(&mut visual), 0);
    }
}

#[gpui::test]
async fn a_toast_closed_by_hand_stays_closed_while_a_setting_it_named_is_saved(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let url = SettingChange::ApiUrl("localhost 8080".to_owned());
    for refused in [url, keep_all_days("many")] {
        save_with_settings_closed(&view, &mut visual, refused);
    }
    click(&mut visual, FEEDBACK_CLOSE_SELECTOR);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 0);

    save_with_settings_closed(&view, &mut visual, keep_all_days("7"));

    assert_eq!(toast_count(&mut visual), 0);
}

#[gpui::test]
async fn templates_not_forgotten_leave_a_setting_not_saved_in_the_toast(cx: &mut TestAppContext) {
    const TITLE: &str = "Could not forget the dismissed templates";
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    let db = stored_database();
    db.record_template_dismissal("a template")
        .expect("dismissed");
    db.execute_batch(
        "CREATE TRIGGER refuse_forget BEFORE DELETE ON dismissed_template_prompts
         BEGIN SELECT RAISE(ABORT, 'refused by test'); END;",
    )
    .expect("the trigger is created");
    open_settings_at(&mut visual, Section::Connection);
    let held = HeldConfigWrite::new();
    type_unsettled(&mut visual, Field::ApiUrl.selector(), "localhost 8080");
    click_unsettled(&mut visual, section_selector(Section::Generation));
    scroll_settings_to(&mut visual, FORGET_DISMISSED_TEMPLATES_SELECTOR);
    click_unsettled(&mut visual, FORGET_DISMISSED_TEMPLATES_SELECTOR);
    press_unsettled(&mut visual, "escape");
    assert!(held.release());
    settle_stored_work(&mut visual);

    let report = report_of_the_toast(&mut visual, &shown, TITLE);
    assert!(report.contains("refused by test"), "{report}");
    assert!(
        report.contains("\n\nNot saved: API URL must start "),
        "{report}"
    );

    let url = SettingChange::ApiUrl("http://localhost:8080".to_owned());
    save_with_settings_closed(&view, &mut visual, url);
    let report = report_of_the_toast(&mut visual, &shown, TITLE);
    assert!(report.contains("refused by test"), "{report}");
    assert!(!report.contains("API URL"), "{report}");
}

#[gpui::test]
async fn closing_over_a_setting_that_cannot_be_saved_asks_once_and_cancel_keeps_it(
    cx: &mut TestAppContext,
) {
    let shown = capture_feedback(cx);
    for (typed, damaged) in [("localhost 8080", false), ("http://typed.test/v1", true)] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
        open_settings_at(&mut visual, Section::Connection);
        type_without_leaving(&mut visual, Field::ApiUrl.selector(), typed);
        if damaged {
            std::fs::write(adamantine_config::config_path(), "[backup\n")
                .expect("config is damaged");
        }
        let question = "The setting \"API URL\" is not saved. Closing discards it.";

        assert_eq!(
            close_and_wait_for_the_question(&mut visual, &shown),
            question,
            "{typed}"
        );
        click(&mut visual, CONFIRM_CANCEL_SELECTOR);
        settle_stored_work(&mut visual);
        assert_eq!(shown_field(&view, &visual, Field::ApiUrl), typed);

        assert_eq!(
            close_and_wait_for_the_question(&mut visual, &shown),
            question,
            "{typed}"
        );
        click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
        wait_until(&mut visual, |visual| {
            visual.windows().is_empty()
                || rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
                || rendered(visual, CLOSE_WITHOUT_BACKUP_SELECTOR).is_some()
        });
        if damaged {
            // The backup reads its settings from the damaged file.
            click(&mut visual, CLOSE_WITHOUT_BACKUP_SELECTOR);
            wait_until(&mut visual, |visual| {
                visual.windows().is_empty() || rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
            });
        }
        assert!(
            visual.windows().is_empty(),
            "{typed}: nothing is asked again"
        );
    }
}

#[gpui::test]
async fn a_refused_setting_changed_after_discard_is_asked_about_again(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let shown = capture_feedback(cx);
    let (_view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings_at(&mut visual, Section::Connection);
    type_without_leaving(&mut visual, Field::ApiUrl.selector(), "localhost 8080");
    click(&mut visual, section_selector(Section::DataSecurity));
    let days = number_selector(NumberSetting::KeepAllDays);
    type_without_leaving(&mut visual, days, "many");
    let question = "The settings \"API URL\" and \"Keep all (days)\" are not saved. \
                    Closing discards them.";
    assert_eq!(
        close_and_wait_for_the_question(&mut visual, &shown),
        question
    );

    shown.borrow_mut().clear();
    let held = HeldConfigWrite::new();
    click_unsettled(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    type_unsettled(&mut visual, days, "lots");
    assert!(held.release());
    assert_eq!(wait_for_the_question(&mut visual, &shown), question);

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    wait_until(&mut visual, |visual| {
        visual.windows().is_empty() || rendered(visual, CONFIRM_ACCEPT_SELECTOR).is_some()
    });
    assert!(
        visual.windows().is_empty(),
        "the same values are not asked about again"
    );
}

#[gpui::test]
async fn the_settings_search_has_a_button_that_clears_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
    open_settings(&mut visual);
    find_setting(&mut visual, "summary");

    let field = bounds_of(&mut visual, SEARCH_SELECTOR);
    let clear = point(field.right() - px(20.), field.center().y);
    click_at(&mut visual, clear, 1);

    let settings = settings_modal(&view, &visual);
    assert_eq!(settings.read_with(&visual, |s, cx| s.query(cx)), "");
}

#[gpui::test]
async fn text_typed_in_settings_is_saved_however_the_window_goes_while_another_operation_runs(
    cx: &mut TestAppContext,
) {
    for by_the_platform in [false, true] {
        let _data_dir = isolated_data_dir();
        let (view, mut visual) = open_visual_app_with(cx, plaintext_startup());
        let _rebuilding = view
            .read_with(&visual, |view, _| {
                view.data_operations().begin(DataOperation::RebuildIndex)
            })
            .expect("nothing else runs");
        open_settings_at(&mut visual, Section::Connection);
        type_without_leaving(&mut visual, Field::ApiUrl.selector(), "http://left.test/v1");

        if by_the_platform {
            cx.quit();
        } else {
            assert!(!visual.simulate_close(), "the close waits for the backup");
            visual.run_until_parked();
            assert!(visual.simulate_close(), "asking again closes at once");
            settle_stored_work(&mut visual);
        }

        assert_eq!(
            saved_config().api_url.as_deref(),
            Some("http://left.test/v1"),
            "{by_the_platform}"
        );
    }
}
