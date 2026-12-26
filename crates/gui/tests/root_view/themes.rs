//! Themes reach the window through the theme installer, each built from scratch: the built-in
//! Light and Dark, and the theme files of the data directory's themes folder, picked in
//! Settings › Appearance or named in the config, at launch, on a Settings pick and under System.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::time::Duration;

use adamantine_app::settings::SettingChange;
use adamantine_app::theme_store::Mode;
use adamantine_core::config::{Config, ThemeChoice};
use adamantine_core::system_prompt::ASSISTANT_SYSTEM_PROMPT_ID;
use adamantine_gui::app_view::{
    AppView, FEEDBACK_REVEAL_SELECTOR, FeedbackText, observe_path_reveals,
};
use adamantine_gui::confirm::{
    CONFIRM_ACCEPT_SELECTOR, CONFIRM_ERROR_SELECTOR, UNSAVED_CANCEL_SELECTOR,
    UNSAVED_DISCARD_SELECTOR,
};
use adamantine_gui::keyboard::{DUPLICATE_ITEM_KEYS, NEW_ITEM_KEYS, SAVE_DRAFT_KEYS};
use adamantine_gui::library::actions::Act;
use adamantine_gui::library::colour_field::{colour_error_selector, colour_field_selector};
use adamantine_gui::library::editing::EDITOR_BACK_SELECTOR;
use adamantine_gui::library::editor::{
    EDITOR_CANCEL_SELECTOR, EDITOR_ERROR_SELECTOR, EDITOR_NAME_ERROR_SELECTOR,
    EDITOR_NAME_SELECTOR, EDITOR_SAVE_SELECTOR,
};
use adamantine_gui::library::system_prompt_editor::{
    SYSTEM_PROMPT_EDITOR_SELECTOR, SystemPromptEditorStart,
};
use adamantine_gui::library::theme_colours::{THEME_COLOUR_FILTER_SELECTOR, colour_group_selector};
use adamantine_gui::library::theme_editor::{
    THEME_EDITOR_MODE_SELECTOR, THEME_EDITOR_RESET_COLOURS_SELECTOR,
    THEME_FILE_KEEP_EDITING_SELECTOR, THEME_FILE_NOTICE_SELECTOR, THEME_FILE_RELOAD_SELECTOR,
    ThemeEditor, theme_mode_selector,
};
use adamantine_gui::library::theme_list::{
    invalid_theme_selector, theme_in_use_selector, theme_selector,
};
use adamantine_gui::library::{Kind, LIBRARY_SELECTOR, NEW_SELECTOR, rail_selector};
use adamantine_gui::settings_modal::{Section, THEME_SELECT_EDIT_SELECTOR};
use adamantine_gui::sidebar::message_hits::{SnippetColours, snippet_colours};
use adamantine_gui::startup::{MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH};
use adamantine_gui::theme::contrast::{WCAG_AA_TEXT_CONTRAST, contrast_ratio};
use gpui::{
    Entity, Hsla, Pixels, ScaledPixels, ScrollDelta, ScrollEvent, SharedString, TestAppContext,
    VisualTestContext, point, px, rgb, size,
};
use gpui_component::highlighter::{HighlightTheme, HighlightThemeStyle};
use gpui_component::{
    Theme, ThemeColor, ThemeMode as ToolkitThemeMode, ThemeRegistry, ThemeTokens, WindowExt as _,
};
use serde_json::{Value, json};

use crate::support::*;

/// Everything a theme decides about how the window looks.
#[derive(Debug, PartialEq)]
struct Look {
    name: SharedString,
    mode: ToolkitThemeMode,
    colors: ThemeColor,
    tokens: ThemeTokens,
    highlight: HighlightThemeStyle,
    font_family: SharedString,
    font_size: Pixels,
    mono_font_family: SharedString,
    mono_font_size: Pixels,
    radius: Pixels,
    radius_lg: Pixels,
    window_radius: Pixels,
    shadow: bool,
}

fn active_look(cx: &mut TestAppContext) -> Look {
    cx.update(|cx| {
        let theme = Theme::global(cx);
        Look {
            name: theme.theme_name().clone(),
            mode: theme.mode,
            colors: theme.colors,
            tokens: theme.tokens,
            highlight: theme.highlight_theme.style.clone(),
            font_family: theme.font_family.clone(),
            font_size: theme.font_size,
            mono_font_family: theme.mono_font_family.clone(),
            mono_font_size: theme.mono_font_size,
            radius: theme.radius,
            radius_lg: theme.radius_lg,
            window_radius: theme.window_radius,
            shadow: theme.shadow,
        }
    })
}

/// The colours the toolkit's own default theme for `mode` resolves to with the ones the theme file
/// `bundled` sets over it.
fn toolkit_colors(cx: &mut TestAppContext, mode: ToolkitThemeMode, bundled: &str) -> ThemeColor {
    cx.update(|cx| {
        let bundled: Value = serde_json::from_str(bundled).expect("the file is JSON");
        let mut default = (*ThemeRegistry::global(cx).default_themes()[&mode]).clone();
        let set = bundled["themes"][0]["colors"].as_object();
        let mut colors = json!(default.colors);
        for (name, colour) in set.expect("the theme sets colours") {
            colors[name] = colour.clone();
        }
        default.colors = serde_json::from_value(colors).expect("the colours are known");
        let mut toolkit = Theme::global(cx).clone();
        toolkit.apply_config(&Rc::new(default));
        toolkit.colors
    })
}

fn toolkit_default_highlight(mode: ToolkitThemeMode) -> HighlightThemeStyle {
    match mode {
        ToolkitThemeMode::Light => HighlightTheme::default_light().style.clone(),
        ToolkitThemeMode::Dark => HighlightTheme::default_dark().style.clone(),
    }
}

/// The toolkit's Light highlight with the colours the bundled Light theme sets over it, for AA
/// contrast. Every other part of those styles, such as `link_uri`'s italic, stays the toolkit's.
fn bundled_light_highlight() -> HighlightThemeStyle {
    let mut expected = toolkit_default_highlight(ToolkitThemeMode::Light);
    let syntax = &mut expected.syntax;
    for (style, colour) in [
        (&mut syntax.attribute, 0x876d2c),
        (&mut syntax.comment, 0x006edd),
        (&mut syntax.link_uri, 0x686f90),
    ] {
        style
            .as_mut()
            .expect("the toolkit's light highlight styles the token")
            .color = Some(rgb(colour).into());
    }
    expected
}

fn dark_mode() -> Config {
    let mut config = Config::default();
    config.appearance.theme = ThemeChoice::Dark;
    config
}

#[gpui::test]
async fn the_toolkit_registry_holds_only_its_default_themes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view) = open_app(cx, Config::default());

    let mut registered: Vec<SharedString> =
        cx.update(|cx| ThemeRegistry::global(cx).themes().keys().cloned().collect());
    registered.sort();

    assert_eq!(registered, ["Default Dark", "Default Light"]);
}

#[gpui::test]
async fn both_built_ins_set_the_design_typography_and_radii_over_the_toolkit_default_look(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_, view) = open_app(cx, Config::default());

    let light = include_str!("../../assets/themes/light.json");
    let dark = include_str!("../../assets/themes/dark.json");
    for (setting, mode, name, bundled) in [
        (ThemeChoice::Light, ToolkitThemeMode::Light, "Light", light),
        (ThemeChoice::Dark, ToolkitThemeMode::Dark, "Dark", dark),
    ] {
        set_theme(cx, &view, setting);

        let look = active_look(cx);
        assert_eq!(look.name.as_ref(), name);
        assert_eq!(look.mode, mode);
        assert_eq!(look.font_family.as_ref(), "Noto Sans");
        assert_eq!(look.font_size, gpui::px(14.));
        assert_eq!(look.radius, gpui::px(6.));
        assert_eq!(look.radius_lg, gpui::px(8.));
        assert_eq!(look.colors, toolkit_colors(cx, mode, bundled));
        let expected_highlight = match mode {
            ToolkitThemeMode::Light => bundled_light_highlight(),
            ToolkitThemeMode::Dark => toolkit_default_highlight(mode),
        };
        assert_eq!(look.highlight, expected_highlight);
    }
}

#[gpui::test]
async fn switching_light_to_dark_and_back_gives_the_same_themes_each_time(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, view) = open_app(cx, Config::default());
    let light = active_look(cx);
    set_theme(cx, &view, ThemeChoice::Dark);
    let dark = active_look(cx);

    set_theme(cx, &view, ThemeChoice::Light);
    assert_eq!(active_look(cx), light);
    set_theme(cx, &view, ThemeChoice::Dark);
    assert_eq!(active_look(cx), dark);
}

#[gpui::test]
async fn a_built_in_keeps_nothing_of_the_theme_shown_before_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_themes(
        cx,
        Config::default(),
        [json!({
            "name": "Everything Set",
            "mode": "light",
            "font.family": "Noto Serif",
            "font.size": 20,
            "mono_font.family": "Noto Sans Mono",
            "mono_font.size": 19,
            "radius": 0,
            "radius.lg": 1,
            "window.radius": 9,
            "shadow": false,
            "colors": { "background": "#123456" },
            "highlight": { "syntax": { "keyword": { "color": "#abcdef" } } }
        })],
    );
    let light = active_look(&mut visual);
    open_settings_at(&mut visual, Section::Appearance);
    pick_theme(&mut visual, &custom("Everything Set"));
    assert_eq!(active_look(&mut visual).radius, gpui::px(0.));

    pick_theme(&mut visual, &ThemeChoice::Light);

    assert_eq!(active_look(&mut visual), light);
}

#[gpui::test]
async fn the_default_theme_installs_the_built_in_of_the_window_appearance(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_, view) = open_app(cx, Config::default());
    let light = active_look(cx);
    set_theme(cx, &view, ThemeChoice::Dark);

    set_theme(cx, &view, ThemeChoice::Default);

    // The headless platform's windows report a light appearance.
    assert_eq!(active_look(cx), light);
}

#[gpui::test]
async fn a_custom_theme_chosen_matches_its_name_whatever_the_case_and_shows_in_its_own_mode(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("night");

    let (_view, mut visual) = open_with_themes(
        cx,
        config,
        [
            json!({ "name": "Paper", "mode": "light", "colors": { "background": "#fdf6e3" } }),
            json!({ "name": "Night", "mode": "dark", "colors": { "background": "#002b36" } }),
        ],
    );

    // The headless platform's windows report a light appearance, which a chosen custom theme
    // overrides with its declared mode.
    let look = active_look(&mut visual);
    assert_eq!(look.name.as_ref(), "Night");
    assert_eq!(look.mode, ToolkitThemeMode::Dark);
}

#[gpui::test]
async fn a_theme_that_sets_background_and_primary_derives_the_colours_it_omits(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_themes(
        cx,
        dark_mode(),
        [json!({
            "name": "Two Colours",
            "mode": "dark",
            "colors": { "background": "#123456", "primary.background": "#abcdef" }
        })],
    );
    let built_in = active_look(&mut visual).colors;
    open_settings_at(&mut visual, Section::Appearance);

    pick_theme(&mut visual, &custom("Two Colours"));

    let colors = active_look(&mut visual).colors;
    assert_eq!(colors.background, rgb(0x123456).into());
    assert_eq!(colors.primary, rgb(0xabcdef).into());
    assert_ne!(colors.popover, built_in.popover);
    assert_eq!(colors.popover, colors.background);
    assert_eq!(colors.list, colors.background);
    assert_eq!(colors.button_primary, colors.primary);
}

#[gpui::test]
async fn a_theme_takes_the_settings_that_are_not_colours_it_omits_from_the_built_in_of_its_mode(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_themes(
        cx,
        dark_mode(),
        [
            json!({ "name": "Bare", "mode": "dark", "colors": { "background": "#123456" } }),
            json!({ "name": "Square", "mode": "dark", "radius": 0, "font.size": null }),
        ],
    );
    open_settings_at(&mut visual, Section::Appearance);

    pick_theme(&mut visual, &custom("Bare"));
    let bare = active_look(&mut visual);
    assert_eq!(bare.name.as_ref(), "Bare");
    assert_eq!(
        (
            bare.font_family.as_ref(),
            bare.font_size,
            bare.radius,
            bare.radius_lg
        ),
        ("Noto Sans", gpui::px(14.), gpui::px(6.), gpui::px(8.)),
        "the design's typography and radii come from Dark"
    );

    pick_theme(&mut visual, &custom("Square"));
    let square = active_look(&mut visual);
    assert_eq!(
        square.radius,
        gpui::px(0.),
        "a setting the theme names is its own"
    );
    assert_eq!(
        square.font_size,
        gpui::px(14.),
        "a null setting counts as omitted"
    );
}

#[gpui::test]
async fn a_highlight_block_overrides_only_the_keys_it_names(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_themes(
        cx,
        dark_mode(),
        [json!({
            "name": "Brighter Links",
            "mode": "dark",
            "highlight": { "syntax": { "link_text": { "color": "#eeeeee" } } }
        })],
    );
    open_settings_at(&mut visual, Section::Appearance);

    pick_theme(&mut visual, &custom("Brighter Links"));

    let mut expected = toolkit_default_highlight(ToolkitThemeMode::Dark);
    let link_text = expected
        .syntax
        .link_text
        .as_mut()
        .expect("the toolkit's dark highlight styles link text");
    assert!(
        link_text.font_style.is_some(),
        "the merge keeps a field the block does not name"
    );
    link_text.color = Some(rgb(0xeeeeee).into());
    assert_eq!(active_look(&mut visual).highlight, expected);
}

#[gpui::test]
async fn a_null_highlight_block_shows_the_built_in_highlight(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_themes(
        cx,
        Config::default(),
        [
            json!({
                "name": "Brighter Keywords",
                "mode": "light",
                "highlight": { "syntax": { "keyword": { "color": "#abcdef" } } }
            }),
            json!({ "name": "Null Highlight", "mode": "light", "highlight": null }),
        ],
    );
    open_settings_at(&mut visual, Section::Appearance);
    pick_theme(&mut visual, &custom("Brighter Keywords"));

    pick_theme(&mut visual, &custom("Null Highlight"));

    assert_eq!(
        active_look(&mut visual).highlight,
        bundled_light_highlight()
    );
}

#[gpui::test]
async fn a_null_highlight_key_keeps_its_default(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_themes(
        cx,
        dark_mode(),
        [json!({
            "name": "Null Link Colour",
            "mode": "dark",
            "highlight": { "syntax": { "link_text": { "color": null }, "keyword": null } }
        })],
    );
    open_settings_at(&mut visual, Section::Appearance);

    pick_theme(&mut visual, &custom("Null Link Colour"));

    assert_eq!(
        active_look(&mut visual).highlight,
        toolkit_default_highlight(ToolkitThemeMode::Dark)
    );
}

/// The toasts raised so far, in order.
fn toasts(shown: &RefCell<Vec<FeedbackText>>) -> Vec<String> {
    shown
        .borrow()
        .iter()
        .filter_map(|text| match text {
            FeedbackText::Toast(text) => Some(text.to_string()),
            _ => None,
        })
        .collect()
}

/// A theme set file holding `themes`.
fn theme_set(themes: Value) -> Vec<u8> {
    json!({ "name": "Test themes", "themes": themes })
        .to_string()
        .into_bytes()
}

/// A theme set file holding only `theme`.
fn theme_file(theme: Value) -> Vec<u8> {
    theme_set(json!([theme]))
}

/// The window opened by [`open_with_theme_files`].
struct Opened {
    view: Entity<AppView>,
    visual: VisualTestContext,
    /// Every feedback text shown since before the window opened.
    shown: Rc<RefCell<Vec<FeedbackText>>>,
    /// `config.toml` as it was written before the window opened.
    config_text: String,
}

/// Opens the window over a plaintext directory whose `config.toml` holds `config` and whose
/// themes folder holds `files`, each a file name and its contents, capturing every toast.
fn open_with_theme_files(
    cx: &mut TestAppContext,
    config: Config,
    files: &[(&str, Vec<u8>)],
) -> Opened {
    let shown = capture_feedback(cx);
    let startup = plaintext_startup();
    adamantine_config::save(&config).expect("config.toml is saved");
    let config_text = config_text();
    let folder = adamantine_config::data_dir().join("themes");
    fs::create_dir_all(&folder).expect("the themes folder is created");
    for (file, contents) in files {
        fs::write(folder.join(file), contents).expect("the theme file is written");
    }
    let (view, visual) = open_visual_app_with_config(cx, config, startup);
    Opened {
        view,
        visual,
        shown,
        config_text,
    }
}

fn config_text() -> String {
    fs::read_to_string(adamantine_config::config_path()).expect("config.toml is readable")
}

/// The custom theme names the Appearance select lists after Default, Light and Dark.
fn listed_themes(view: &Entity<AppView>, visual: &mut VisualTestContext) -> Vec<String> {
    open_settings_at(visual, Section::Appearance);
    settings_modal(view, visual).read_with(visual, |settings, _| settings.theme_names().to_vec())
}

/// Asserts that, beside a valid light theme called Readable, the theme files `broken` are each
/// counted in the one "could not be loaded" toast and left out of the Appearance select.
fn assert_not_loaded(cx: &mut TestAppContext, broken: &[(&str, Vec<u8>)]) {
    let mut files = broken.to_vec();
    files.push((
        "readable.json",
        theme_file(json!({ "name": "Readable", "mode": "light" })),
    ));
    let Opened {
        view,
        mut visual,
        shown,
        ..
    } = open_with_theme_files(cx, Config::default(), &files);

    let count = broken.len();
    let noun = if count == 1 { "theme" } else { "themes" };
    assert_eq!(
        toasts(&shown),
        [format!("{count} {noun} could not be loaded")]
    );
    assert_eq!(listed_themes(&view, &mut visual), ["Readable"]);
}

#[gpui::test]
async fn a_file_that_is_not_json_could_not_be_loaded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(cx, &[("not-json.json", b"{ not json".to_vec())]);
}

#[gpui::test]
async fn no_toast_is_shown_when_every_theme_file_loads_and_unknown_keys_are_kept(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let annotated = json!({
        "name": "Annotated",
        "mode": "light",
        "comment": "made by hand",
        "colors": { "primary": "not a toolkit key", "made.up": 7 }
    });
    let night = json!({ "name": "Night", "mode": "dark" });
    let annotated = theme_file(annotated);
    let Opened {
        view,
        mut visual,
        shown,
        ..
    } = open_with_theme_files(
        cx,
        Config::default(),
        &[
            ("annotated.json", annotated.clone()),
            ("night.json", theme_file(night)),
        ],
    );

    assert_eq!(toasts(&shown), Vec::<String>::new());
    assert_eq!(toast_count(&mut visual), 0);
    assert_eq!(listed_themes(&view, &mut visual), ["Annotated", "Night"]);
    assert_eq!(
        fs::read(adamantine_config::data_dir().join("themes/annotated.json"))
            .expect("the theme file is readable"),
        annotated,
        "the file with unknown keys is left exactly as it was"
    );
}

#[gpui::test]
async fn a_theme_whose_mode_is_missing_or_unknown_could_not_be_loaded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[
            ("no-mode.json", theme_file(json!({ "name": "No Mode" }))),
            (
                "sepia.json",
                theme_file(json!({ "name": "Sepia", "mode": "sepia" })),
            ),
        ],
    );
}

#[gpui::test]
async fn a_theme_whose_name_is_missing_or_empty_could_not_be_loaded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[
            ("no-name.json", theme_file(json!({ "mode": "light" }))),
            (
                "empty.json",
                theme_file(json!({ "name": "", "mode": "light" })),
            ),
            (
                "blank.json",
                theme_file(json!({ "name": "   ", "mode": "light" })),
            ),
            (
                "number.json",
                theme_file(json!({ "name": 7, "mode": "light" })),
            ),
        ],
    );
}

#[gpui::test]
async fn two_files_naming_the_same_theme_in_any_case_both_could_not_be_loaded(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[
            (
                "paper.json",
                theme_file(json!({ "name": "Paper", "mode": "light" })),
            ),
            (
                "paper-copy.json",
                theme_file(json!({ "name": "PAPER", "mode": "dark" })),
            ),
        ],
    );
}

#[gpui::test]
async fn a_theme_named_after_a_built_in_in_any_case_could_not_be_loaded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[
            (
                "my-light.json",
                theme_file(json!({ "name": "light", "mode": "light" })),
            ),
            (
                "my-dark.json",
                theme_file(json!({ "name": "DARK", "mode": "dark" })),
            ),
        ],
    );
}

#[gpui::test]
async fn a_file_that_does_not_hold_exactly_one_theme_could_not_be_loaded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[
            (
                "pair.json",
                theme_set(json!([
                    { "name": "Morning", "mode": "light" },
                    { "name": "Evening", "mode": "dark" }
                ])),
            ),
            ("empty-set.json", theme_set(json!([]))),
            (
                "not-a-set.json",
                br#"{ "name": "Loose", "mode": "light" }"#.to_vec(),
            ),
        ],
    );
}

#[gpui::test]
async fn an_unknown_app_colour_could_not_be_loaded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[(
            "speakers.json",
            theme_file(json!({
                "name": "Speakers",
                "mode": "light",
                "colors": { "adamantine.speaker.9": "#123456" }
            })),
        )],
    );
}

#[gpui::test]
async fn a_file_that_cannot_be_read_could_not_be_loaded_and_the_others_still_load(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    // Bytes that are not UTF-8 fail the read itself, before any parse.
    assert_not_loaded(cx, &[("binary.json", vec![0xff, 0xfe, 0x00, 0x80])]);
}

#[gpui::test]
async fn a_theme_the_toolkit_schema_rejects_could_not_be_loaded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[
            (
                "big.json",
                theme_file(json!({ "name": "Big", "mode": "light", "font.size": "big" })),
            ),
            (
                "scalar-highlight.json",
                theme_file(
                    json!({ "name": "Scalar Highlight", "mode": "light", "highlight": "bright" }),
                ),
            ),
        ],
    );
}

#[gpui::test]
async fn a_theme_with_a_colour_that_does_not_parse_could_not_be_loaded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[
            (
                "word.json",
                theme_file(json!({
                    "name": "Word",
                    "mode": "light",
                    "colors": { "background": "not-a-colour" }
                })),
            ),
            (
                "number.json",
                theme_file(json!({
                    "name": "Number",
                    "mode": "light",
                    "colors": { "primary.background": 7 }
                })),
            ),
            (
                "highlight.json",
                theme_file(json!({
                    "name": "Highlight",
                    "mode": "light",
                    "highlight": { "syntax": { "keyword": { "color": "#zzz" } } }
                })),
            ),
            (
                "highlight-number.json",
                theme_file(json!({
                    "name": "Highlight Number",
                    "mode": "light",
                    "highlight": { "syntax": { "link_text": { "color": 7 } } }
                })),
            ),
            (
                // The toolkit reads a gradient only under its background keys; under a plain
                // colour key it would drop one without a word.
                "gradient-foreground.json",
                theme_file(json!({
                    "name": "Gradient Foreground",
                    "mode": "light",
                    "colors": { "foreground": "linear-gradient(#ffffff, #000000)" }
                })),
            ),
        ],
    );
}

#[gpui::test]
async fn a_namesake_with_its_own_fault_still_makes_a_valid_theme_of_that_name_invalid(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[
            (
                "paper.json",
                theme_file(json!({ "name": "Paper", "mode": "light" })),
            ),
            (
                "paper-sepia.json",
                theme_file(json!({ "name": "paper", "mode": "sepia" })),
            ),
            (
                "ash.json",
                theme_file(json!({ "name": "Ash", "mode": "dark" })),
            ),
            (
                "ash-speakers.json",
                theme_file(json!({
                    "name": "Ash",
                    "mode": "dark",
                    "colors": { "adamantine.speaker.9": "#123456" }
                })),
            ),
        ],
    );
}

#[gpui::test]
async fn the_speaker_palette_loads_from_a_theme_file_and_is_listed_with_the_app_colours(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let speakers = json!({
        "name": "Speakers",
        "mode": "light",
        "colors": { "adamantine.speaker.1": "#123456", "adamantine.speaker.8": "#654321" }
    });
    let Opened {
        mut visual, shown, ..
    } = open_with_theme_files(
        cx,
        Config::default(),
        &[("speakers.json", theme_file(speakers))],
    );
    assert_eq!(toasts(&shown), Vec::<String>::new());

    edit_theme(&mut visual, "Speakers");
    click(&mut visual, THEME_COLOUR_FILTER_SELECTOR);
    type_text(&mut visual, "speaker");

    assert!(rendered(&mut visual, leak(colour_group_selector("App colours"))).is_some());
    for number in 1..=8 {
        let key = format!("adamantine.speaker.{number}");
        assert!(rendered(&mut visual, colour_field(&key)).is_some(), "{key}");
    }
}

/// A config whose `[appearance] theme` names the custom theme `name`.
fn config_choosing(name: &str) -> Config {
    let mut config = Config::default();
    config.appearance.theme = custom(name);
    config
}

/// The colours the hit rows' snippets are drawn in under the theme shown.
fn shown_snippet_colours(visual: &mut VisualTestContext) -> SnippetColours {
    visual.update(|_, cx| snippet_colours(cx))
}

#[gpui::test]
async fn a_theme_file_that_sets_the_search_hit_colour_draws_matches_on_it_and_lists_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let marked = json!({
        "name": "Marked",
        "mode": "light",
        "colors": { "adamantine.search_hit": "#ffeeaa" }
    });
    let Opened {
        mut visual, shown, ..
    } = open_with_theme_files(
        cx,
        config_choosing("Marked"),
        &[("marked.json", theme_file(marked))],
    );
    assert_eq!(toasts(&shown), Vec::<String>::new());

    assert_eq!(
        shown_snippet_colours(&mut visual).matched_background,
        rgb(0xffeeaa).into()
    );
    edit_theme(&mut visual, "Marked");
    click(&mut visual, THEME_COLOUR_FILTER_SELECTOR);
    type_text(&mut visual, "search");
    assert!(rendered(&mut visual, colour_field("adamantine.search_hit")).is_some());
}

/// The contrast between the matched pieces' text and what they are drawn on.
fn matched_snippet_contrast(colours: SnippetColours) -> f64 {
    contrast_ratio(
        colours.matched_text.into(),
        colours.matched_background.into(),
    )
}

#[gpui::test]
async fn both_bundled_themes_draw_matched_snippet_text_in_the_foreground_at_aa_contrast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (_, view) = open_app(cx, Config::default());

    for (setting, mode) in [
        (ThemeChoice::Light, ToolkitThemeMode::Light),
        (ThemeChoice::Dark, ToolkitThemeMode::Dark),
    ] {
        set_theme(cx, &view, setting.clone());

        let (shown_mode, foreground, colours) = cx.update(|cx| {
            let theme = Theme::global(cx);
            (theme.mode, theme.foreground, snippet_colours(cx))
        });
        assert_eq!(shown_mode, mode);
        assert_eq!(colours.matched_text, foreground, "{setting:?}");
        let ratio = matched_snippet_contrast(colours);
        assert!(ratio >= WCAG_AA_TEXT_CONTRAST, "{setting:?}: {ratio:.2}:1");
    }
}

#[gpui::test]
async fn a_theme_without_the_search_hit_colour_derives_one_its_own_matched_text_reads_on(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let grey_text = json!({
        "name": "Grey Text",
        "mode": "light",
        "colors": { "foreground": "#3a3a3a" }
    });
    let Opened {
        mut visual, shown, ..
    } = open_with_theme_files(
        cx,
        config_choosing("Grey Text"),
        &[("grey-text.json", theme_file(grey_text))],
    );
    assert_eq!(toasts(&shown), Vec::<String>::new());
    let grey = shown_snippet_colours(&mut visual);
    open_settings_at(&mut visual, Section::Appearance);
    pick_theme(&mut visual, &ThemeChoice::Light);
    let light = shown_snippet_colours(&mut visual);

    assert_ne!(grey.matched_background, light.matched_background);
    assert!(matched_snippet_contrast(grey) >= WCAG_AA_TEXT_CONTRAST);
}

#[gpui::test]
async fn a_speaker_colour_that_does_not_parse_could_not_be_loaded(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    assert_not_loaded(
        cx,
        &[(
            "speakers.json",
            theme_file(json!({
                "name": "Speakers",
                "mode": "light",
                "colors": { "adamantine.speaker.1": "not a colour" }
            })),
        )],
    );
}

#[gpui::test]
async fn colours_in_every_form_the_toolkit_reads_load(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let forms = json!({
        "name": "Forms",
        "mode": "light",
        "colors": {
            "background": "linear-gradient(90deg, #ffffff 0%, #eeeeee 100%)",
            "foreground": "blue-900/80",
            "border": "#11223344",
            "ring": null
        }
    });
    let Opened {
        view,
        mut visual,
        shown,
        ..
    } = open_with_theme_files(cx, Config::default(), &[("forms.json", theme_file(forms))]);

    assert_eq!(toasts(&shown), Vec::<String>::new());
    assert_eq!(listed_themes(&view, &mut visual), ["Forms"]);
}

/// The theme the window shows.
fn shown_theme(visual: &mut VisualTestContext) -> String {
    visual.update(|_, cx| Theme::global(cx).theme_name().to_string())
}

#[gpui::test]
async fn a_missing_custom_theme_falls_back_to_the_system_built_in_with_a_sticky_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let Opened {
        mut visual,
        shown,
        config_text: written,
        ..
    } = open_with_theme_files(cx, config, &[]);

    // The headless platform's windows report a light appearance.
    assert_eq!(shown_theme(&mut visual), "Light");
    assert_eq!(
        toasts(&shown),
        [r#"The theme "Paper" is missing, so Light is shown"#]
    );
    advance_feedback_clock(&visual, Duration::from_secs(6));
    assert_eq!(
        toast_count(&mut visual),
        1,
        "the toast stays until dismissed"
    );
    assert_eq!(
        config_text(),
        written,
        "a fallback never rewrites the config"
    );
}

/// The button of a theme's toast opens the Library, which the screens before the main one cannot.
#[gpui::test]
async fn theme_toasts_wait_for_the_main_screen(cx: &mut TestAppContext) {
    let shown = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let startup = encrypted_dir_startup();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    adamantine_config::save(&config).expect("config.toml is saved");
    let folder = adamantine_config::data_dir().join("themes");
    fs::create_dir_all(&folder).expect("the themes folder is created");
    fs::write(folder.join("broken.json"), "{").expect("the theme file is written");
    let (view, mut visual) = open_visual_app_with_config(cx, config, startup);
    assert_eq!(toasts(&shown), Vec::<String>::new());

    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);

    assert_eq!(
        toasts(&shown),
        [
            "1 theme could not be loaded",
            r#"The theme "Paper" is missing, so Light is shown"#
        ]
    );
}

#[gpui::test]
async fn an_invalid_custom_theme_falls_back_to_the_system_built_in_with_one_sticky_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("night");
    let night = json!({
        "name": "Night",
        "mode": "dark",
        "colors": { "background": "midnight" }
    });
    let Opened {
        mut visual,
        shown,
        config_text: written,
        ..
    } = open_with_theme_files(cx, config, &[("night.json", theme_file(night))]);

    // The headless platform's windows report a light appearance.
    assert_eq!(shown_theme(&mut visual), "Light");
    assert_eq!(
        toasts(&shown),
        [r#"The theme "night" could not be loaded, so Light is shown"#]
    );
    advance_feedback_clock(&visual, Duration::from_secs(6));
    assert_eq!(
        toast_count(&mut visual),
        1,
        "the fallback toast stays until dismissed"
    );
    assert_eq!(
        config_text(),
        written,
        "a fallback never rewrites the config"
    );
}

#[gpui::test]
async fn choosing_a_missing_theme_raises_the_fallback_toast_and_leaving_it_withdraws_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view,
        mut visual,
        shown,
        ..
    } = open_with_theme_files(cx, Config::default(), &[]);
    assert_eq!(toasts(&shown), Vec::<String>::new());
    let switch_to = |visual: &mut VisualTestContext, choice| {
        view.update_in(visual, |view, window, cx| {
            view.change_setting(SettingChange::Theme(choice), window, cx);
        });
        settle_stored_work(visual);
    };

    switch_to(&mut visual, custom("Night"));
    assert_eq!(shown_theme(&mut visual), "Light");
    assert_eq!(
        toasts(&shown),
        [r#"The theme "Night" is missing, so Light is shown"#]
    );
    assert_eq!(saved_config().appearance.theme, custom("Night"));

    switch_to(&mut visual, ThemeChoice::Dark);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(
        toast_count(&mut visual),
        0,
        "a stale fallback toast is withdrawn"
    );
}

#[gpui::test]
async fn a_dismissed_fallback_toast_is_not_raised_again_by_a_reapply_that_falls_back_the_same_way(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let Opened {
        view,
        mut visual,
        shown,
        ..
    } = open_with_theme_files(cx, config, &[]);
    assert_eq!(toast_count(&mut visual), 1);
    visual.update(|window, cx| window.clear_notifications(cx));

    // A change of the folder shows the chosen theme again, which is still missing.
    open_settings_at(&mut visual, Section::Appearance);
    save_theme_file(
        "night.json",
        theme_file(json!({ "name": "Night", "mode": "dark" })),
    );
    wait_for_reload(&mut visual, |visual| {
        settings_modal(&view, visual)
            .read_with(visual, |settings, _| settings.theme_names() == ["Night"])
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    assert_eq!(shown_theme(&mut visual), "Light");
    assert_eq!(
        toast_count(&mut visual),
        0,
        "a dismissed toast stays dismissed"
    );
    assert_eq!(
        toasts(&shown),
        [r#"The theme "Paper" is missing, so Light is shown"#],
        "the fallback toast was raised once"
    );
}

fn show_themes(visual: &mut VisualTestContext) {
    press_library_button(visual);
    click(visual, leak(rail_selector(Kind::Theme)));
}

#[gpui::test]
async fn default_marks_the_built_in_it_shows_as_in_use_and_each_swatch_names_its_colour(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_themes(cx, Config::default(), []);

    show_themes(&mut visual);

    assert_eq!(
        row_labels(&view, &visual),
        ["Dark, Dark", "Light, Light, In use"]
    );
    assert!(rendered(&mut visual, leak(theme_in_use_selector("Light"))).is_some());
    assert!(rendered(&mut visual, leak(theme_in_use_selector("Dark"))).is_none());

    hover(&mut visual, theme_row_part("Light", "accent"));
    visual.executor().advance_clock(Duration::from_secs(1));
    visual.run_until_parked();

    assert!(rendered(&mut visual, "Accent").is_some());
}

/// A part of the theme's row, as one of its swatches.
fn theme_row_part(name: &str, part: &str) -> &'static str {
    leak(format!("{}-{part}", theme_selector(name)))
}

/// A part of a colour group's heading.
fn colour_group_part(group: &str, part: &str) -> &'static str {
    leak(format!("{}-{part}", colour_group_selector(group)))
}

/// The colour of the border painted around `selector`'s box.
fn border_of(visual: &mut VisualTestContext, selector: &'static str) -> Hsla {
    let bounds = bounds_of(visual, selector);
    visual.update(|window, _| {
        let area = bounds.scale(window.scale_factor());
        window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.bounds == area && quad.border_widths.top.as_f32() > 0.)
            .expect("a border is painted")
            .border_color
    })
}

#[gpui::test]
async fn a_swatch_of_the_panels_own_colour_still_has_an_edge(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = ThemeChoice::Dark;
    let (_view, mut visual) = open_with_themes(cx, config, []);
    show_themes(&mut visual);
    click(&mut visual, theme_row("Dark"));

    for selector in [
        theme_row_part("Dark", "accent"),
        "library-theme-preview-accent",
    ] {
        draw_again(&mut visual);
        let border = border_of(&mut visual, selector);
        let (panel, selected_row, swatch) = visual.update(|_, cx| {
            let theme = Theme::global(cx);
            (theme.muted, theme.accent, theme.accent)
        });
        for behind in [panel, selected_row, swatch] {
            assert_ne!(
                behind.blend(border),
                behind,
                "{selector}: the edge stands apart from {behind:?}"
            );
        }
    }
}

#[gpui::test]
async fn the_library_lists_built_in_and_custom_themes_by_name(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("paper");
    let paper = json!({
        "name": "Paper",
        "mode": "light",
        "colors": { "background": "#123456" }
    });
    let Opened { mut visual, .. } =
        open_with_theme_files(cx, config, &[("paper.json", theme_file(paper))]);

    show_themes(&mut visual);

    let dark = bounds_of(&mut visual, theme_row("Dark"));
    let light = bounds_of(&mut visual, theme_row("Light"));
    let paper = bounds_of(&mut visual, theme_row("Paper"));
    assert!(dark.top() < light.top() && light.top() < paper.top());
    assert!(rendered(&mut visual, leak(theme_in_use_selector("Paper"))).is_some());
    assert!(rendered(&mut visual, leak(theme_in_use_selector("Dark"))).is_none());
    assert!(rendered(&mut visual, leak(theme_in_use_selector("Light"))).is_none());
    assert!(rendered(&mut visual, theme_row_part("Paper", "background")).is_some());

    visual.simulate_resize(size(px(480.), px(360.)));
    visual.run_until_parked();
    let tops = ["background", "foreground", "primary", "accent"]
        .map(|colour| bounds_of(&mut visual, theme_row_part("Light", colour)).top());
    assert_eq!(tops, [tops[0]; 4], "the swatches stay on one line");
}

#[gpui::test]
async fn invalid_rows_name_the_file_key_and_value_and_prefer_the_files_own_fault(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("ink");
    let Opened {
        view, mut visual, ..
    } = open_with_theme_files(
        cx,
        config,
        &[
            ("broken.json", b"not-json".to_vec()),
            (
                "bad-light.json",
                theme_file(json!({
                    "name": "Light", "mode": "light", "colors": {"foreground": "midnight"}
                })),
            ),
            (
                "bad-mode.json",
                theme_file(json!({"name": "Dusk", "mode": "twilight"})),
            ),
            (
                "clash.json",
                theme_file(json!({"name": "Pearl", "mode": "light"})),
            ),
            (
                "bad-colour.json",
                theme_file(json!({
                    "name": "pearl", "mode": "light", "colors": {"foreground": "midnight"}
                })),
            ),
            (
                "unknown-key.json",
                theme_file(json!({
                    "name": "Amber", "mode": "light", "colors": {"adamantine.extra": "#123456"}
                })),
            ),
            (
                "bad-highlight.json",
                theme_file(json!({
                    "name": "Ink", "mode": "light",
                    "highlight": {"syntax": {"keyword": {"color": "#zzz"}}}
                })),
            ),
            (
                "pair.json",
                theme_set(json!([
                    {"name": "Morning", "mode": "light"},
                    {"name": "Evening", "mode": "dark"}
                ])),
            ),
        ],
    );

    show_themes(&mut visual);

    let rows = row_labels(&view, &visual);
    for (file, key, value) in [
        ("broken.json", "JSON", "not-json"),
        ("bad-light.json", "foreground", "midnight"),
        ("bad-mode.json", "mode", "twilight"),
        ("clash.json", "name", "Pearl"),
        ("bad-colour.json", "foreground", "midnight"),
        ("unknown-key.json", "adamantine.extra", "#123456"),
        (
            "bad-highlight.json",
            "`highlight.syntax.keyword.color`",
            r##"is "#zzz""##,
        ),
        (
            "pair.json",
            "holds 2 themes",
            "import it to split it into one file per theme",
        ),
    ] {
        assert!(
            rows.iter()
                .any(|row| row.contains(file) && row.contains(key) && row.contains(value)),
            "no row names {file}, {key}, and {value} in {rows:#?}"
        );
    }
    assert!(
        rows.iter()
            .any(|row| row.starts_with("Ink, Invalid, In use.")
                && row.contains("bad-highlight.json"))
    );
}

#[gpui::test]
async fn an_invalid_chosen_theme_falls_back_and_its_toast_opens_themes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let Opened {
        mut visual,
        shown,
        config_text: written,
        ..
    } = open_with_theme_files(
        cx,
        config,
        &[(
            "paper.json",
            theme_file(json!({
                "name": "Paper", "mode": "light", "colors": {"foreground": "midnight"}
            })),
        )],
    );

    assert_eq!(shown_theme(&mut visual), "Light");
    assert_eq!(
        toasts(&shown),
        [r#"The theme "Paper" could not be loaded, so Light is shown"#]
    );
    assert_eq!(config_text(), written);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, "theme-fallback-open-themes");
    assert!(rendered(&mut visual, leak(invalid_theme_selector("paper.json"))).is_some());
}

#[gpui::test]
async fn opening_themes_from_a_toast_preserves_an_outside_editors_return_path(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Missing");
    let Opened {
        view,
        mut visual,
        shown,
        ..
    } = open_with_theme_files(cx, config, &[]);

    view.update(&mut visual, |view, cx| {
        view.open_system_prompt_editor(
            SystemPromptEditorStart::Duplicate(ASSISTANT_SYSTEM_PROMPT_ID),
            Rc::new(|_, _, _, _| panic!("the draft was not saved")),
            cx,
        );
    });
    wait_until(&mut visual, |visual| {
        rendered(visual, SYSTEM_PROMPT_EDITOR_SELECTOR).is_some()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));

    click(&mut visual, "theme-fallback-open-themes");
    assert!(rendered(&mut visual, SYSTEM_PROMPT_EDITOR_SELECTOR).is_some());
    press(&mut visual, "escape");

    assert!(
        library_closed(&view, &visual),
        "Escape returns to the caller"
    );
    assert_toast_text(&shown, "Could not open Themes");
}

#[gpui::test]
async fn the_invalid_themes_toast_opens_the_list_of_themes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_with_theme_files(
        cx,
        Config::default(),
        &[("broken.json", b"not-json".to_vec())],
    );

    advance_feedback_clock(&visual, Duration::from_secs(1));
    click(&mut visual, "themes-not-loaded-open-themes");
    assert!(rendered(&mut visual, leak(invalid_theme_selector("broken.json"))).is_some());
}

#[gpui::test]
async fn deleting_the_chosen_theme_confirms_that_the_setting_resets_and_reapplies(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("NIGHT");
    let file = adamantine_config::data_dir().join("themes/night.json");
    let Opened {
        mut visual, shown, ..
    } = open_with_theme_files(
        cx,
        config,
        &[(
            "night.json",
            theme_file(json!({"name": "Night", "mode": "dark"})),
        )],
    );
    assert_eq!(shown_theme(&mut visual), "Night");
    show_themes(&mut visual);
    click(&mut visual, theme_row("Night"));

    keys(&mut visual, "delete");
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Delete theme",
            body: "Delete the theme \"Night\"? The theme setting will reset to Default. This cannot be undone.".into(),
        }),
    );
    activate_focused(&mut visual);
    assert!(
        file.is_file(),
        "Enter on the default Cancel leaves the file present"
    );
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_none());

    keys(&mut visual, "delete");
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert!(!file.exists());
    assert!(rendered(&mut visual, theme_row("Night")).is_none());
    let appearance = saved_config().appearance;
    assert_eq!(appearance.theme, ThemeChoice::Default);
    assert_eq!(shown_theme(&mut visual), "Light");
}

#[gpui::test]
async fn a_config_write_failure_keeps_the_theme_file_and_reports_in_the_confirmation(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let file = adamantine_config::data_dir().join("themes/paper.json");
    let Opened { mut visual, .. } = open_with_theme_files(
        cx,
        config,
        &[(
            "paper.json",
            theme_file(json!({"name": "Paper", "mode": "light"})),
        )],
    );
    show_themes(&mut visual);
    click(&mut visual, theme_row("Paper"));
    keys(&mut visual, "delete");
    fs::write(adamantine_config::config_path(), "[unclosed").unwrap();

    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert!(rendered(&mut visual, CONFIRM_ERROR_SELECTOR).is_some());
    assert!(file.is_file());
    assert_eq!(shown_theme(&mut visual), "Paper");
    assert_eq!(config_text(), "[unclosed");
}

#[gpui::test]
async fn export_uses_the_save_dialog_for_stored_and_built_in_theme_bytes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let raw = br##"
{
  "name": "Original set",
  "themes": [{"name":"Paper","mode":"light","unknown":3,"colors":{"background":"#123456"}}]
}
"##;
    let Opened {
        mut visual, shown, ..
    } = open_with_theme_files(cx, Config::default(), &[("paper.json", raw.to_vec())]);
    show_themes(&mut visual);
    let out = tempfile::tempdir().unwrap();

    for (name, bytes) in [
        ("Paper", raw.as_slice()),
        (
            "Light",
            include_bytes!("../../assets/themes/light.json").as_slice(),
        ),
        (
            "Dark",
            include_bytes!("../../assets/themes/dark.json").as_slice(),
        ),
    ] {
        click(&mut visual, theme_row(name));
        for colour in ["background", "foreground", "primary", "accent"] {
            assert!(
                rendered(&mut visual, leak(format!("library-theme-preview-{colour}"))).is_some()
            );
        }
        if name != "Paper" {
            assert!(rendered(&mut visual, action(Kind::Theme, Act::Delete)).is_none());
            assert!(rendered(&mut visual, action(Kind::Theme, Act::ShowInFolder)).is_none());
        }
        click(&mut visual, action(Kind::Theme, Act::Export));
        let file = out.path().join(format!("{name}.json"));
        wait_until(&mut visual, |visual| visual.did_prompt_for_new_path());
        visual.simulate_new_path_selection(|_| Some(file.clone()));
        let toast = format!("Exported \"{name}\" to {}", file.display());
        wait_until(&mut visual, |_| toasts(&shown).contains(&toast));
        assert_eq!(fs::read(&file).unwrap(), bytes);
    }
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert!(rendered(&mut visual, FEEDBACK_REVEAL_SELECTOR).is_some());
}

#[gpui::test]
async fn a_theme_export_that_cannot_be_written_is_reported(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened {
        mut visual, shown, ..
    } = open_with_theme_files(cx, Config::default(), &[]);
    show_themes(&mut visual);
    let out = tempfile::tempdir().expect("a directory to save in");
    let unwritable = out.path().join("missing").join("light.json");

    click(&mut visual, theme_row("Light"));
    click(&mut visual, action(Kind::Theme, Act::Export));
    wait_until(&mut visual, |visual| visual.did_prompt_for_new_path());
    visual.simulate_new_path_selection(|_| Some(unwritable.clone()));
    wait_until(&mut visual, |visual| toast_count(visual) > 0);

    assert!(!unwritable.exists());
    assert_eq!(toasts(&shown), ["Could not export the theme"]);
}

#[gpui::test]
async fn an_invalid_theme_offers_folder_and_delete_through_its_detail_and_menu(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let revealed = Rc::new(RefCell::new(Vec::new()));
    let observed = revealed.clone();
    cx.update(|cx| {
        observe_path_reveals(cx, move |path| observed.borrow_mut().push(path.to_owned()))
    });
    let file = adamantine_config::data_dir().join("themes/broken.json");
    let Opened { mut visual, .. } = open_with_theme_files(
        cx,
        Config::default(),
        &[("broken.json", b"not-json".to_vec())],
    );
    show_themes(&mut visual);
    click(&mut visual, leak(invalid_theme_selector("broken.json")));

    assert!(rendered(&mut visual, action(Kind::Theme, Act::Export)).is_none());
    assert!(rendered(&mut visual, action(Kind::Theme, Act::Delete)).is_some());
    assert!(rendered(&mut visual, action(Kind::Theme, Act::ShowInFolder)).is_some());
    keys(&mut visual, "shift-f10");
    choose_from_menu(&mut visual, 1);
    assert_eq!(revealed.borrow().as_slice(), std::slice::from_ref(&file));

    click(&mut visual, action(Kind::Theme, Act::Delete));
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert!(!file.exists());
    assert!(rendered(&mut visual, leak(invalid_theme_selector("broken.json"))).is_none());
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 0);
}

#[gpui::test]
async fn the_themes_rail_entry_scrolls_into_view_at_the_minimum_window_size(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_with_theme_files(cx, Config::default(), &[]);
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    visual.run_until_parked();
    press_library_button(&mut visual);

    keys(
        &mut visual,
        "shift-tab down down down down down down down down down down",
    );

    let modal = bounds_of(&mut visual, LIBRARY_SELECTOR);
    let themes = bounds_of(&mut visual, leak(rail_selector(Kind::Theme)));
    assert!(
        modal.contains(&themes.bottom_right()),
        "{themes:?} outside {modal:?}"
    );
    assert!(rendered(&mut visual, theme_row("Dark")).is_some());
}

/// Saves `contents` as the file `file` of the data directory's themes folder, as an editor
/// does: written beside it, then renamed over it, so the folder never holds it half written.
fn save_theme_file(file: &str, contents: Vec<u8>) {
    let folder = adamantine_config::data_dir().join("themes");
    fs::create_dir_all(&folder).expect("the themes folder is created");
    let draft = folder.join(format!("{file}.swp"));
    fs::write(&draft, contents).expect("the draft is written");
    fs::rename(&draft, folder.join(file)).expect("the draft replaces the theme file");
}

/// Waits on the real filesystem events of the themes folder until `done` holds after a redraw.
fn wait_for_reload(
    visual: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    wait_until(visual, |visual| {
        draw_again(visual);
        done(visual)
    });
}

#[gpui::test]
async fn reloading_one_invalid_chosen_theme_shows_only_the_fallback_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let Opened {
        mut visual, shown, ..
    } = open_with_theme_files(cx, config, &[]);
    assert_eq!(
        toasts(&shown),
        [r#"The theme "Paper" is missing, so Light is shown"#]
    );
    shown.borrow_mut().clear();

    save_theme_file("paper.json", paper("not a colour"));

    wait_for_reload(&mut visual, |_| !toasts(&shown).is_empty());
    assert_eq!(
        toasts(&shown),
        [r#"The theme "Paper" could not be loaded, so Light is shown"#]
    );
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(toast_count(&mut visual), 1);

    save_theme_file("other.json", b"not-json".to_vec());

    wait_for_reload(&mut visual, |_| toasts(&shown).len() == 2);
    assert_eq!(toasts(&shown)[1], "2 themes could not be loaded");
}

#[gpui::test]
async fn a_theme_file_added_while_running_appears_in_the_library_list(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_with_theme_files(cx, Config::default(), &[]);
    show_themes(&mut visual);
    assert!(rendered(&mut visual, theme_row("Paper")).is_none());

    save_theme_file(
        "paper.json",
        theme_file(json!({ "name": "Paper", "mode": "light" })),
    );

    wait_for_reload(&mut visual, |visual| {
        rendered(visual, theme_row("Paper")).is_some()
    });
}

#[gpui::test]
async fn a_themes_folder_created_after_launch_is_watched_by_the_open_appearance_selects(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    let (view, mut visual) = open_visual_app_with_config(cx, Config::default(), startup);
    assert!(!adamantine_config::data_dir().join("themes").exists());
    open_settings_at(&mut visual, Section::Appearance);

    save_theme_file(
        "night.json",
        theme_file(json!({ "name": "Night", "mode": "dark" })),
    );

    wait_for_reload(&mut visual, |visual| {
        settings_modal(&view, visual)
            .read_with(visual, |settings, _| settings.theme_names() == ["Night"])
    });

    save_theme_file(
        "dusk.json",
        theme_file(json!({ "name": "Dusk", "mode": "light" })),
    );

    wait_for_reload(&mut visual, |visual| {
        settings_modal(&view, visual).read_with(visual, |settings, _| {
            settings.theme_names() == ["Dusk", "Night"]
        })
    });
}

/// A light theme called Paper with `background` as its background.
fn paper(background: &str) -> Vec<u8> {
    theme_file(json!({
        "name": "Paper",
        "mode": "light",
        "colors": { "background": background }
    }))
}

/// Opens the window showing Paper, a light theme with the background #123456, from `paper.json`.
fn open_showing_paper(cx: &mut TestAppContext) -> Opened {
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let mut opened = open_with_theme_files(cx, config, &[("paper.json", paper("#123456"))]);
    assert_eq!(shown_theme(&mut opened.visual), "Paper");
    assert_eq!(
        active_look(&mut opened.visual).colors.background,
        rgb(0x123456).into()
    );
    opened
}

#[gpui::test]
async fn editing_the_applied_themes_file_applies_its_new_values_at_once(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened {
        mut visual, shown, ..
    } = open_showing_paper(cx);

    save_theme_file("paper.json", paper("#abcdef"));

    wait_for_reload(&mut visual, |visual| {
        active_look(visual).colors.background == rgb(0xabcdef).into()
    });
    assert_eq!(shown_theme(&mut visual), "Paper");
    assert_eq!(toasts(&shown), Vec::<String>::new());
}

#[gpui::test]
async fn removing_the_applied_themes_file_falls_back_with_a_toast_and_keeps_the_config(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        mut visual,
        shown,
        config_text: written,
        ..
    } = open_showing_paper(cx);

    fs::remove_file(adamantine_config::data_dir().join("themes/paper.json"))
        .expect("the theme file is removed");

    wait_for_reload(&mut visual, |visual| shown_theme(visual) == "Light");
    assert_eq!(
        toasts(&shown),
        [r#"The theme "Paper" is missing, so Light is shown"#]
    );
    assert_eq!(
        config_text(),
        written,
        "a fallback never rewrites the config"
    );
}

#[gpui::test]
async fn an_invalid_edit_to_the_applied_theme_keeps_its_last_valid_version_and_reports_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view,
        mut visual,
        shown,
        config_text: written,
    } = open_showing_paper(cx);
    let applied = active_look(&mut visual);
    show_themes(&mut visual);
    let rows = |visual: &mut VisualTestContext| row_labels(&view, visual);

    save_theme_file("paper.json", paper("not a colour"));

    wait_for_reload(&mut visual, |_| !toasts(&shown).is_empty());
    assert_eq!(toasts(&shown), ["1 theme could not be loaded"]);
    assert_eq!(active_look(&mut visual), applied);
    assert_eq!(config_text(), written);

    save_theme_file("paper.json", b"{ \"themes\": [".to_vec());
    wait_for_reload(&mut visual, |visual| {
        rows(visual)
            .iter()
            .any(|row| row.contains("paper.json") && row.contains("JSON"))
    });
    assert_eq!(
        active_look(&mut visual),
        applied,
        "a file that no longer parses keeps it too"
    );

    save_theme_file("paper.json", paper("#abcdef"));
    wait_for_reload(&mut visual, |visual| {
        active_look(visual).colors.background == rgb(0xabcdef).into()
    });
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(
        toast_count(&mut visual),
        0,
        "a fixed file withdraws the toast"
    );
}

// The theme editor.

/// The theme set file `file` of the data directory's themes folder, as JSON.
fn stored_theme_file(file: &str) -> Value {
    let path = adamantine_config::data_dir().join("themes").join(file);
    let text = fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
    serde_json::from_str(&text).expect("the theme file is JSON")
}

/// The one theme of the theme set file `file`.
fn stored_theme(file: &str) -> Value {
    stored_theme_file(file)["themes"][0].clone()
}

fn theme_file_exists(file: &str) -> bool {
    adamantine_config::data_dir()
        .join("themes")
        .join(file)
        .exists()
}

/// The names of the files in the themes folder, which holds none until one is written.
fn theme_files() -> Vec<String> {
    let folder = adamantine_config::data_dir().join("themes");
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .map(|entry| {
            entry
                .expect("a themes folder entry is readable")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn colour_field(key: &str) -> &'static str {
    leak(colour_field_selector(key))
}

/// Replaces what the colour field of `key` holds with `text`, leaving the focus in it.
fn set_colour(visual: &mut VisualTestContext, key: &str, text: &str) {
    click(visual, colour_field(key));
    keys(visual, SELECT_ALL_KEYS);
    keys(visual, "backspace");
    if !text.is_empty() {
        type_text(visual, text);
    }
}

/// Replaces the editor's name with `name`.
fn set_theme_name(visual: &mut VisualTestContext, name: &str) {
    click(visual, EDITOR_NAME_SELECTOR);
    keys(visual, SELECT_ALL_KEYS);
    keys(visual, "backspace");
    type_text(visual, name);
}

#[gpui::test]
async fn a_double_click_opens_a_custom_themes_editor_and_leaves_a_built_in(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_themes(
        cx,
        Config::default(),
        [json!({ "name": "Paper", "mode": "light" })],
    );
    show_themes(&mut visual);

    double_click(&mut visual, theme_row("Dark"));
    assert_eq!(editor_breadcrumb(&view, &visual), None);

    double_click(&mut visual, theme_row("Paper"));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Paper")
    );
}

/// Opens Library › Themes and the editor of the theme called `name`.
fn edit_theme(visual: &mut VisualTestContext, name: &str) {
    show_themes(visual);
    click(visual, theme_row(name));
    click(visual, action(Kind::Theme, Act::Edit));
}

fn save_draft(visual: &mut VisualTestContext) {
    keys(visual, SAVE_DRAFT_KEYS);
    settle_stored_work(visual);
}

#[gpui::test]
async fn a_colour_change_previews_on_the_window_and_cancel_restores_the_configured_theme(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Paper")
    );

    set_colour(&mut visual, "background", "#abcdef");

    assert_eq!(
        active_look(&mut visual).colors.background,
        rgb(0xabcdef).into()
    );
    assert_eq!(
        stored_theme("paper.json")["colors"]["background"],
        "#123456",
        "a preview writes nothing"
    );

    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(guard_open(&mut visual));
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(shown_theme(&mut visual), "Paper");
    assert_eq!(
        active_look(&mut visual).colors.background,
        rgb(0x123456).into()
    );
}

#[gpui::test]
async fn a_draft_of_the_other_mode_previews_in_its_mode_and_back_or_escape_restore_the_window(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let (view, mut visual) = open_with_themes(
        cx,
        Config::default(),
        [json!({ "name": "Night", "mode": "dark", "colors": { "background": "#002b36" } })],
    );
    let light = active_look(&mut visual);

    edit_theme(&mut visual, "Night");
    let preview = active_look(&mut visual);
    assert_eq!(preview.mode, ToolkitThemeMode::Dark);
    assert_eq!(preview.colors.background, rgb(0x002b36).into());
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(active_look(&mut visual), light);

    click(&mut visual, action(Kind::Theme, Act::Edit));
    assert_eq!(active_look(&mut visual).mode, ToolkitThemeMode::Dark);
    keys(&mut visual, "escape");
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(active_look(&mut visual), light);
}

#[gpui::test]
async fn switching_the_mode_previews_the_window_in_that_mode_and_saving_writes_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } =
        open_with_theme_files(cx, Config::default(), &[("paper.json", paper("#123456"))]);
    edit_theme(&mut visual, "Paper");
    assert_eq!(active_look(&mut visual).mode, ToolkitThemeMode::Light);

    click(&mut visual, theme_mode_selector(Mode::Dark));

    let preview = active_look(&mut visual);
    assert_eq!(preview.mode, ToolkitThemeMode::Dark);
    assert_eq!(preview.colors.background, rgb(0x123456).into());
    save_draft(&mut visual);
    assert_eq!(stored_theme("paper.json")["mode"], "dark");
}

#[gpui::test]
async fn the_mode_is_one_tab_stop_whose_arrow_keys_move_the_choice(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } =
        open_with_theme_files(cx, Config::default(), &[("paper.json", paper("#123456"))]);
    edit_theme(&mut visual, "Paper");
    click(&mut visual, EDITOR_NAME_SELECTOR);

    keys(&mut visual, "tab right");
    assert_eq!(active_look(&mut visual).mode, ToolkitThemeMode::Dark);

    // Coming back into the group lands on the chosen mode, Dark, rather than the first.
    keys(&mut visual, "shift-tab tab left");
    assert_eq!(active_look(&mut visual).mode, ToolkitThemeMode::Light);
}

#[gpui::test]
async fn saving_writes_the_changed_colour_and_keeps_every_key_the_form_does_not_show(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let paper = json!({
        "name": "Paper",
        "mode": "light",
        "author_note": { "by": "hand" },
        "font.family": "Noto Serif",
        "radius": 2,
        "highlight": { "syntax": { "keyword": { "color": "#abcdef" } } },
        "colors": {
            "popover.background": "#222222",
            "background": "#123456",
            "primary.background": "blue-500"
        }
    });
    let Opened {
        view,
        mut visual,
        config_text: written,
        ..
    } = open_with_theme_files(cx, config, &[("paper.json", theme_file(paper.clone()))]);
    edit_theme(&mut visual, "Paper");

    set_colour(&mut visual, "background", "#abcdef");
    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    let mut expected = paper;
    expected["colors"]["background"] = json!("#abcdef");
    let saved = stored_theme("paper.json");
    assert_eq!(saved, expected);
    assert_eq!(
        saved["colors"]
            .as_object()
            .expect("colors is an object")
            .keys()
            .collect::<Vec<_>>(),
        ["popover.background", "background", "primary.background"],
        "the keys keep their order"
    );
    assert_eq!(config_text(), written, "a save leaves Settings alone");
    assert_eq!(shown_theme(&mut visual), "Paper");
    assert_eq!(
        active_look(&mut visual).colors.background,
        rgb(0xabcdef).into(),
        "the applied theme shows the saved value"
    );
}

#[gpui::test]
async fn typing_into_a_derived_colour_leaves_its_input_as_it_was(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    let input = colour_field("foreground");

    for window in [(1200., 720.), (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)] {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        draw_again(&mut visual);
        set_colour(&mut visual, "foreground", "");
        let derived = bounds_of(&mut visual, input);
        type_text(&mut visual, "#");
        assert_eq!(bounds_of(&mut visual, input), derived, "{window:?}");
    }
}

#[gpui::test]
async fn the_editor_offers_no_colour_the_app_never_draws_and_keeps_those_a_file_has(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let file = theme_file(json!({
        "name": "Paper",
        "mode": "light",
        "colors": { "background": "#123456", "chart.1": "#ff0000" }
    }));
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let mut visual = open_with_theme_files(cx, config, &[("paper.json", file)]).visual;
    edit_theme(&mut visual, "Paper");

    click(&mut visual, THEME_COLOUR_FILTER_SELECTOR);
    for group in [
        "accordion",
        "chart",
        "description_list",
        "group_box",
        "skeleton",
        "status_bar",
    ] {
        keys(&mut visual, SELECT_ALL_KEYS);
        type_text(&mut visual, &format!("{group}."));
        let heading = leak(colour_group_selector(group));
        assert_eq!(rendered(&mut visual, heading), None);
        assert_eq!(
            rendered(&mut visual, leak(colour_group_selector("More colours"))),
            None
        );
    }

    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, "backspace");
    assert!(rendered(&mut visual, leak(colour_group_selector("More colours"))).is_some());
    set_colour(&mut visual, "background", "#abcdef");
    save_draft(&mut visual);
    assert_eq!(
        stored_theme("paper.json")["colors"],
        json!({ "background": "#abcdef", "chart.1": "#ff0000" })
    );
}

#[gpui::test]
async fn clearing_a_colour_and_saving_removes_its_key(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");

    set_colour(&mut visual, "background", "");

    save_draft(&mut visual);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_theme("paper.json"),
        json!({ "name": "Paper", "mode": "light", "colors": {} })
    );
}

#[gpui::test]
async fn an_unreadable_colour_is_refused_when_its_field_loses_focus_and_save_is_refused(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    // An inactive test window sends no blur events.
    activate_window(&mut visual);
    edit_theme(&mut visual, "Paper");
    let error = leak(colour_error_selector("background"));

    set_colour(&mut visual, "background", "#abcdef");
    type_text(&mut visual, " and more");
    assert!(
        rendered(&mut visual, error).is_none(),
        "the field says nothing while it is typed in"
    );
    let next = leak(colour_field_selector("foreground"));
    let below = bounds_of(&mut visual, next);
    keys(&mut visual, "tab");
    assert_eq!(bounds_of(&mut visual, next), below);
    assert!(rendered(&mut visual, error).is_some());
    click(&mut visual, leak(colour_field_selector("background")));
    assert!(
        rendered(&mut visual, error).is_none(),
        "the reason does not cover the text being corrected"
    );
    keys(&mut visual, "tab");
    assert!(rendered(&mut visual, error).is_some());
    assert_eq!(
        active_look(&mut visual).colors.background,
        rgb(0xabcdef).into(),
        "the window keeps the last colour that could be read"
    );

    save_draft(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Paper")
    );
    assert!(rendered(&mut visual, EDITOR_ERROR_SELECTOR).is_some());
    assert_eq!(
        fs::read(adamantine_config::data_dir().join("themes/paper.json")).unwrap(),
        paper("#123456")
    );
}

#[gpui::test]
async fn renaming_a_theme_in_use_rewrites_its_file_under_the_new_name_and_updates_the_setting(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("paper");
    let Opened {
        view, mut visual, ..
    } = open_with_theme_files(cx, config, &[("paper.json", paper("#123456"))]);
    assert_eq!(shown_theme(&mut visual), "Paper");
    edit_theme(&mut visual, "Paper");

    set_theme_name(&mut visual, "Parchment Two");
    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert!(!theme_file_exists("paper.json"));
    assert_eq!(
        stored_theme("parchment-two.json"),
        json!({ "name": "Parchment Two", "mode": "light", "colors": { "background": "#123456" } })
    );
    let appearance = saved_config().appearance;
    assert_eq!(appearance.theme, custom("Parchment Two"));
    assert_eq!(shown_theme(&mut visual), "Parchment Two");
    assert!(rendered(&mut visual, theme_row("Parchment Two")).is_some());
}

#[gpui::test]
async fn a_name_another_theme_has_in_any_case_is_refused_inline(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    let below = bounds_of(&mut visual, THEME_EDITOR_MODE_SELECTOR);

    set_theme_name(&mut visual, "dark");
    assert_eq!(bounds_of(&mut visual, THEME_EDITOR_MODE_SELECTOR), below);
    assert!(rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_some());
    save_draft(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Paper")
    );
    assert_eq!(stored_theme("paper.json")["name"], "Paper");

    set_theme_name(&mut visual, "PAPER");
    assert!(
        rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_none(),
        "the theme's own name is no clash"
    );
}

#[gpui::test]
async fn new_starts_unnamed_in_the_window_mode_with_every_colour_derived_and_writes_on_save(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view,
        mut visual,
        config_text: written,
        ..
    } = open_with_theme_files(cx, dark_mode(), &[]);
    show_themes(&mut visual);
    click(&mut visual, theme_row("Dark"));

    keys(&mut visual, NEW_ITEM_KEYS);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / New theme")
    );
    assert_eq!(active_look(&mut visual).mode, ToolkitThemeMode::Dark);
    save_draft(&mut visual);
    assert!(
        editor_breadcrumb(&view, &visual).is_some(),
        "a theme needs a name"
    );
    assert!(rendered(&mut visual, EDITOR_NAME_ERROR_SELECTOR).is_some());
    assert_eq!(theme_files(), Vec::<String>::new());

    set_theme_name(&mut visual, "Fresh");
    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_theme("fresh.json"),
        json!({ "name": "Fresh", "mode": "dark" })
    );
    assert_eq!(config_text(), written);
    assert!(rendered(&mut visual, theme_row("Fresh")).is_some());
}

#[gpui::test]
async fn what_changes_in_a_theme_while_it_is_saved_is_an_unsaved_change_of_its_new_file(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_with_theme_files(cx, dark_mode(), &[]);
    press_library_button(&mut visual);
    let held = view.update(&mut visual, |view, cx| view.hold_writes(cx));
    click_unsettled(&mut visual, leak(rail_selector(Kind::Theme)));
    click_unsettled(&mut visual, NEW_SELECTOR);
    type_into_focus(&mut visual, "Fresh");
    press_unsettled(&mut visual, SAVE_DRAFT_KEYS);
    assert_eq!(theme_files(), Vec::<String>::new(), "the save waits");
    type_into_focus(&mut visual, "er");
    click_unsettled(&mut visual, colour_field("background"));
    type_into_focus(&mut visual, "#123456");
    drop(held);
    settle_stored_work(&mut visual);

    assert_eq!(
        stored_theme("fresh.json"),
        json!({ "name": "Fresh", "mode": "dark" })
    );
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Fresh")
    );
    assert_eq!(file_notice(&view, &visual), None);
    let background = |visual: &mut VisualTestContext| active_look(visual).colors.background;
    assert_eq!(background(&mut visual), rgb(0x123456).into(), "previewed");

    save_draft(&mut visual);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(theme_files(), ["fresher.json"]);
    assert_eq!(
        stored_theme("fresher.json"),
        json!({ "name": "Fresher", "mode": "dark", "colors": { "background": "#123456" } })
    );
}

#[gpui::test]
async fn duplicating_a_built_in_copies_the_colours_it_shows_under_the_next_free_copy_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_with_theme_files(
        cx,
        Config::default(),
        &[(
            "light-copy.json",
            theme_file(json!({ "name": "LIGHT (COPY)", "mode": "light" })),
        )],
    );
    let light = active_look(&mut visual);
    show_themes(&mut visual);
    click(&mut visual, theme_row("Light"));

    keys(&mut visual, DUPLICATE_ITEM_KEYS);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Light (copy 2)")
    );
    assert!(!theme_file_exists("light-copy-2.json"));
    save_draft(&mut visual);
    assert_eq!(stored_theme("light-copy-2.json")["name"], "Light (copy 2)");
    keys(&mut visual, "escape");
    assert!(library_closed(&view, &visual));
    open_settings_at(&mut visual, Section::Appearance);
    pick_theme(&mut visual, &custom("Light (copy 2)"));

    let copy = active_look(&mut visual);
    assert_eq!(copy.colors, light.colors);
    assert_eq!(copy.highlight, light.highlight);
    assert_eq!(copy.font_family, light.font_family);
}

#[gpui::test]
async fn duplicating_a_custom_theme_copies_its_stored_object_as_it_is(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let paper = json!({
        "name": "Paper",
        "mode": "light",
        "unknown": [1, 2],
        "colors": { "background": "#123456", "popover.background": "#222222" }
    });
    let Opened { mut visual, .. } = open_with_theme_files(
        cx,
        Config::default(),
        &[("paper.json", theme_file(paper.clone()))],
    );
    show_themes(&mut visual);
    click(&mut visual, theme_row("Paper"));

    click(&mut visual, action(Kind::Theme, Act::Duplicate));
    save_draft(&mut visual);

    let mut expected = paper;
    expected["name"] = json!("Paper (copy)");
    assert_eq!(stored_theme("paper-copy.json"), expected);
}

#[gpui::test]
async fn f2_opens_the_editor_of_the_focused_theme_with_its_name_focused(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_showing_paper(cx);
    show_themes(&mut visual);
    click(&mut visual, theme_row("Paper"));

    keys(&mut visual, "f2");
    keys(&mut visual, SELECT_ALL_KEYS);
    type_text(&mut visual, "Vellum");
    save_draft(&mut visual);

    assert_eq!(stored_theme("vellum.json")["name"], "Vellum");
}

#[gpui::test]
async fn leaving_a_changed_theme_draft_asks_first(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");

    keys(&mut visual, "escape");
    assert!(guard_open(&mut visual));
    click(&mut visual, UNSAVED_CANCEL_SELECTOR);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Paper")
    );

    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(guard_open(&mut visual));
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(stored_theme("paper.json")["colors"].get("foreground"), None);
}

#[gpui::test]
async fn edit_beside_the_appearance_select_opens_the_chosen_theme_or_a_duplicate_and_returns_to_settings(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);

    open_settings_at(&mut visual, Section::Appearance);
    click(&mut visual, THEME_SELECT_EDIT_SELECTOR);
    assert!(view.read_with(&visual, |view, _| view.settings_modal().is_none()));
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Paper")
    );
    assert!(rendered(&mut visual, EDITOR_BACK_SELECTOR).is_some());
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(library_closed(&view, &visual));
    assert_eq!(breadcrumb(&view, &visual), "Settings / Appearance");

    pick_theme(&mut visual, &ThemeChoice::Dark);
    click(&mut visual, THEME_SELECT_EDIT_SELECTOR);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Dark (copy)")
    );
    assert_eq!(active_look(&mut visual).mode, ToolkitThemeMode::Dark);
}

#[gpui::test]
async fn filtering_colours_reveals_a_collapsed_field_and_editing_it_previews(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    let filter = THEME_COLOUR_FILTER_SELECTOR;
    let popover = colour_field("popover.background");
    assert!(rendered(&mut visual, popover).is_none());

    click(&mut visual, filter);
    type_text(&mut visual, "PoPoVeR.BaCkGrOuNd");
    assert!(rendered(&mut visual, popover).is_some());
    assert!(rendered(&mut visual, leak(colour_group_selector("App colours"))).is_none());
    assert!(rendered(&mut visual, colour_field("popover.foreground")).is_none());
    assert!(rendered(&mut visual, colour_field("background")).is_none());

    set_colour(&mut visual, "popover.background", "#2468ac");
    assert_eq!(
        active_look(&mut visual).colors.popover,
        rgb(0x2468ac).into()
    );

    click(&mut visual, filter);
    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, "backspace");
    type_text(&mut visual, "FoCuS RiNg");
    assert!(rendered(&mut visual, colour_field("ring")).is_some());
    assert!(rendered(&mut visual, popover).is_none());

    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, "backspace");
    assert!(rendered(&mut visual, colour_field("background")).is_some());
    assert!(rendered(&mut visual, popover).is_none());

    let group = leak(colour_group_selector("popover"));
    let position = rendered(&mut visual, filter).unwrap().center();
    let distance = rendered(&mut visual, group).unwrap().center().y - position.y;
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), -distance)),
        ..ScrollEvent::default()
    });
    visual.run_until_parked();
    click(&mut visual, group);
    assert!(rendered(&mut visual, popover).is_some());

    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), distance)),
        ..ScrollEvent::default()
    });
    visual.run_until_parked();
    click(&mut visual, filter);
    type_text(&mut visual, "Focus ring");
    assert!(rendered(&mut visual, popover).is_none());
    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, "backspace");
    assert!(rendered(&mut visual, popover).is_some());

    save_draft(&mut visual);
    assert_eq!(
        stored_theme("paper.json")["colors"]["popover.background"],
        "#2468ac"
    );
}

#[gpui::test]
async fn reset_all_colours_requires_confirmation_and_discard_restores_the_configured_theme(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        mut visual, shown, ..
    } = open_showing_paper(cx);
    let original = active_look(&mut visual);
    edit_theme(&mut visual, "Paper");

    click(&mut visual, THEME_EDITOR_RESET_COLOURS_SELECTOR);
    assert_eq!(
        shown.borrow().last(),
        Some(&FeedbackText::Question {
            title: "Reset all colours",
            body: "Reset all colours in \"Paper\"? Every colour in this editor, the base colours included, goes back to its default for the theme's mode. The theme file changes when you save.".into(),
        }),
    );
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_some());
    activate_focused(&mut visual);
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_none());
    assert_eq!(active_look(&mut visual), original);

    click(&mut visual, THEME_EDITOR_RESET_COLOURS_SELECTOR);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);
    assert!(rendered(&mut visual, CONFIRM_ACCEPT_SELECTOR).is_none());

    let derived = active_look(&mut visual);
    assert_ne!(derived.colors.background, original.colors.background);
    assert_eq!(derived.colors.popover, derived.colors.background);
    assert_eq!(
        stored_theme_file("paper.json"),
        serde_json::from_slice::<Value>(&paper("#123456")).unwrap()
    );

    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(guard_open(&mut visual));
    click(&mut visual, UNSAVED_DISCARD_SELECTOR);
    assert_eq!(active_look(&mut visual), original);
    assert_eq!(
        stored_theme("paper.json")["colors"]["background"],
        "#123456"
    );
}

#[gpui::test]
async fn saving_a_reset_removes_base_and_other_colours_and_keeps_non_colour_keys(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let paper = json!({
        "name": "Paper",
        "mode": "light",
        "font.family": "Noto Serif",
        "radius": 2,
        "shadow": false,
        "highlight": { "syntax": { "keyword": { "color": "#abcdef" } } },
        "notes": { "by": "hand" },
        "colors": {
            "background": "#123456",
            "popover.background": "#222222",
            "link.hover": null,
            "future.key": { "value": "unknown" }
        }
    });
    let Opened { mut visual, .. } =
        open_with_theme_files(cx, config, &[("paper.json", theme_file(paper.clone()))]);
    edit_theme(&mut visual, "Paper");
    assert_eq!(
        active_look(&mut visual).colors.popover,
        rgb(0x222222).into()
    );

    click(&mut visual, THEME_EDITOR_RESET_COLOURS_SELECTOR);
    click(&mut visual, CONFIRM_ACCEPT_SELECTOR);

    assert_eq!(stored_theme("paper.json"), paper, "reset writes nothing");
    assert_ne!(
        active_look(&mut visual).colors.popover,
        rgb(0x222222).into()
    );
    save_draft(&mut visual);

    let mut expected = paper;
    expected["colors"] = json!({ "future.key": { "value": "unknown" } });
    assert_eq!(stored_theme("paper.json"), expected);
}

#[gpui::test]
async fn an_invalid_colour_remains_reachable_across_filters_and_after_a_refused_save(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_showing_paper(cx);
    activate_window(&mut visual);
    edit_theme(&mut visual, "Paper");
    let filter = THEME_COLOUR_FILTER_SELECTOR;
    let key = "button.background";
    let button = colour_field(key);
    let inline_error = leak(colour_error_selector(key));
    assert!(rendered(&mut visual, button).is_none());

    click(&mut visual, filter);
    type_text(&mut visual, "button");
    set_colour(&mut visual, key, "#zz");
    click(&mut visual, filter);
    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, "backspace");
    save_draft(&mut visual);

    assert!(rendered(&mut visual, EDITOR_ERROR_SELECTOR).is_some());
    assert!(
        rendered(&mut visual, button).is_some(),
        "the invalid group stays expanded"
    );
    assert!(rendered(&mut visual, inline_error).is_some());
    assert_eq!(
        stored_theme("paper.json")["colors"]["background"],
        "#123456"
    );
    assert!(stored_theme("paper.json")["colors"].get(key).is_none());

    click(&mut visual, filter);
    type_text(&mut visual, "Focus ring");
    assert!(
        rendered(&mut visual, button).is_some(),
        "the filter keeps invalid fields"
    );
    assert!(rendered(&mut visual, inline_error).is_some());
    assert!(rendered(&mut visual, colour_field("ring")).is_some());
    assert!(rendered(&mut visual, colour_field("button.foreground")).is_none());

    set_colour(&mut visual, key, "#2468ac");
    assert_eq!(active_look(&mut visual).colors.button, rgb(0x2468ac).into());
    assert!(rendered(&mut visual, inline_error).is_none());
    click(&mut visual, filter);
    assert!(rendered(&mut visual, button).is_none());
    keys(&mut visual, SELECT_ALL_KEYS);
    keys(&mut visual, "backspace");
    assert!(
        rendered(&mut visual, button).is_none(),
        "the group's default collapse returns"
    );
    save_draft(&mut visual);
    assert_eq!(stored_theme("paper.json")["colors"][key], "#2468ac");
}

// The theme editor's "file changed on disk" notice.

/// The accessible label of the open theme editor's notice that its file changed on disk, while
/// it shows.
fn file_notice(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    library(view, visual).read_with(visual, |library, cx| {
        let editor = library
            .editor::<ThemeEditor>()
            .expect("the theme editor is open");
        editor.read(cx).file_notice()
    })
}

#[gpui::test]
async fn a_hand_edit_to_the_edited_themes_file_offers_reload_which_loads_it_in_place_of_the_draft(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");
    assert_eq!(file_notice(&view, &visual), None);
    let places = |visual: &mut VisualTestContext| {
        [THEME_EDITOR_MODE_SELECTOR, EDITOR_SAVE_SELECTOR].map(|part| bounds_of(visual, part))
    };
    let before = places(&mut visual);

    save_theme_file("paper.json", paper("#abcdef"));

    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });
    assert_eq!(
        file_notice(&view, &visual).as_deref(),
        Some("This theme's file changed on disk")
    );
    assert_eq!(places(&mut visual), before, "the notice moves nothing");
    let draft = active_look(&mut visual);
    assert_eq!(
        (draft.colors.background, draft.colors.foreground),
        (rgb(0x123456).into(), rgb(0x111111).into()),
        "the draft stays on the window until the user chooses"
    );

    click(&mut visual, THEME_FILE_RELOAD_SELECTOR);

    assert_eq!(file_notice(&view, &visual), None);
    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Paper")
    );
    let reloaded = active_look(&mut visual);
    assert_eq!(reloaded.colors.background, rgb(0xabcdef).into());
    assert_ne!(reloaded.colors.foreground, rgb(0x111111).into());
    click(&mut visual, EDITOR_CANCEL_SELECTOR);
    assert!(!guard_open(&mut visual), "the reloaded form is the file");
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_theme("paper.json"),
        json!({ "name": "Paper", "mode": "light", "colors": { "background": "#abcdef" } })
    );
}

#[gpui::test]
async fn keep_editing_dismisses_the_notice_until_the_next_change_and_save_writes_the_draft_over_the_file(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");
    let hand_edit = |background: &str| {
        theme_file(json!({
            "name": "Paper",
            "mode": "light",
            "radius": 3,
            "colors": { "background": background }
        }))
    };

    save_theme_file("paper.json", hand_edit("#abcdef"));
    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });
    click(&mut visual, THEME_FILE_KEEP_EDITING_SELECTOR);
    assert_eq!(file_notice(&view, &visual), None);
    assert!(rendered(&mut visual, THEME_FILE_NOTICE_SELECTOR).is_none());

    save_theme_file("paper.json", hand_edit("#fedcba"));
    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });
    click(&mut visual, THEME_FILE_KEEP_EDITING_SELECTOR);
    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_theme("paper.json"),
        json!({
            "name": "Paper",
            "mode": "light",
            "radius": 3,
            "colors": { "background": "#123456", "foreground": "#111111" }
        }),
        "the draft wins wherever the form shows it, and the file's own content everywhere else"
    );
}

#[gpui::test]
async fn a_deleted_file_shows_the_notice_without_reload_and_save_writes_the_draft_to_it_again(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view,
        mut visual,
        config_text: written,
        ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");

    fs::remove_file(adamantine_config::data_dir().join("themes/paper.json"))
        .expect("the theme file is removed");

    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });
    assert_eq!(
        file_notice(&view, &visual).as_deref(),
        Some(
            "This theme's file changed on disk. The file was deleted. Save writes the draft to it again."
        )
    );
    click(&mut visual, THEME_FILE_RELOAD_SELECTOR);
    assert!(
        file_notice(&view, &visual).is_some(),
        "Reload has nothing to load"
    );

    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_theme("paper.json"),
        json!({
            "name": "Paper",
            "mode": "light",
            "colors": { "background": "#123456", "foreground": "#111111" }
        })
    );
    assert_eq!(config_text(), written, "the name did not change");
    assert_eq!(shown_theme(&mut visual), "Paper");
}

#[gpui::test]
async fn the_editors_own_saves_and_renames_never_show_the_notice(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    // A listing that shows a file written after a save was read after that save, so once it is
    // shown, the watcher has reported the save too.
    let listed_after_save = |visual: &mut VisualTestContext, file: &str, name: &str| {
        save_theme_file(file, theme_file(json!({ "name": name, "mode": "dark" })));
        wait_for_reload(visual, |visual| {
            library(&view, visual).read_with(visual, |library, cx| {
                library
                    .row_labels(cx)
                    .iter()
                    .any(|row| row.starts_with(name))
            })
        });
    };

    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "background", "#abcdef");
    save_draft(&mut visual);
    edit_theme(&mut visual, "Paper");
    listed_after_save(&mut visual, "night.json", "Night");
    assert_eq!(file_notice(&view, &visual), None);

    set_theme_name(&mut visual, "Parchment");
    save_draft(&mut visual);
    assert!(!theme_file_exists("paper.json"));
    edit_theme(&mut visual, "Parchment");
    listed_after_save(&mut visual, "dusk.json", "Dusk");
    assert_eq!(file_notice(&view, &visual), None);
    assert!(rendered(&mut visual, THEME_FILE_NOTICE_SELECTOR).is_none());
}

#[gpui::test]
async fn a_file_turned_invalid_shows_why_without_reload_and_save_writes_every_colour_the_form_shows(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");

    save_theme_file("paper.json", paper("not a colour"));

    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });
    let notice = file_notice(&view, &visual).expect("the notice shows");
    assert!(
        notice.starts_with("This theme's file changed on disk. It cannot be loaded: ")
            && notice.contains("not a colour"),
        "{notice}"
    );
    click(&mut visual, THEME_FILE_RELOAD_SELECTOR);
    assert_eq!(
        file_notice(&view, &visual),
        Some(notice),
        "Reload has nothing to load"
    );

    click(&mut visual, THEME_FILE_KEEP_EDITING_SELECTOR);
    assert_eq!(file_notice(&view, &visual), None);
    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_theme("paper.json"),
        json!({ "name": "Paper", "mode": "light", "colors": { "background": "#123456" } }),
        "the draft's background replaces the one that could not be read"
    );
    assert_eq!(shown_theme(&mut visual), "Paper");
}

#[gpui::test]
async fn save_after_keep_editing_writes_every_colour_the_form_shows_including_all_colours(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let paper = |colors: Value| {
        theme_file(json!({ "name": "Paper", "mode": "light", "radius": 3, "colors": colors }))
    };
    let Opened {
        view, mut visual, ..
    } = open_with_theme_files(
        cx,
        config,
        &[(
            "paper.json",
            paper(json!({ "background": "#123456", "popover.background": "#222222" })),
        )],
    );
    edit_theme(&mut visual, "Paper");
    click(&mut visual, THEME_COLOUR_FILTER_SELECTOR);
    type_text(&mut visual, "popover");
    set_colour(&mut visual, "popover.foreground", "#2468ac");

    save_theme_file(
        "paper.json",
        paper(json!({
            "background": "#123456",
            "popover.background": "#999999",
            "link.hover": "#555555"
        })),
    );
    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });
    click(&mut visual, THEME_FILE_KEEP_EDITING_SELECTOR);
    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_theme("paper.json"),
        json!({
            "name": "Paper",
            "mode": "light",
            "radius": 3,
            "colors": {
                "background": "#123456",
                "popover.background": "#222222",
                "popover.foreground": "#2468ac"
            }
        }),
        "the colours the form holds replace the hand edit's, and a colour the form shows as derived \
         loses the key the hand edit set"
    );
}

#[gpui::test]
async fn saving_writes_the_edited_file_and_never_another_that_takes_its_name(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme = custom("Paper");
    let Opened {
        view, mut visual, ..
    } = open_with_theme_files(cx, config, &[("zz-paper.json", paper("#123456"))]);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");
    let namesake = paper("#999999");

    save_theme_file("a-paper.json", namesake.clone());
    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        fs::read(adamantine_config::data_dir().join("themes/a-paper.json"))
            .expect("the namesake is readable"),
        namesake,
        "a file that only shares the edited theme's name is never written"
    );
    assert_eq!(
        stored_theme("zz-paper.json"),
        json!({
            "name": "Paper",
            "mode": "light",
            "colors": { "background": "#123456", "foreground": "#111111" }
        })
    );
}

#[gpui::test]
async fn a_hand_edit_written_just_before_save_shows_the_notice_instead_of_merging_with_the_draft(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");
    let hand_edit = theme_file(json!({
        "name": "Paper",
        "mode": "light",
        "radius": 3,
        "colors": { "background": "#abcdef" }
    }));

    // Saved at once, before the watcher can report the hand edit.
    save_theme_file("paper.json", hand_edit.clone());
    save_draft(&mut visual);

    assert_eq!(
        editor_breadcrumb(&view, &visual).as_deref(),
        Some("Library / Themes / Paper"),
        "the save is refused and the editor stays open"
    );
    assert_eq!(
        fs::read(adamantine_config::data_dir().join("themes/paper.json"))
            .expect("the theme file is readable"),
        hand_edit,
        "the draft is not merged into the hand edit"
    );
    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });
    assert_eq!(
        file_notice(&view, &visual).as_deref(),
        Some("This theme's file changed on disk")
    );

    click(&mut visual, THEME_FILE_KEEP_EDITING_SELECTOR);
    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_theme("paper.json"),
        json!({
            "name": "Paper",
            "mode": "light",
            "radius": 3,
            "colors": { "background": "#123456", "foreground": "#111111" }
        }),
        "after Keep editing, Save writes the draft over the hand edit deliberately"
    );
}

#[gpui::test]
async fn save_after_keep_editing_over_a_file_that_no_longer_parses_writes_that_file_and_no_other(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");

    save_theme_file("paper.json", b"{ \"themes\": [".to_vec());
    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });
    click(&mut visual, THEME_FILE_KEEP_EDITING_SELECTOR);
    save_draft(&mut visual);

    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(theme_files(), ["paper.json"], "no second file is written");
    assert_eq!(
        stored_theme("paper.json"),
        json!({
            "name": "Paper",
            "mode": "light",
            "colors": { "background": "#123456", "foreground": "#111111" }
        })
    );
}

#[gpui::test]
async fn after_keep_editing_the_preview_shows_what_save_writes(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");
    let inherited = active_look(&mut visual).radius;
    assert_ne!(inherited, px(3.));

    save_theme_file(
        "paper.json",
        theme_file(json!({
            "name": "Paper",
            "mode": "light",
            "radius": 3,
            "colors": { "background": "#abcdef" }
        })),
    );
    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });
    assert_eq!(
        active_look(&mut visual).radius,
        inherited,
        "the draft stays on the window until the user chooses"
    );

    click(&mut visual, THEME_FILE_KEEP_EDITING_SELECTOR);

    let look = active_look(&mut visual);
    assert_eq!(
        look.radius,
        px(3.),
        "the hand edit's radius, which Save keeps"
    );
    assert_eq!(
        (look.colors.background, look.colors.foreground),
        (rgb(0x123456).into(), rgb(0x111111).into()),
        "every colour the form shows, which Save writes"
    );
}

#[gpui::test]
async fn a_save_under_the_file_notice_says_to_keep_editing_until_that_is_pressed(
    cx: &mut TestAppContext,
) {
    const REFUSED: &str = "Press Keep editing to save over the changed file.";
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");

    for (round, window) in [(1200., 720.), (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)]
        .into_iter()
        .enumerate()
    {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        draw_again(&mut visual);
        let broken = "{".repeat(round + 1).into_bytes();
        save_theme_file("paper.json", broken.clone());
        wait_for_reload(&mut visual, |visual| {
            rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
        });
        let places = |visual: &mut VisualTestContext| {
            [THEME_FILE_NOTICE_SELECTOR, EDITOR_SAVE_SELECTOR].map(|part| bounds_of(visual, part))
        };
        let before = places(&mut visual);
        let announced = ["Alert", "Status"]
            .into_iter()
            .flat_map(|role| spoken(&mut visual, role))
            .filter(|(name, text)| format!("{name} {text}").contains("changed on disk"))
            .collect::<Vec<_>>();
        assert_eq!(announced.len(), 1, "{window:?}: {announced:?}");

        save_draft(&mut visual);

        assert_eq!(editor_error(&view, &visual).as_deref(), Some(REFUSED));
        assert_eq!(places(&mut visual), before, "{window:?}: nothing moves");
        assert_eq!(
            fs::read(adamantine_config::data_dir().join("themes/paper.json"))
                .expect("the theme file is readable"),
            broken,
            "the changed file is not written over"
        );

        click(&mut visual, THEME_FILE_KEEP_EDITING_SELECTOR);
        assert_eq!(editor_error(&view, &visual), None, "{window:?}");
    }

    save_draft(&mut visual);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
    assert_eq!(
        stored_theme("paper.json")["colors"]["foreground"],
        json!("#111111")
    );
}

#[gpui::test]
async fn a_save_over_a_file_just_deleted_does_not_ask_for_keep_editing(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened {
        view, mut visual, ..
    } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    set_colour(&mut visual, "foreground", "#111111");

    fs::remove_file(adamantine_config::data_dir().join("themes/paper.json"))
        .expect("the theme file is removed");
    save_draft(&mut visual);
    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });

    assert_eq!(
        editor_error(&view, &visual),
        None,
        "the notice says Save writes it"
    );
    save_draft(&mut visual);
    assert_eq!(editor_breadcrumb(&view, &visual), None);
}

#[gpui::test]
async fn the_smallest_window_shows_the_file_notice_as_one_row_with_both_ways_out(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    visual.simulate_resize(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT)));
    draw_again(&mut visual);
    let save = bounds_of(&mut visual, EDITOR_SAVE_SELECTOR);
    let mode = bounds_of(&mut visual, THEME_EDITOR_MODE_SELECTOR);

    save_theme_file("paper.json", b"{".to_vec());
    wait_for_reload(&mut visual, |visual| {
        rendered(visual, THEME_FILE_NOTICE_SELECTOR).is_some()
    });

    let notice = bounds_of(&mut visual, THEME_FILE_NOTICE_SELECTOR);
    assert!(notice.size.height <= px(40.), "{notice:?}");
    for part in [
        details_of("theme-editor-file-line"),
        THEME_FILE_RELOAD_SELECTOR,
        THEME_FILE_KEEP_EDITING_SELECTOR,
    ] {
        let bounds = bounds_of(&mut visual, part);
        assert!(notice.contains(&bounds.center()), "{part}: {bounds:?}");
        assert!(bounds.right() <= px(MIN_WINDOW_WIDTH), "{part}: {bounds:?}");
    }
    assert_eq!(bounds_of(&mut visual, EDITOR_SAVE_SELECTOR), save);
    assert_eq!(bounds_of(&mut visual, THEME_EDITOR_MODE_SELECTOR), mode);
}

#[gpui::test]
async fn a_colour_button_is_framed_so_that_a_colour_of_the_page_still_shows(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    let swatch = "theme-colour-background-swatch";

    draw_again(&mut visual);
    let bounds = bounds_of(&mut visual, swatch);
    let framed = visual.update(|window, cx| {
        let edge = Theme::global(cx).foreground.opacity(0.3);
        let bounds = bounds.scale(window.scale_factor());
        window.painted_quads().into_iter().any(|quad| {
            quad.border_color == edge
                && quad.border_widths.top > ScaledPixels::from(0.)
                && quad.bounds == bounds
        })
    });

    assert!(framed);
}

#[gpui::test]
async fn the_circle_of_the_mode_not_chosen_is_edged_like_an_unchecked_box(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");

    draw_again(&mut visual);
    let option = bounds_of(&mut visual, theme_mode_selector(Mode::Dark));
    let edged = visual.update(|window, cx| {
        let edge = Theme::global(cx).muted_foreground;
        let option = option.scale(window.scale_factor());
        window.painted_quads().into_iter().any(|quad| {
            quad.border_color == edge
                && quad.border_widths.top > ScaledPixels::from(0.)
                && option.union(&quad.bounds) == option
        })
    });

    assert!(edged);
}

#[gpui::test]
async fn the_group_headings_stay_in_place_whatever_their_length_and_the_filter(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let Opened { mut visual, .. } = open_showing_paper(cx);
    edit_theme(&mut visual, "Paper");
    let label = colour_group_part("popover", "label");
    let height = |visual: &mut VisualTestContext| {
        bounds_of(visual, colour_group_part("popover", "heading"))
            .size
            .height
    };
    let closed = bounds_of(&mut visual, label);
    let other = bounds_of(&mut visual, colour_group_part("switch", "label"));
    assert_eq!(
        closed.left(),
        other.left(),
        "whatever the length of the name"
    );
    let row = height(&mut visual);

    click(&mut visual, THEME_COLOUR_FILTER_SELECTOR);
    type_text(&mut visual, "popover.background");

    assert_eq!(bounds_of(&mut visual, label).left(), closed.left());
    assert_eq!(height(&mut visual), row);
}
