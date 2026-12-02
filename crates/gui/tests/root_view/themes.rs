//! Themes reach the window through the theme installer, each built from scratch: the built-in
//! Light and Dark, and the theme files of the data directory's themes folder, picked in
//! Settings › Appearance or named in the config, at launch, on a Settings pick and under System.

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::time::Duration;

use adamantine_app::theme_store::Mode;
use adamantine_core::config::{Config, ThemeMode};
use adamantine_gui::app_view::{AppView, FeedbackText};
use adamantine_gui::settings_modal::Section;
use gpui::{Entity, Pixels, SharedString, TestAppContext, VisualTestContext, rgb};
use gpui_component::highlighter::{HighlightTheme, HighlightThemeStyle};
use gpui_component::{
    Theme, ThemeColor, ThemeMode as ToolkitThemeMode, ThemeRegistry, ThemeTokens,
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

/// The colours the toolkit's own default theme for `mode` resolves to.
fn toolkit_default_colors(cx: &mut TestAppContext, mode: ToolkitThemeMode) -> ThemeColor {
    cx.update(|cx| {
        let default = ThemeRegistry::global(cx).default_themes()[&mode].clone();
        let mut toolkit = Theme::global(cx).clone();
        toolkit.apply_config(&default);
        toolkit.colors
    })
}

fn toolkit_default_highlight(mode: ToolkitThemeMode) -> HighlightThemeStyle {
    match mode {
        ToolkitThemeMode::Light => HighlightTheme::default_light().style.clone(),
        ToolkitThemeMode::Dark => HighlightTheme::default_dark().style.clone(),
    }
}

fn dark_mode() -> Config {
    let mut config = Config::default();
    config.appearance.theme_mode = ThemeMode::Dark;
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
    let (window, view) = open_app(cx, Config::default());

    for (setting, mode, name) in [
        (ThemeMode::Light, ToolkitThemeMode::Light, "Light"),
        (ThemeMode::Dark, ToolkitThemeMode::Dark, "Dark"),
    ] {
        set_theme_mode(cx, window, &view, setting);

        let look = active_look(cx);
        assert_eq!(look.name.as_ref(), name);
        assert_eq!(look.mode, mode);
        assert_eq!(look.font_family.as_ref(), "Noto Sans");
        assert_eq!(look.font_size, gpui::px(14.));
        assert_eq!(look.radius, gpui::px(6.));
        assert_eq!(look.radius_lg, gpui::px(8.));
        assert_eq!(look.colors, toolkit_default_colors(cx, mode));
        assert_eq!(look.highlight, toolkit_default_highlight(mode));
    }
}

#[gpui::test]
async fn switching_light_to_dark_and_back_gives_the_same_themes_each_time(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());
    let light = active_look(cx);
    set_theme_mode(cx, window, &view, ThemeMode::Dark);
    let dark = active_look(cx);

    set_theme_mode(cx, window, &view, ThemeMode::Light);
    assert_eq!(active_look(cx), light);
    set_theme_mode(cx, window, &view, ThemeMode::Dark);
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
    pick_theme(&mut visual, Mode::Light, "Everything Set");
    assert_eq!(active_look(&mut visual).radius, gpui::px(0.));

    pick_theme(&mut visual, Mode::Light, "Light");

    assert_eq!(active_look(&mut visual), light);
}

#[gpui::test]
async fn system_mode_installs_the_built_in_of_the_window_appearance(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (window, view) = open_app(cx, Config::default());
    let light = active_look(cx);
    set_theme_mode(cx, window, &view, ThemeMode::Dark);

    set_theme_mode(cx, window, &view, ThemeMode::System);

    // The headless platform's windows report a light appearance.
    assert_eq!(active_look(cx), light);
}

#[gpui::test]
async fn system_mode_shows_the_light_theme_the_config_names_under_a_light_appearance(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.light_theme = "paper".to_owned();
    config.appearance.dark_theme = "Night".to_owned();

    let (_view, mut visual) = open_with_themes(
        cx,
        config,
        [
            json!({ "name": "Paper", "mode": "light", "colors": { "background": "#fdf6e3" } }),
            json!({ "name": "Night", "mode": "dark", "colors": { "background": "#002b36" } }),
        ],
    );

    // The headless platform's windows report a light appearance, and the slot's name matches
    // the theme's whatever its case.
    let look = active_look(&mut visual);
    assert_eq!(look.name.as_ref(), "Paper");
    assert_eq!(look.mode, ToolkitThemeMode::Light);
}

#[gpui::test]
async fn under_system_a_dark_pick_waits_for_a_dark_appearance(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_view, mut visual) = open_with_themes(
        cx,
        Config::default(),
        [json!({ "name": "Night", "mode": "dark", "colors": { "background": "#002b36" } })],
    );
    let light = active_look(&mut visual);
    open_settings_at(&mut visual, Section::Appearance);

    pick_theme(&mut visual, Mode::Dark, "Night");

    assert_eq!(active_look(&mut visual), light);
    assert_eq!(saved_config().appearance.dark_theme, "Night");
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

    pick_theme(&mut visual, Mode::Dark, "Two Colours");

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
    let dark = active_look(&mut visual);
    open_settings_at(&mut visual, Section::Appearance);

    pick_theme(&mut visual, Mode::Dark, "Bare");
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
    assert_eq!(bare.mono_font_family, dark.mono_font_family);
    assert_eq!(bare.mono_font_size, dark.mono_font_size);
    assert_eq!(bare.window_radius, dark.window_radius);
    assert_eq!(bare.shadow, dark.shadow);
    assert_eq!(bare.highlight, dark.highlight);

    pick_theme(&mut visual, Mode::Dark, "Square");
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

    pick_theme(&mut visual, Mode::Dark, "Brighter Links");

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
    pick_theme(&mut visual, Mode::Light, "Brighter Keywords");

    pick_theme(&mut visual, Mode::Light, "Null Highlight");

    assert_eq!(
        active_look(&mut visual).highlight,
        toolkit_default_highlight(ToolkitThemeMode::Light)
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

    pick_theme(&mut visual, Mode::Dark, "Null Link Colour");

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

/// The names each Appearance select lists, light first.
fn listed_themes(view: &Entity<AppView>, visual: &mut VisualTestContext) -> [Vec<String>; 2] {
    open_settings_at(visual, Section::Appearance);
    settings_modal(view, visual).read_with(visual, |settings, _| {
        [Mode::Light, Mode::Dark].map(|mode| settings.theme_names(mode).to_vec())
    })
}

/// Asserts that, beside a valid light theme called Readable, the theme files `broken` are each
/// counted in the one "could not be loaded" toast and left out of the Appearance selects.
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
    assert_eq!(
        listed_themes(&view, &mut visual),
        [vec!["Light", "Readable"], vec!["Dark"]]
    );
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
    let Opened {
        view,
        mut visual,
        shown,
        ..
    } = open_with_theme_files(
        cx,
        Config::default(),
        &[
            ("annotated.json", theme_file(annotated)),
            ("night.json", theme_file(night)),
        ],
    );

    assert_eq!(toasts(&shown), Vec::<String>::new());
    assert_eq!(toast_count(&mut visual), 0);
    assert_eq!(
        listed_themes(&view, &mut visual),
        [vec!["Light", "Annotated"], vec!["Dark", "Night"]]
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
                "colors": { "adamantine.speaker.1": "#123456" }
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
                    "colors": { "adamantine.speaker.1": "#123456" }
                })),
            ),
        ],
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
    assert_eq!(
        listed_themes(&view, &mut visual),
        [vec!["Light", "Forms"], vec!["Dark"]]
    );
}

/// The theme the window shows.
fn shown_theme(visual: &mut VisualTestContext) -> String {
    visual.update(|_, cx| Theme::global(cx).theme_name().to_string())
}

#[gpui::test]
async fn a_missing_light_theme_falls_back_to_light_under_system_with_a_sticky_toast(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.light_theme = "Paper".to_owned();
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
        [r#"The theme "Paper" could not be loaded, so Light is shown"#]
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

#[gpui::test]
async fn an_invalid_dark_theme_falls_back_to_dark_and_both_toasts_stay(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut config = dark_mode();
    config.appearance.dark_theme = "night".to_owned();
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

    assert_eq!(shown_theme(&mut visual), "Dark");
    assert_eq!(
        toasts(&shown),
        [
            "1 theme could not be loaded",
            r#"The theme "night" could not be loaded, so Dark is shown"#
        ]
    );
    advance_feedback_clock(&visual, Duration::from_secs(6));
    assert_eq!(
        toast_count(&mut visual),
        2,
        "both toasts stay until dismissed"
    );
    assert_eq!(
        config_text(),
        written,
        "a fallback never rewrites the config"
    );
}

#[gpui::test]
async fn switching_to_a_mode_whose_theme_is_missing_raises_the_fallback_toast_and_leaving_withdraws_it(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut config = Config::default();
    config.appearance.theme_mode = ThemeMode::Light;
    config.appearance.dark_theme = "Night".to_owned();
    let Opened {
        view,
        mut visual,
        shown,
        ..
    } = open_with_theme_files(cx, config, &[]);
    assert_eq!(toasts(&shown), Vec::<String>::new());
    let switch_to = |visual: &mut VisualTestContext, mode| {
        visual
            .update(|window, cx| view.update(cx, |view, cx| view.set_theme_mode(mode, window, cx)));
        visual.run_until_parked();
    };

    switch_to(&mut visual, ThemeMode::Dark);
    assert_eq!(shown_theme(&mut visual), "Dark");
    assert_eq!(
        toasts(&shown),
        [r#"The theme "Night" could not be loaded, so Dark is shown"#]
    );
    assert_eq!(saved_config().appearance.dark_theme, "Night");

    switch_to(&mut visual, ThemeMode::Light);
    advance_feedback_clock(&visual, Duration::from_secs(1));
    assert_eq!(
        toast_count(&mut visual),
        0,
        "a stale fallback toast is withdrawn"
    );
}
