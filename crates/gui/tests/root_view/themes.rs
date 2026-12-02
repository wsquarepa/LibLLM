//! Themes reach the window through the theme installer, each built from scratch: the built-in
//! Light and Dark, and the theme files of the data directory's themes folder, picked in
//! Settings › Appearance or named in the config, at launch, on a Settings pick and under System.

use std::fs;

use adamantine_app::theme_store::Mode;
use adamantine_core::config::{Config, ThemeMode};
use adamantine_gui::settings_modal::Section;
use gpui::{Pixels, SharedString, TestAppContext, rgb};
use gpui_component::highlighter::{HighlightTheme, HighlightThemeStyle};
use gpui_component::{
    Theme, ThemeColor, ThemeMode as ToolkitThemeMode, ThemeRegistry, ThemeTokens,
};
use serde_json::json;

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

#[gpui::test]
async fn a_theme_file_that_cannot_be_built_is_not_offered(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let startup = plaintext_startup();
    write_theme(json!({
        "name": "Scalar Highlight",
        "mode": "light",
        "highlight": "bright"
    }));
    write_theme(json!({
        "name": "Numeric Colour",
        "mode": "light",
        "highlight": { "syntax": { "link_text": { "color": 7 } } }
    }));
    write_theme(json!({ "name": "No Mode" }));
    fs::write(
        adamantine_config::data_dir().join("themes/not-json.json"),
        "{ not json",
    )
    .expect("the broken file is written");
    write_theme(json!({ "name": "Readable", "mode": "light" }));
    let (view, mut visual) = open_visual_app_with_config(cx, Config::default(), startup);

    open_settings_at(&mut visual, Section::Appearance);

    let settings = settings_modal(&view, &visual);
    let names = settings.read_with(&visual, |settings, _| {
        [Mode::Light, Mode::Dark].map(|mode| settings.theme_names(mode).to_vec())
    });
    assert_eq!(names, [vec!["Light", "Readable"], vec!["Dark"]]);
}
