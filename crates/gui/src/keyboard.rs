//! Application keybindings, registered once by startup alongside the component toolkit's bindings.

use gpui::{App, KeyBinding, KeystrokeEvent, Modifiers, NoAction, Window, actions};
use gpui_component::WindowExt as _;
use gpui_component::input::{AnyInputState, Delete, Escape, Paste};

use crate::app_view::{
    ATTACH_FILES_KEYS, AttachFiles, OPEN_COMMAND_DRAWER_KEYS, OPEN_SETTINGS_KEYS,
    OpenCommandDrawer, OpenSettings, Quit, TOGGLE_SIDEBAR_KEYS, ToggleSidebar,
};
use crate::library::{
    CloseDetail, CursorDown, CursorLeft, CursorRight, CursorUp, DeleteItem, DuplicateItem,
    EditItem, FocusFilter, NewItem, OpenCard, SaveDraft, ShowItemMenu, ToggleItem,
};
use crate::link_reveal;
use crate::new_chat::NextStep;
use crate::settings_modal::{FocusSearch, LeavePasskeyForm};

pub(crate) const APP_CONTEXT: &str = "AppView";
/// The toolkit's own context of a text field.
const TEXT_FIELD_CONTEXT: &str = "Input";
pub(crate) const SETTINGS_CONTEXT: &str = "Settings";
pub(crate) const SETTINGS_RAIL_CONTEXT: &str = "SettingsRail";
pub(crate) const SETTINGS_PASSKEY_CONTEXT: &str = "SettingsPasskeyForm";
pub(crate) const SETTINGS_BACKUPS_CONTEXT: &str = "SettingsBackups";
pub(crate) const MESSAGES_CONTEXT: &str = "ChatMessages";
/// One message that holds the focus, outside its text fields.
pub(crate) const MESSAGE_CONTEXT: &str = "ChatMessage";
pub(crate) const ROW_MENU_CONTEXT: &str = "RowMenu";
/// One thumbnail of a file attached to the composer's draft.
pub(crate) const ATTACHMENT_CONTEXT: &str = "ComposerAttachment";
pub(crate) const SIDEBAR_CONTEXT: &str = "Sidebar";
pub(crate) const SESSION_ROW_CONTEXT: &str = "SessionRow";
/// One row of the sidebar's message search hits.
pub(crate) const MESSAGE_HIT_CONTEXT: &str = "MessageHit";
pub(crate) const LIBRARY_CONTEXT: &str = "Library";
pub(crate) const LIBRARY_RAIL_CONTEXT: &str = "LibraryRail";
pub(crate) const CARD_GRID_CONTEXT: &str = "CardGrid";
pub(crate) const ORDERED_LIST_ROW_CONTEXT: &str = "OrderedListRow";
pub(crate) const LIBRARY_DETAIL_VIEW_CONTEXT: &str = "LibraryDetailView";
pub(crate) const LIBRARY_LIST_CONTEXT: &str = "LibraryList";
pub(crate) const LONG_TEXT_CONTEXT: &str = "LongText";
pub(crate) const LIBRARY_EDITOR_CONTEXT: &str = "LibraryEditor";
pub(crate) const CHIP_CONTEXT: &str = "Chip";
pub(crate) const CONFIRMATION_CONTEXT: &str = "Confirmation";
pub(crate) const CHIP_MENU_CONTEXT: &str = "ChipMenu";
pub(crate) const CHIP_ROW_ACTION_CONTEXT: &str = "ChipRowAction";
pub(crate) const NEW_CHAT_CONTEXT: &str = "NewChat";
/// One radio button that holds the focus.
pub(crate) const RADIO_CONTEXT: &str = "RadioButton";

/// Makes a new object in the focused list: a Library object, a chat, or, from a chip's menu, a
/// sampling preset, a system prompt, a World book or a character.
pub const NEW_ITEM_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-n"
} else {
    "ctrl-n"
};

/// Duplicates the selected Library object, or the highlighted sampling preset or system prompt of
/// a chip's menu.
pub const DUPLICATE_ITEM_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-d"
} else {
    "ctrl-d"
};

/// Saves the draft an editor holds.
pub const SAVE_DRAFT_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-s"
} else {
    "ctrl-s"
};

/// Expands the focused long-text field, or collapses it.
pub const EXPAND_FIELD_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-shift-e"
} else {
    "ctrl-shift-e"
};

/// Takes a wizard to its next step.
pub const NEXT_STEP_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

/// What the app calls the key that sends while "Send with Enter" is off. Shift+Enter sends then too,
/// but this one sends whatever the setting.
pub(crate) const MODIFIER_ENTER_LABEL: &str = if cfg!(target_os = "macos") {
    "Cmd+Enter"
} else {
    "Ctrl+Enter"
};

const FILTER_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-f"
} else {
    "ctrl-f"
};

/// [`FILTER_KEYS`] as the UI names it.
pub(crate) const FILTER_KEYS_LABEL: &str = if cfg!(target_os = "macos") {
    "Cmd+F"
} else {
    "Ctrl+F"
};

/// Sidebar, messages and composer focus shortcuts, in that order.
pub const PANE_FOCUS_KEYS: [&str; 3] = if cfg!(target_os = "macos") {
    ["cmd-1", "cmd-2", "cmd-3"]
} else {
    ["ctrl-1", "ctrl-2", "ctrl-3"]
};

actions!(
    adamantine_keyboard,
    [
        FocusSidebar,
        FocusMessages,
        FocusComposer,
        SearchChats,
        PreviousItem,
        NextItem,
        ActivateItem,
        PickCard,
        MoveRowUp,
        MoveRowDown,
        RenameSession,
        DeleteSession,
        PreviousBranch,
        NextBranch,
        RetryMessage,
        CopyMessage,
        EditMessage,
        ForkMessage,
        OpenContextMenu,
        RemoveChip
    ]
);

pub(crate) fn bind_keys(cx: &mut App) {
    // The new-chat wizard draws the same card grid, whose cards have no menu, no editor and no
    // Delete.
    let library_grid = format!("{LIBRARY_CONTEXT} > {CARD_GRID_CONTEXT}");
    cx.bind_keys([
        KeyBinding::new("f2", EditItem, Some(&library_grid)),
        KeyBinding::new("delete", DeleteItem, Some(&library_grid)),
        KeyBinding::new("shift-f10", ShowItemMenu, Some(&library_grid)),
        KeyBinding::new("menu", ShowItemMenu, Some(&library_grid)),
    ]);
    cx.bind_keys([
        KeyBinding::new(PANE_FOCUS_KEYS[0], FocusSidebar, Some(APP_CONTEXT)),
        KeyBinding::new(PANE_FOCUS_KEYS[1], FocusMessages, Some(APP_CONTEXT)),
        KeyBinding::new(PANE_FOCUS_KEYS[2], FocusComposer, Some(APP_CONTEXT)),
        // The Library, Settings and the wizard bind the same keys to their own filter, deeper.
        KeyBinding::new(FILTER_KEYS, SearchChats, Some(APP_CONTEXT)),
        KeyBinding::new(TOGGLE_SIDEBAR_KEYS, ToggleSidebar, Some(APP_CONTEXT)),
        KeyBinding::new(OPEN_SETTINGS_KEYS, OpenSettings, Some(APP_CONTEXT)),
        KeyBinding::new(
            OPEN_COMMAND_DRAWER_KEYS,
            OpenCommandDrawer,
            Some(APP_CONTEXT),
        ),
        KeyBinding::new(ATTACH_FILES_KEYS, AttachFiles, Some(APP_CONTEXT)),
        KeyBinding::new("escape", Escape, Some(APP_CONTEXT)),
        KeyBinding::new("up", PreviousItem, Some(MESSAGES_CONTEXT)),
        KeyBinding::new("down", NextItem, Some(MESSAGES_CONTEXT)),
        KeyBinding::new("left", PreviousBranch, Some(MESSAGE_CONTEXT)),
        KeyBinding::new("right", NextBranch, Some(MESSAGE_CONTEXT)),
        KeyBinding::new("r", RetryMessage, Some(MESSAGE_CONTEXT)),
        KeyBinding::new("c", CopyMessage, Some(MESSAGE_CONTEXT)),
        KeyBinding::new("e", EditMessage, Some(MESSAGE_CONTEXT)),
        KeyBinding::new("f", ForkMessage, Some(MESSAGE_CONTEXT)),
        KeyBinding::new("delete", RemoveChip, Some(ATTACHMENT_CONTEXT)),
        KeyBinding::new("backspace", RemoveChip, Some(ATTACHMENT_CONTEXT)),
        KeyBinding::new("shift-f10", OpenContextMenu, Some(ROW_MENU_CONTEXT)),
        KeyBinding::new("menu", OpenContextMenu, Some(ROW_MENU_CONTEXT)),
        KeyBinding::new("up", PreviousItem, Some(SIDEBAR_CONTEXT)),
        KeyBinding::new("down", NextItem, Some(SIDEBAR_CONTEXT)),
        KeyBinding::new(NEW_ITEM_KEYS, NewItem, Some(SIDEBAR_CONTEXT)),
        KeyBinding::new("enter", ActivateItem, Some(SESSION_ROW_CONTEXT)),
        KeyBinding::new("space", ActivateItem, Some(SESSION_ROW_CONTEXT)),
        KeyBinding::new("f2", RenameSession, Some(SESSION_ROW_CONTEXT)),
        KeyBinding::new("delete", DeleteSession, Some(SESSION_ROW_CONTEXT)),
        KeyBinding::new("enter", ActivateItem, Some(MESSAGE_HIT_CONTEXT)),
        KeyBinding::new(FILTER_KEYS, FocusFilter, Some(LIBRARY_CONTEXT)),
        // The dialog binds Enter to its own confirmation, which would take the key from the
        // focused button. The Library confirms nothing, so the binding is switched off in it.
        KeyBinding::new("enter", NoAction, Some(LIBRARY_CONTEXT)),
        KeyBinding::new("up", PreviousItem, Some(LIBRARY_RAIL_CONTEXT)),
        KeyBinding::new("down", NextItem, Some(LIBRARY_RAIL_CONTEXT)),
        KeyBinding::new("left", CursorLeft, Some(CARD_GRID_CONTEXT)),
        KeyBinding::new("right", CursorRight, Some(CARD_GRID_CONTEXT)),
        KeyBinding::new("up", CursorUp, Some(CARD_GRID_CONTEXT)),
        KeyBinding::new("down", CursorDown, Some(CARD_GRID_CONTEXT)),
        KeyBinding::new("enter", OpenCard, Some(CARD_GRID_CONTEXT)),
        KeyBinding::new("alt-up", MoveRowUp, Some(ORDERED_LIST_ROW_CONTEXT)),
        KeyBinding::new("alt-down", MoveRowDown, Some(ORDERED_LIST_ROW_CONTEXT)),
        KeyBinding::new("escape", CloseDetail, Some(LIBRARY_DETAIL_VIEW_CONTEXT)),
        KeyBinding::new(FILTER_KEYS, FocusSearch, Some(SETTINGS_CONTEXT)),
        // As in the Library, Enter belongs to the focused control and confirms nothing.
        KeyBinding::new("enter", NoAction, Some(SETTINGS_CONTEXT)),
        KeyBinding::new("escape", LeavePasskeyForm, Some(SETTINGS_PASSKEY_CONTEXT)),
        KeyBinding::new("up", PreviousItem, Some(SETTINGS_RAIL_CONTEXT)),
        KeyBinding::new("down", NextItem, Some(SETTINGS_RAIL_CONTEXT)),
        KeyBinding::new("up", PreviousItem, Some(SETTINGS_BACKUPS_CONTEXT)),
        KeyBinding::new("down", NextItem, Some(SETTINGS_BACKUPS_CONTEXT)),
        KeyBinding::new(NEW_ITEM_KEYS, NewItem, Some(LIBRARY_CONTEXT)),
        KeyBinding::new(DUPLICATE_ITEM_KEYS, DuplicateItem, Some(LIBRARY_CONTEXT)),
        KeyBinding::new("up", PreviousItem, Some(LIBRARY_LIST_CONTEXT)),
        KeyBinding::new("down", NextItem, Some(LIBRARY_LIST_CONTEXT)),
        KeyBinding::new("enter", OpenCard, Some(LIBRARY_LIST_CONTEXT)),
        KeyBinding::new("space", ToggleItem, Some(LIBRARY_LIST_CONTEXT)),
        KeyBinding::new("f2", EditItem, Some(LIBRARY_LIST_CONTEXT)),
        KeyBinding::new("delete", DeleteItem, Some(LIBRARY_LIST_CONTEXT)),
        KeyBinding::new("shift-f10", ShowItemMenu, Some(LIBRARY_LIST_CONTEXT)),
        KeyBinding::new("menu", ShowItemMenu, Some(LIBRARY_LIST_CONTEXT)),
        KeyBinding::new(SAVE_DRAFT_KEYS, SaveDraft, Some(LIBRARY_EDITOR_CONTEXT)),
        KeyBinding::new("escape", Escape, Some(LONG_TEXT_CONTEXT)),
        KeyBinding::new(
            EXPAND_FIELD_KEYS,
            crate::long_text::ExpandLongText,
            Some(LONG_TEXT_CONTEXT),
        ),
        // The World book editor collapses its expanded entry content from anywhere in the editor.
        KeyBinding::new(
            EXPAND_FIELD_KEYS,
            crate::long_text::ExpandLongText,
            Some(LIBRARY_EDITOR_CONTEXT),
        ),
        KeyBinding::new("delete", RemoveChip, Some(CHIP_CONTEXT)),
        KeyBinding::new("backspace", RemoveChip, Some(CHIP_CONTEXT)),
        // As in the Library, the dialog's own Enter would confirm over the focused button.
        KeyBinding::new("enter", NoAction, Some(CONFIRMATION_CONTEXT)),
        KeyBinding::new("up", PreviousItem, Some(CHIP_MENU_CONTEXT)),
        KeyBinding::new("down", NextItem, Some(CHIP_MENU_CONTEXT)),
        KeyBinding::new("enter", ActivateItem, Some(CHIP_MENU_CONTEXT)),
        // The popover's own Escape would leave the focus where it was before the menu opened,
        // which need not be the chip.
        KeyBinding::new("escape", Escape, Some(CHIP_MENU_CONTEXT)),
        KeyBinding::new("f2", EditItem, Some(CHIP_MENU_CONTEXT)),
        KeyBinding::new(DUPLICATE_ITEM_KEYS, DuplicateItem, Some(CHIP_MENU_CONTEXT)),
        KeyBinding::new(NEW_ITEM_KEYS, NewItem, Some(CHIP_MENU_CONTEXT)),
        KeyBinding::new("enter", NoAction, Some(CHIP_ROW_ACTION_CONTEXT)),
        KeyBinding::new("up", PreviousItem, Some(RADIO_CONTEXT)),
        KeyBinding::new("left", PreviousItem, Some(RADIO_CONTEXT)),
        KeyBinding::new("down", NextItem, Some(RADIO_CONTEXT)),
        KeyBinding::new("right", NextItem, Some(RADIO_CONTEXT)),
    ]);
    if cfg!(target_os = "macos") {
        // Only macOS shows the app menu that Quit is in.
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    } else {
        // The toolkit binds this key and then Shift+Insert, and a menu names the one bound last.
        cx.bind_keys([KeyBinding::new("ctrl-v", Paste, Some(TEXT_FIELD_CONTEXT))]);
    }
    bind_new_chat_keys(cx);
    cx.intercept_keystrokes(delete_when_nothing_is_selected)
        .detach();
    cx.intercept_keystrokes(link_reveal::reveal_after_tab)
        .detach();
}

/// Has Shift+Delete delete the next character of a text field in which nothing is selected. The
/// toolkit binds it to Cut off macOS, which would replace the clipboard with nothing. It is not a
/// binding because a key context does not tell whether anything is selected.
fn delete_when_nothing_is_selected(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
    if event.keystroke.key != "delete" || event.keystroke.modifiers != Modifiers::shift() {
        return;
    }
    let selected = match window.focused_input(cx) {
        Some(AnyInputState::Input(field)) => field.read(cx).selected_range(),
        Some(AnyInputState::Textarea(field)) => field.read(cx).selected_range(),
        Some(AnyInputState::Editor(field)) => field.read(cx).selected_range(),
        Some(AnyInputState::Otp(_)) | None => return,
    };
    if selected.is_empty() {
        window.dispatch_action(Box::new(Delete), cx);
        cx.stop_propagation();
    }
}

fn bind_new_chat_keys(cx: &mut App) {
    // A closed select takes Ctrl/Cmd+Enter to open itself, and only a binding at its own depth
    // outranks that one.
    let over_select = format!("{NEW_CHAT_CONTEXT} > Select");
    // The wizard picks apart from the cursor, so Space can pick the card at the cursor.
    let over_grid = format!("{NEW_CHAT_CONTEXT} > {CARD_GRID_CONTEXT}");
    cx.bind_keys([
        // As in the Library, Enter belongs to the focused control and confirms nothing.
        KeyBinding::new("enter", NoAction, Some(NEW_CHAT_CONTEXT)),
        KeyBinding::new(NEXT_STEP_KEYS, NextStep, Some(NEW_CHAT_CONTEXT)),
        KeyBinding::new(NEXT_STEP_KEYS, NextStep, Some(&over_select)),
        KeyBinding::new(FILTER_KEYS, FocusFilter, Some(NEW_CHAT_CONTEXT)),
        KeyBinding::new("space", PickCard, Some(&over_grid)),
    ]);
}

#[derive(Clone, Copy)]
pub(crate) enum Pane {
    Sidebar,
    Messages,
    Composer,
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

/// Where a list's cursor moves to, or `None` when it cannot move because the list is empty or
/// the cursor is already at the edge it moves toward. The sidebar and the message list hand the
/// key on at `None`, so a key that moves nothing reaches whatever is outside them.
pub(crate) fn cursor_step(
    current: Option<usize>,
    count: usize,
    direction: CursorDirection,
) -> Option<usize> {
    cursor_index(current, count, direction).filter(|&index| Some(index) != current)
}

#[cfg(test)]
mod tests {
    use super::{
        CursorDirection::{Next, Previous},
        cursor_index, cursor_step,
    };

    #[test]
    fn cursor_navigation_handles_empty_lists_initial_selection_and_boundaries() {
        let cases = [
            (None, 0, Next, None),
            (None, 0, Previous, None),
            (None, 1, Next, Some(0)),
            (None, 1, Previous, Some(0)),
            (Some(0), 1, Next, Some(0)),
            (Some(0), 1, Previous, Some(0)),
            (None, 3, Next, Some(0)),
            (None, 3, Previous, Some(2)),
            (Some(1), 3, Next, Some(2)),
            (Some(1), 3, Previous, Some(0)),
            (Some(2), 3, Next, Some(2)),
            (Some(0), 3, Previous, Some(0)),
        ];
        for (current, count, direction, expected) in cases {
            assert_eq!(
                cursor_index(current, count, direction),
                expected,
                "current={current:?}, count={count}"
            );
        }
    }

    #[test]
    fn a_step_that_would_stay_put_is_no_step() {
        let cases = [
            (None, 0, Next, None),
            (None, 3, Next, Some(0)),
            (None, 3, Previous, Some(2)),
            (Some(1), 3, Next, Some(2)),
            (Some(2), 3, Next, None),
            (Some(0), 3, Previous, None),
            (Some(0), 1, Next, None),
        ];
        for (current, count, direction, expected) in cases {
            assert_eq!(
                cursor_step(current, count, direction),
                expected,
                "current={current:?}, count={count}"
            );
        }
    }
}
