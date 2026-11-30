# Usage Guide

This guide covers the desktop app (`adamantine`) and the headless CLI (`admc`). Both use the same data directory.

## Keyboard shortcuts

These shortcuts apply to the desktop app. Pane focus shortcuts work after unlocking;
focusing a collapsed sidebar expands it. Focus uses the active theme's ring colour.

| Action | Linux / Windows | macOS |
|---|---|---|
| Focus sidebar | Ctrl+1 | Cmd+1 |
| Focus chat messages | Ctrl+2 | Cmd+2 |
| Focus composer | Ctrl+3 | Cmd+3 |
| Toggle sidebar | Ctrl+B | Cmd+B |
| Open settings | Ctrl+, | Cmd+, |
| Go to the sidebar's search field; in Settings, the Library or the new-chat wizard, to that dialog's search or filter field | Ctrl+F | Cmd+F |
| Go to the next step of the new-chat wizard, or create the chat on the last one | Ctrl+Enter | Cmd+Enter |
| Pick the card at the cursor in the new-chat wizard (a picked character is dropped) | Space / Enter | Space / Enter |
| Open the command drawer (not while a dialog is open) | Ctrl+K | Cmd+K |
| Move between controls | Tab / Shift+Tab | Tab / Shift+Tab |
| Activate a button, picker, toggle or message action | Enter / Space | Enter / Space |
| Move the sidebar selection or focused-message cursor | Up / Down | Up / Down |
| Move the focused message to the previous or next branch | Left / Right | Left / Right |
| Retry (replies only), copy, edit or fork the focused message | R / C / E / F | R / C / E / F |
| Open the focused message's menu | Shift+F10 or Menu | Shift+F10 (Shift+Fn+F10 when required) |
| Open the selected session | Enter / Space | Enter / Space |
| Open the new-chat wizard, from the sidebar | Ctrl+N | Cmd+N |
| Rename the focused session | F2 | F2 (Fn+F2 when required) |
| Ask to delete the focused session | Delete | Forward Delete (Fn+Delete) |
| Open the focused session's menu | Shift+F10 / Menu | Shift+F10 |
| Send a message or save an inline message edit | Enter or Ctrl+Enter | Enter or Cmd+Enter |
| Insert a newline in the composer or message editor | Shift+Enter | Shift+Enter |
| Submit the passkey or save a settings field | Enter | Enter |
| Move through command drawer, picker or slash-command choices | Up / Down | Up / Down |
| Run a drawer command or choose a picker entry | Enter | Enter |
| Complete a slash-command suggestion | Tab / Enter | Tab / Enter |
| Stop a streaming reply | Escape | Escape |
| Close the command drawer or suggestions, cancel an inline edit or rename, or close settings / a dialog / a menu | Escape | Escape |
| Open the selected sampling preset in its editor (in a narrow window, show its details) | Enter | Enter |
| New sampling preset, with the Library on Sampling presets | Ctrl+N | Cmd+N |
| Duplicate the selected sampling preset | Ctrl+D | Cmd+D |
| Rename or ask to delete the selected sampling preset | F2 / Delete | F2 / Forward Delete |
| Open the selected sampling preset's menu | Shift+F10 / Menu | Shift+F10 |
| Save a sampling preset draft | Ctrl+S | Cmd+S |
| Edit, duplicate or create a preset from the Sampling preset chip's menu | F2 / Ctrl+D / Ctrl+N | F2 / Cmd+D / Cmd+N |

With "Send with Enter" switched off in Settings, Shift+Enter sends from the composer and Enter
inserts a newline there, and Shift+Enter takes Enter's part in slash-command suggestions. The
inline message editor keeps the keys above.

In messages, use Up/Down to focus a message, then Tab to reach its Reasoning toggle,
previous/next branch, Retry, Copy, Edit, Fork and Raw controls. Disabled actions are skipped, and
Enter and Space activate the focused control. The controls under a message are visible while the
pointer is over it or the keyboard focus is in it. Right-click, Shift+F10 or the Menu key opens a
menu with the same actions. A reply that is still streaming offers Copy, which takes what has arrived. The
message keys type as usual in the message editor and the raw text field.

Fork creates a new session from the conversation up to and including that message, and opens it.
The new session keeps the original's character, persona, presets and other chat settings, and is
named after the original with "(fork)". The original stays as it is, except that forking while a
reply streams stops that reply, as opening any other session does.

A reply's reasoning is folded under a "Thought for Ns" label, which reads "Thought" while the reply
streams, when no time was recorded and when the reply thought for less than a second. "Show
thinking by default" under Settings, General, sets whether reasoning starts expanded.

Sidebar arrows move focus without opening a session; Enter opens it. The rename, delete and menu
shortcuts apply to session rows, so typing in the rename field keeps its normal keys.

The command drawer lists the slash commands above the composer. Open it with the shortcut above,
or by typing `/` into an empty composer. Type to filter by name, alias or description, then
press Enter or click a command; the draft is left as it is. For example, type `new` and press
Enter to open the new-chat wizard. Escape closes the drawer and returns to the composer, and so
does choosing a command. Window actions are commands too: `/sidebar`, `/composer`, `/config`
(alias `/settings`) and `/library`.

A command name that is pasted into the composer, or typed in front of other text, gets
suggestions there: they fill a partial name first, and Enter on a complete command runs it.
To send a message that starts with a slash, begin it with two (`//`). In an empty composer the
first opens the drawer, and the second, typed while the query is empty, closes it and puts both
into the composer.
Escape closes the command drawer, a suggestion list or an inline editor before stopping a reply.
Text fields also support the platform's usual selection, clipboard and undo shortcuts.

## Sidebar

The sidebar lists the saved sessions, the most recently changed first. A row shows the
character's picture (a monogram where there is none), the session's name, the first line of its
last message as the message list shows it, and how long ago that message was sent: `now`, `5m`,
`2h` or `3d`. A session with no messages shows how long ago it last changed.

The search field filters the rows by name as you type, ignoring case, under a **Chats (N)**
heading that counts the rows shown. It does not search the text of messages. Beside it are the
**Library** and **New chat** buttons. The button next to the **ADMC** wordmark collapses the
sidebar, and the button that takes its place brings it back. The gear at the bottom opens
Settings.

Right-click a row, or press Shift+F10 or the Menu key on it, for **Rename** and **Delete**.
Deleting asks first, with the focus on **Cancel**, so Enter does not delete unless you move to
**Delete session**.

## New Chats

`/new` and the sidebar's **New chat** button open the new-chat wizard, which starts a chat with
one character in three steps. First choose a character from the grid of cards, which has a
search field; beside it are the About text (labelled **Description**) and first message of the
card at the cursor. Group chats cannot be started here yet. Then choose a persona from a grid of
the same kind. The `default_persona` of the config is preselected and marked as the default in
its details, and without one the wizard starts on **No persona**. Last, choose the sampling
preset, which starts on Default. **Create chat** opens the new chat, starting from the
character's greeting. Tab moves from the search field into the grid, where the arrows move
between cards and Space or Enter picks one. Ctrl/Cmd+Enter moves on a step, **Back** returns to
the one before, and Escape or the close button closes the wizard without creating anything.

`/clear` starts an empty chat.

## Sampling Presets

A sampling preset is a named set of sampling parameters. Each chat uses one, chosen with the
Sampling preset chip under the composer or with `/preset`. A change applies from the next
message, and new chats start on the built-in Default unless the wizard is given another. The
chip's menu also has **Edit** and **Duplicate** on each preset and **+ New preset…** below them.
These open the preset's editor in the Library, and Save or Cancel brings you back to the chat.
Duplicating from the chip opens an unsaved copy, which Save creates and Cancel discards, while
**Duplicate** in the Library stores the copy at once.

Manage presets in the Library under **Sampling presets** (`/library`). Names are free text and
no two presets share one. The editor has a slider and a number box for each parameter, and
**Reset to defaults** puts the built-in values back without saving them. Leaving an editor with
changes that are not saved asks whether to save, discard or keep editing, including when you
close the window. Deleting a preset moves the chats that use it to Default, after a
confirmation that says how many there are. Default cannot be deleted.

## One-Off Prompts

Use `-m` for script-friendly prompts:

```sh
admc -m "Summarize this file" < document.txt
echo "Translate to French: hello world" | admc -m -
```

Without `--data`, one-off prompts are ephemeral and are not saved.

## Persistent Scripted Conversations

Use a data directory to save and continue scripted sessions:

```sh
admc -d ./project-data --no-encrypt -m "Explain quantum computing"
admc -d ./project-data --no-encrypt --continue <session-id> -m "Now explain it to a 5-year-old"
```

The first command prints the session ID to stderr.

For an encrypted data directory in scripts, `ADAMANTINE_ASKPASS` can name a program that prints the passkey instead of passing `--passkey`; see [CLI Reference](cli.md#passkey-from-a-program).

## Characters And Personas

Character cards define the assistant character. Personas define the user identity.

Start roleplay mode from the CLI:

```sh
admc -c character_name -p persona_name -m "hello"
```

Both `-c` and `-p` are required together.

Adamantine Chat supports JSON character cards and PNG cards with SillyTavern-compatible metadata.

## Group Chat

Attach two or more character cards to start a group chat:

```sh
admc -c alice -c bob -p me --scenario "Alice and Bob are debating the merits of Rust" -m "Begin the debate"
```

## Author's Note

Keep short steering text attached to the session from the CLI:

```sh
admc --note "Keep replies concise" --note-depth 3 -m "hello"
admc --note "Keep replies concise" --note-top -m "hello"
```

`--note-depth` controls how close to the latest messages the note is placed. `--note-top` pins it near the system prompt.

## Worldbooks

Worldbooks add keyword-triggered context. Imported worldbooks can also be managed through `admc import` and `admc edit worldbook`.

## File Attachments

Use `@<path>` in a message to attach a file snapshot:

```text
Summarize @notes/project-plan.md
```

Adamantine Chat stores the attached snapshot with the message, so retries and branch changes keep using the same file content.

File size limits and summary behavior are configured in `[files]` and `[summarization]`. See [Configuration](configuration.md).

## Search

Use `admc search` from the CLI:

```sh
admc search "redact pii"
admc search "\"exact phrase\"" --json
admc search "after:2025-12-01 before:2026-01-15" --full
```

Query forms:

| Form | Example |
|---|---|
| Terms | `redact pii` |
| Phrase | `"redact pii"` |
| Role filter | `role:user redact` |
| Date before | `before:2026-01-15` |
| Date after | `after:2025-12-01` |
| Session name | `session:feature` |
| Raw FTS5 | `m:redact OR pii` |
