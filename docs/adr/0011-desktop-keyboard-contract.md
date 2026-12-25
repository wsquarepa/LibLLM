# Desktop keyboard contract

Replaces, for the desktop app, the role ADR-0004 had for the terminal UI.

Every surface follows one key contract so users never relearn navigation per dialog. Diverging is a review-blocking issue; a surface that cannot conform is recorded under Exceptions here.

| Key | Action |
|-----|--------|
| `Tab` / `Shift+Tab` | Move focus between controls. Modals trap it. |
| Arrow keys | Move only inside composite widgets: lists, grids, radio groups, tabs, rails. |
| `Enter` | Activate the focused control. In a passkey field, submit the passkey. Never confirms a destructive dialog by default: one opens with the focus on Cancel. |
| `Space` | Toggle, or select a row in a multi-select list. |
| `Ctrl/Cmd+S` | Save the open draft. |
| `Esc` | Empty the filter or search field that has the focus, if it holds text. Else close one layer: popup, then dialog, then the unsaved-changes guard, then the modal. Stops generation in the chat. |
| `F2`, `Delete`, `Ctrl/Cmd+N`, `Ctrl/Cmd+D` | Rename (or edit, for the Library kinds whose editor holds the name), delete (confirmed), create, duplicate in the focused list. |
| `Alt+Up` / `Alt+Down` | Reorder the focused row of an ordered list, announcing the new position. |
| `Shift+F10`, Menu key | Open the focused row's or message's context menu. |
| `Ctrl/Cmd+F` | Focus the nearest filter: the open modal's, otherwise the sidebar search. |
| `Ctrl/Cmd+K` | Open the command drawer above the composer. Inactive while a modal is open. |
| `Ctrl/Cmd+1/2/3` | Focus the sidebar, the messages, the composer. |
| `Ctrl/Cmd+Enter` | Next step in a wizard. In the composer, what `Enter` does with "Send with Enter" on. |
| `Ctrl/Cmd+Shift+E` | Expand the focused long-text field to fill the modal body. |
| `Ctrl/Cmd+O` | Attach files to the composer draft. Inactive while a modal is open. |
| `Cmd+Q` (macOS only) | Quit, through the same steps as closing the window. The close button, and Quit chosen with the pointer, still cut a slow backup short when used a second time; `Cmd+Q`, held or pressed again, does not. |

A focused message takes `Left`/`Right` (branch), `R` (retry), `E` (edit), `C` (copy), `F` (fork), and shows its hover actions. Every action is either a slash command or a visible control with a shortcut, and every hover action also appears in a context menu, so nothing is reachable only by mouse. The chat draws only the messages in view, so `Tab` reaches the controls of those alone, while `Up` and `Down` reach every message and bring it into view. A dirty draft is never closed by `Esc` directly: the unsaved-changes guard (Save, Discard, Cancel) asks first. Closing the window asks too: about a draft with the same guard, and with a question of its own about an edit, a reply or a message in the chat that would be lost, and about an author's note or a setting that could not be saved. The composer has the focus whenever a chat comes on screen: after setup, after unlocking and after the New chat wizard. Closing Settings, the Library, or the New chat wizard returns the focus to where it was if the modal was opened by key, or while a text field had the focus. If it was opened by mouse, closing it gives the focus to the composer, because a pressed button takes no focus and typed text would otherwise go nowhere. One of these that takes the place of another gives the focus back where the first one would have. Confirmations and viewers do not follow this rule: they return the focus to where it was. While the work of a confirmation runs in its dialog, it takes no answer, `Esc` included.

The terminal contract's Up/Down field navigation was not carried over, because platform users expect Tab to move focus and arrow keys to stay inside widgets.

## Exceptions

- Session list: `Ctrl/Cmd+D` does nothing, because sessions have no duplicate. Forking from a message is the copy operation.
- World book editor entry list: `Delete` removes the focused entry without confirming. An entry is part of the open draft, so Cancel or the unsaved-changes guard's Discard brings it back, and a confirmation per entry would slow pruning a large book. The X at the end of each row does the same for the pointer. It is not a tab stop, so Tab still passes the list in one stop.
