//! Application keybindings, registered once by startup alongside the component toolkit's bindings.

use gpui::{App, KeyBinding, actions};
use gpui_component::input::Escape;

use crate::app_view::{
    OPEN_PALETTE_KEYS, OPEN_SETTINGS_KEYS, OpenPalette, OpenSettings, TOGGLE_INSPECTOR_KEYS,
    TOGGLE_SIDEBAR_KEYS, ToggleInspector, ToggleSidebar,
};
use crate::settings_view::CloseSettings;

actions!(
    adamantine_keyboard,
    [
        FocusSidebar,
        FocusMessages,
        FocusComposer,
        FocusInspector,
        PreviousItem,
        NextItem,
        ActivateItem,
        RenameSession,
        DeleteSession
    ]
);

pub(crate) fn bind_keys(cx: &mut App) {
    let pane_keys = if cfg!(target_os = "macos") {
        ["cmd-1", "cmd-2", "cmd-3", "cmd-4"]
    } else {
        ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4"]
    };
    cx.bind_keys([
        KeyBinding::new(pane_keys[0], FocusSidebar, Some("AppView")),
        KeyBinding::new(pane_keys[1], FocusMessages, Some("AppView")),
        KeyBinding::new(pane_keys[2], FocusComposer, Some("AppView")),
        KeyBinding::new(pane_keys[3], FocusInspector, Some("AppView")),
        KeyBinding::new(TOGGLE_SIDEBAR_KEYS, ToggleSidebar, Some("AppView")),
        KeyBinding::new(TOGGLE_INSPECTOR_KEYS, ToggleInspector, Some("AppView")),
        KeyBinding::new(OPEN_SETTINGS_KEYS, OpenSettings, Some("AppView")),
        KeyBinding::new(OPEN_PALETTE_KEYS, OpenPalette, Some("AppView")),
        KeyBinding::new("escape", Escape, Some("AppView")),
        KeyBinding::new("escape", CloseSettings, Some("SettingsView")),
        KeyBinding::new("up", PreviousItem, Some("ChatMessages")),
        KeyBinding::new("down", NextItem, Some("ChatMessages")),
        KeyBinding::new("up", PreviousItem, Some("Sidebar")),
        KeyBinding::new("down", NextItem, Some("Sidebar")),
        KeyBinding::new("enter", ActivateItem, Some("SessionRow")),
        KeyBinding::new("space", ActivateItem, Some("SessionRow")),
        KeyBinding::new("f2", RenameSession, Some("SessionRow")),
        KeyBinding::new("delete", DeleteSession, Some("SessionRow")),
    ]);
}

#[derive(Clone, Copy)]
pub(crate) enum Pane {
    Sidebar,
    Messages,
    Composer,
    Inspector,
}

#[derive(Clone, Copy)]
pub(crate) enum CursorDirection {
    Previous,
    Next,
}

pub(crate) fn cursor_index(
    current: Option<usize>,
    count: usize,
    direction: CursorDirection,
) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (current, direction) {
        (Some(index), CursorDirection::Next) => (index + 1).min(last),
        (Some(index), CursorDirection::Previous) => index.saturating_sub(1),
        (None, CursorDirection::Next) => 0,
        (None, CursorDirection::Previous) => last,
    })
}
