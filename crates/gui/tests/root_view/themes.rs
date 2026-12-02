//! Themes reach the window through the theme installer: the built-in Light and Dark at launch,
//! on a Settings mode pick and under System, each built from scratch.

use adamantine_core::config::{Config, ThemeMode};
use adamantine_gui::theme::{ThemeError, build, install};
use gpui::{Pixels, SharedString, TestAppContext, rgb};
use gpui_component::highlighter::{HighlightTheme, HighlightThemeStyle};
use gpui_component::{
    Theme, ThemeColor, ThemeMode as ToolkitThemeMode, ThemeRegistry, ThemeTokens,
};
use serde_json::{Map, Value, json};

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

fn theme_object(theme: Value) -> Map<String, Value> {
    theme
        .as_object()
        .cloned()
        .expect("the test theme is a JSON object")
}

fn install_theme(cx: &mut TestAppContext, theme: Value) {
    let built = build(&theme_object(theme)).expect("the test theme builds");
    cx.update(|cx| install(&built, cx));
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
    let (window, view) = open_app(cx, Config::default());
    let light = active_look(cx);

    install_theme(
        cx,
        json!({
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
        }),
    );
    assert_eq!(active_look(cx).radius, gpui::px(0.));
    set_theme_mode(cx, window, &view, ThemeMode::Light);

    assert_eq!(active_look(cx), light);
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
async fn a_highlight_block_overrides_only_the_keys_it_names(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view) = open_app(cx, Config::default());

    install_theme(
        cx,
        json!({
            "name": "Brighter Links",
            "mode": "dark",
            "highlight": { "syntax": { "link_text": { "color": "#eeeeee" } } }
        }),
    );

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
    assert_eq!(active_look(cx).highlight, expected);
}

#[gpui::test]
async fn a_null_highlight_block_installs_the_default_highlight(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view) = open_app(cx, Config::default());
    install_theme(
        cx,
        json!({
            "name": "Brighter Keywords",
            "mode": "light",
            "highlight": { "syntax": { "keyword": { "color": "#abcdef" } } }
        }),
    );

    install_theme(
        cx,
        json!({ "name": "Null Highlight", "mode": "light", "highlight": null }),
    );

    assert_eq!(
        active_look(cx).highlight,
        toolkit_default_highlight(ToolkitThemeMode::Light)
    );
}

#[gpui::test]
async fn a_null_highlight_key_keeps_its_default(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let (_window, _view) = open_app(cx, Config::default());

    install_theme(
        cx,
        json!({
            "name": "Null Link Colour",
            "mode": "dark",
            "highlight": { "syntax": { "link_text": { "color": null }, "keyword": null } }
        }),
    );

    assert_eq!(
        active_look(cx).highlight,
        toolkit_default_highlight(ToolkitThemeMode::Dark)
    );
}

#[test]
fn a_highlight_that_is_not_an_object_is_refused() {
    for highlight in [json!("bright"), json!(7), json!([])] {
        let built = build(&theme_object(json!({
            "name": "Scalar Highlight",
            "mode": "light",
            "highlight": highlight
        })));

        assert!(
            matches!(built, Err(ThemeError::NotAnObject { key: "highlight" })),
            "{built:?}"
        );
    }
}

#[test]
fn a_theme_without_a_mode_is_refused() {
    let built = build(&theme_object(json!({ "name": "No Mode" })));

    assert!(matches!(built, Err(ThemeError::MissingMode)), "{built:?}");
}

#[test]
fn a_theme_that_does_not_match_the_toolkit_schema_is_refused() {
    let built = build(&theme_object(json!({
        "name": "Numeric Colour",
        "mode": "light",
        "highlight": { "syntax": { "link_text": { "color": 7 } } }
    })));

    assert!(matches!(built, Err(ThemeError::Schema(_))), "{built:?}");
}
