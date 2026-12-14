# Usage Guide

This guide covers the desktop app (`adamantine`) and the headless CLI (`admc`). Both use the same data directory.

## Keyboard shortcuts

These shortcuts apply to the desktop app. Pane focus shortcuts work after unlocking;
focusing a collapsed sidebar expands it. Focus uses the active theme's ring colour.

| Action | Linux / Windows | macOS |
|---|---|---|
| Focus sidebar | Ctrl+1 | Cmd+1 |
| Focus messages | Ctrl+2 | Cmd+2 |
| Focus composer | Ctrl+3 | Cmd+3 |
| Toggle sidebar | Ctrl+B | Cmd+B |
| Open settings | Ctrl+, | Cmd+, |
| Quit (or close the window) | | Cmd+Q |
| Go to the sidebar's search field; in Settings, the Library or the new-session wizard, to that dialog's search or filter field | Ctrl+F | Cmd+F |
| Go to the next step of the new-session wizard, or create the session on the last one | Ctrl+Enter | Cmd+Enter |
| Pick the card at the cursor in the new-session wizard (a picked character is dropped) | Space / Enter | Space / Enter |
| Open the command drawer (not while a dialog is open) | Ctrl+K | Cmd+K |
| Attach files to the draft (not while a dialog is open) | Ctrl+O | Cmd+O |
| Remove the focused attachment from the draft | Delete / Backspace | Delete / Backspace |
| Move between controls | Tab / Shift+Tab | Tab / Shift+Tab |
| Activate a button, picker, toggle or message action | Enter / Space | Enter / Space |
| Move the sidebar selection or focused-message cursor | Up / Down | Up / Down |
| Move the focused message to the previous or next branch | Left / Right | Left / Right |
| Retry (replies only), copy, edit or fork the focused message | R / C / E / F | R / C / E / F |
| Open the focused message's menu | Shift+F10 or Menu | Shift+F10 (Shift+Fn+F10 when required) |
| Open the selected session | Enter / Space | Enter / Space |
| Open the new-session wizard, from the sidebar | Ctrl+N | Cmd+N |
| Rename the focused session | F2 | F2 (Fn+F2 when required) |
| Ask to delete the focused session | Delete | Forward Delete (Fn+Delete) |
| Open the focused session's menu | Shift+F10 / Menu | Shift+F10 |
| Send a message or save an inline message edit | Enter or Ctrl+Enter | Enter or Cmd+Enter |
| Insert a newline in the composer or message editor | Shift+Enter | Shift+Enter |
| Submit the passkey or save a settings field | Enter | Enter |
| Move through drawer or picker choices | Up / Down | Up / Down |
| Run a drawer command or choose a picker entry | Enter | Enter |
| Complete a command name | Tab | Tab |
| Stop a streaming reply | Escape | Escape |
| Close the drawer, cancel an inline edit or rename, or close settings / a dialog / a menu | Escape | Escape |
| Open the selected sampling preset in its editor (in a narrow window, show its details) | Enter | Enter |
| New sampling preset, with the Library on Sampling presets | Ctrl+N | Cmd+N |
| Duplicate the selected sampling preset | Ctrl+D | Cmd+D |
| Rename or ask to delete the selected sampling preset | F2 / Delete | F2 / Forward Delete |
| Open the selected sampling preset's menu | Shift+F10 / Menu | Shift+F10 |
| Save a sampling preset draft | Ctrl+S | Cmd+S |
| Edit, duplicate or create a preset from the Sampling preset chip's menu | F2 / Ctrl+D / Ctrl+N | F2 / Cmd+D / Cmd+N |

With "Send with Enter" switched off in Settings, Enter inserts a newline in the composer, and
Ctrl+Enter (Cmd+Enter on macOS) or Shift+Enter sends. They also take Enter's part in the drawer. The
inline message editor keeps the keys above.

The line under the composer says what Enter does now, such as send, retry the reply or, in a group
chat, who likely replies next. When what you typed cannot be sent or run now, the line says why and
what to do or wait for. Send is then disabled for the same reason, and pressing Enter shows it over
the composer. What you typed stays.

The chips in the composer's footer show the session's character, persona, sampling preset, World
books and system prompt. World books show how many apply and, after a dot, how many entries were
active in the last turn. A chip's tooltip has its whole text. In a narrow window every chip shows
only its icon.

In messages, use Up/Down to focus a message, then Tab to reach its thought toggle,
previous/next branch, Retry, Copy, Edit, Fork and Raw controls. Disabled actions are skipped, and
Enter and Space activate the focused control. The controls under a message are visible while the
pointer is over it or the keyboard focus is in it. Right-click, Shift+F10 or the Menu key opens a
menu with the same actions. A reply that is still streaming offers Copy, which takes what has
arrived. The message keys type as usual in the message editor and the raw text field.

Fork creates a new session from the conversation up to and including that message, and opens it.
The new session keeps the original's character, persona, presets and other settings, and is
named after the original with "(fork)". The original stays as it is, except that forking while a
reply streams stops that reply, as opening any other session does.

A reply's reasoning is folded under a "Thought for Ns" label, which reads "Thought" while the reply
streams, when no time was recorded and when the reply thought for less than a second. "Show
thinking by default" under Settings, General, sets whether reasoning starts expanded.

Sidebar arrows move focus without opening a session; Enter opens it. The rename, delete and menu
shortcuts apply to session rows, so typing in the rename field keeps its normal keys.

The command drawer lists the slash commands above the composer. Open it with the shortcut above,
or by typing `/` into an empty composer. Type to filter by name, alias or description, then press
Enter or click a command to run it. For example, type `/clear` and press Enter to start an empty
session. `/macro` needs a name, so Enter fills it in and lists your macros. Tab fills the
highlighted name in without running it. Escape closes the drawer and puts back what you typed
before it filled anything in. The commands are `/clear`, `/retry`, `/continue` (alias `/cont`),
`/macro` (alias `/m`) and, in a group chat, `/next`, which lets the cast speak again.

Over a message you are writing, the shortcut lists every command but `/macro`. Choose one with
Up/Down and press Enter or Tab, or click it: it runs, and the message stays as it is. What you type
goes on to the message and closes the list.

To send a message that starts with a slash, begin it with two (`//`).
Escape closes the drawer or an inline editor before stopping a reply.
Text fields also support the platform's usual selection, clipboard and undo shortcuts.

When a reply breaks off, because the server reports an error or the connection is lost, what
arrived of it is kept as a reply, as it is after Stop or when the window closes while the reply
streams, and the line over the composer says what happened. `/continue` goes on from where it
stops. Retry asks for another version of that reply, or continues again when it was a
`/continue` that failed. Details shows the error as it came.

The paperclip at the start of the composer's footer and Ctrl/Cmd+O open the file
dialog, where several text files or PDFs can be chosen. Each file is read straight away into a
thumbnail under the draft, which shows its name, the size of its text and its token count; the
token count under the composer includes them. A file that cannot be attached is refused there,
with the reason, and the draft is left as it is. Send waits until every file is read. Sending
stores each file's text ahead of the message, which is stored as typed, so Retry and branches
reuse that text even after the file changes or is deleted. In the session, a message's files show as
chips in its header. Enter or a click on a thumbnail or a chip opens a viewer with the file's name,
size, token count and the text exactly as the model received it, with Copy; Escape closes it and
returns to the thumbnail or chip. A message's context menu lists its files under **Attachments**,
each opening the same viewer. With `[files] enabled = false` in `config.toml`, none of these attach.

## Sidebar

The sidebar lists the saved sessions, the most recently changed first. A row shows the
character's picture (a monogram where there is none), the session's name, the first line of its
last message as the message list shows it, and how long ago that message was sent: `now`, `5m`,
`2h` or `3d`. A session with no messages shows how long ago it last changed.

The search field filters the rows by name as you type, ignoring case, under a **Sessions (N)**
heading that counts the rows shown. From three characters it also searches the text of every
stored message, on every Branch and of every role, and lists the hits under **Messages (N)**, best
first and at most 200, each with its session, its author, its age and a line around the match. The
field takes the query language of `admc search` (see [Search](#search)): words matched as
prefixes, quoted phrases, the `role:`, `before:`, `after:` and `session:` filters, and `m:` for
raw FTS5. Ctrl+F (Cmd+F on macOS) goes to the field from anywhere in the main window. Down moves
into the results, and Enter on a message hit opens its session at that message, with the query
and results kept. Beside the field are the **Library** and **New session** buttons. The gear at
the bottom opens Settings.

The window has no operating system title bar. The app draws its own bar across the top, on
every screen, with the **ADMC** wordmark and, once the data directory is open, the sidebar toggle
(left, after the traffic lights on macOS) and the minimise, maximise or restore, and close
controls (right). The toggle keeps its place whether the sidebar is shown or collapsed. Drag the
bar to move the window and double-click it to maximise or restore it. A window manager that
keeps its own title bar on Linux keeps the controls on that bar and not on the app's. Closing
from the bar does what closing the window does anywhere else.

Right-click a row, or press Shift+F10 or the Menu key on it, for **Rename** and **Delete**.
Deleting asks first, with the focus on **Cancel**, so Enter does not delete unless you move to
**Delete session**.

## New Sessions

The sidebar's **New session** button opens the new-session wizard, which starts a session in
three steps. First choose a character from the grid of cards, which has a search field; beside it
are the About text and first message of the card at the cursor.
Choosing two to eight characters starts a group chat, whose cast is in the order picked. Then
choose a persona from a grid of the same kind. The `default_persona` of the config is preselected and marked as the default in
its details, and without one the wizard starts on **No persona**. Last, choose the sampling
preset, which starts on Default. **Create session** opens the new session, starting from the
character's greeting. Tab moves from the search field into the grid, where the arrows move
between cards and Space or Enter picks one. Ctrl/Cmd+Enter moves on a step, **Back** returns to
the one before, and Escape or the close button closes the wizard without creating anything.

While no character is stored, the first step offers three ways on instead of the grid: **Start
without a character** opens an empty session at once, and **Import a character…** and **Create a
character…** open the Library over the wizard, which lists the new character when the Library
closes.

With no session open, sending a message starts an empty session and sends the message in it.

The character and persona picked here are the session's for good: the prompt is built from the
current card at every turn and the messages do not record who spoke, so changing either later
would rewrite the conversation. The Character and Persona chips under the composer show them
without a menu. The one exception is a deleted character, which the chip's menu or the banner's
**Choose a character** button replaces. A session started without a character stays without
one. Start a new session to use another character or persona.

`/clear` starts an empty session.

### Group chats

For a group, the last step also sets each member's talkativeness, the speaker mode (By
talkativeness, preselected; Weighted random; Round robin; or Directed) and an optional scenario. After
each message the members reply one at a time, each under their own name and portrait, until the
mode hands the turn back. Type `@` and a name to have that member reply, with or without a
message, and `/next` to let the members keep talking without writing anything. Stop ends the
whole run of replies. When nobody can reply on their own, a **Who speaks next?** banner above the
composer offers a button per member. The Character chip becomes **Cast (N)**: its menu marks who
is likely to speak next and who is speaking, and **Edit group…** changes the cast, the sliders,
the mode and the scenario. The persona stays the one chosen when the group was created.

## Sampling Presets

A sampling preset is a named set of sampling parameters. Each session uses one, chosen with the
Sampling preset chip under the composer. A change applies from the next
message, and new sessions start on the built-in Default unless the wizard is given another. The
chip's menu also has **Edit** and **Duplicate** on each preset and **+ New preset…** below them.
These open the preset's editor in the Library, and Save or Cancel brings you back to the session.
Duplicating from the chip opens an unsaved copy, which Save creates and Cancel discards, while
**Duplicate** in the Library stores the copy at once.

Manage presets in the Library, opened from the sidebar, under **Sampling presets**. Names are free text and
no two presets share one. The editor has a slider and a number box for each parameter, and
**Reset to defaults** puts the built-in values back without saving them. Leaving an editor with
changes that are not saved asks whether to save, discard or keep editing, including when you
close the window. Deleting a preset moves the sessions that use it to Default, after a
confirmation that says how many there are. Default cannot be deleted.

## System Prompts

Every session links one system prompt: the built-in Roleplay when it has a character and the
built-in Assistant otherwise. Choose another in the Prompt chip's menu under the composer. The
chip shows the prompt's name, with a dot on its icon when the session has an author's note, and its
tooltip says where the note lands, such as "Roleplay · note at depth 4". A change applies from the next turn. **Edit** opens the linked
prompt in the Library, and **Duplicate** and **New prompt…** open an unsaved draft whose Save
creates the prompt, links it and returns to the session, while Cancel links nothing.
Adding or removing a character moves a session on the built-in to the other type's built-in and
leaves any other prompt linked.

A character's own system prompt replaces the linked prompt, or wraps it where it contains
`{{original}}`. The menu then says "Overridden by" or "Extended by" that character's card, and a
group chat says each speaker's card may override the prompt.

## Author's Note

The same menu holds the session's author's note, a steering instruction the model reads as a
system message that many messages from the end of the conversation. The note is stored when its field
loses focus or the menu closes, with no draft to confirm, and text that is empty or only
whitespace removes the note. **Expand** makes the field fill the menu until Esc or **Collapse**,
and a count under it estimates the note's tokens.

**Insert at depth** takes a whole number from 0 to 999, where 0 puts the note at the top, and
shows an error for anything else. **Pin above history** puts the note at the top whatever the
depth, and disables the depth field while on. Depth and pin are stored as soon as they change. In
a session with one character whose card has its own note, the menu shows that note read-only with
where it lands, and **Edit character…** opens the Library. In a group chat it says each speaker's
card note is added on their turn. Where the two notes share a position, the session's note comes
after the card's.

## Macros

A macro is a named template sent from the composer. `/macro <name> <args>`, or
`/m <name> <args>`, fills the template's placeholders from the arguments and sends the result at
once as your message, with any attached files. The name is matched ignoring case. After `/macro `
or `/m `, the command drawer lists the macros whose names start with what you have typed, and Tab
or Enter fills the name in.

The arguments are the text after the name and the one whitespace character that follows it:

- `{{}}` is all of it, its spacing kept.
- `{{1}}`, `{{2}}` and so on are single words, split on whitespace with no quoting.
- `{{2..4}}` or `{{2...4}}` is words 2 to 4, and `{{3..}}` or `{{3...}}` is word 3 and every one
  after it, joined by single spaces.

A word that was not given expands to nothing. `{{char}}` and `{{user}}` are sent as written, and
a session with a character shows them as the character's and persona's names. `\{{` writes a literal
`{{`. Create, edit and export macros in Library › Macros, whose editor shows the exact text a
template sends for sample arguments.

## Importing

Drop character cards, World books, personas, system prompts, preset files, Macro files or theme
files anywhere on the window outside the composer, and the Library opens at the **Import
view**. A drop on the composer attaches the files instead, and so does a drop anywhere else
when no import reads any of its files, such as a `.csv` dropped on the messages; the window
says which of the two a drop would do. When only some of the files can be imported, the Import
view lists the others with the reason. **Import…** on the Library's Characters, Personas, World
books, System prompts, Macros, Themes, Instruct, Context and Reasoning lists opens the file
dialog. Each file is imported as what it holds, whichever list it was picked from, so a World
book picked in Characters is still a World book, and a SillyTavern master export of presets
works anywhere. Only a file that does not say what it is, such as a `.txt`, takes the kind of
the list: a persona in Personas, a system prompt in System prompts. The Sampling presets list
has no Import…; drop a sampling preset file on the window.

The Import view shows one row per item: its kind, its name and a preview line, such as a card's
greeting count, a World book's entry count and how many of the file's entries are left out
because they are disabled or empty, "Instruct · 2 stop sequences" for a preset, or "Theme ·
Light" or "Theme · Dark". A preset file is recognised by its keys, and a SillyTavern master
export of presets shows one row per preset it holds, its system prompt included. A theme file
holding several themes shows one row per theme, and each is stored as a theme file of its own
in the `themes/` folder. A theme that does not pass the checks of that folder, or an entry of
the file that is not a theme at all, shows why on its row and is left out, while the other
themes of the file still import. Themes are imported only here, never by `admc import`. A PNG
is a character card. A JSON file is recognised by what it holds, so a file that only has a
`name` is not taken for a card. A `.txt` file, or a file no kind recognises ("Not a recognised
file; choose its kind"), offers a choice of the kinds that read its extension. A `.txt` item is
named by its file name as written, without the extension and surrounding spaces. A file that is
missing, is a folder, is too large or does not parse shows why on its row and is left out, and
so does a JSON file whose `spec` names a format no import reads, such as a `lorebook_v3`. A line
that does not fit its row ends in an ellipsis, and **Details** beside it shows it whole.

A name that is already taken, by a stored item or an earlier row, offers **Rename**, which is
the default and adds " (2)", " (3)" and so on (a Macro, whose name cannot hold a space, gets
"-2", "-3" instead), **Replace** or **Skip**. Replace asks first and says how many sessions use
the item. A theme named after the built-in Light or Dark offers only Rename or Skip; replacing
a custom theme keeps its name, so a theme in use shows its new colours at once. Replace is
refused on its row, and nothing is written, when two theme files hold the name. **Import N**
stores the rows, each on its own, and shows how each went, with how many were imported and how
many failed. The button then reads **Done**, which Enter presses, and leaves the view. When any
row replaces an item other than a theme, which backups do not cover, a backup point is taken
first, and if that backup fails nothing is imported and the view says why. Closing the Library
while the import runs leaves it running; a notification says how it ended and its **Details**
reopens the result.

## Themes

Library › Themes (**Themes** under Appearance) lists the built-in Light and
Dark and every custom theme, each with a Light or Dark badge, a strip of its colours and "In use"
when Settings › Appearance picks it. **New** (Ctrl/Cmd+N) starts a theme in the window's current
mode, **Duplicate** (Ctrl/Cmd+D) copies any theme, Light and Dark included, as "<name> (copy)",
and **Edit…** (F2) opens a custom theme's editor. Light and Dark are read-only; they offer only
Duplicate and **Export…**.

The editor has the theme's name, its mode, the base colours (background, foreground, primary and
the like) and every other colour in collapsed groups, with a filter that searches them all. Each
colour takes any colour the toolkit reads, kept exactly as typed; an empty field is derived from
the base colours, and its resolved value shows as the placeholder. The whole window previews the
draft as you edit, and leaving without saving puts the configured theme back. Save (Ctrl/Cmd+S)
keeps every key the form does not show, such as fonts, radii, the shadow, the `highlight` block
and keys added by hand. Renaming the theme in use updates the Appearance setting that names it.
**Delete** asks first, and says when the setting will reset to Default.

Each custom theme is a file in the data directory's `themes/` folder, which **Show in folder**
opens. Edit it by hand and the window reloads it at once; a file added or removed by hand
appears in or vanishes from the Library the same way. When the file of the theme being edited
changes on disk, the editor says so and offers **Reload**, which opens the file as it is now, and
**Keep editing**, after which Save writes the draft over the file. A file that is not a valid
theme shows in the list with the file, key and value at fault, and a notification says how many
themes could not be loaded; a file that holds several themes is marked invalid with a hint to
import it, which splits it into one file per theme. **Export…** writes a theme's file wherever
you choose, and themes are imported through the Import view (see Importing).


## Backups

Settings › Data & security has a **Backups** group, which ends with the **Backup points**, and a
**Retention** group. The app takes a
backup point when the window closes, every hour while the database changed since the last one,
and before a passkey change, a database replace or an import that replaces an item other than a
theme. Those last
three stop if the backup fails. **Automatic backups** under Retention switches the others off;
these three are always taken. On macOS, quitting from the Dock or logging out with the app open
skips the backup on closing, so quit with Cmd+Q or close the window to get one.

- **Back up now** takes a backup point even with automatic backups off.
- **Backup points** lists each point, newest first, with its time and age, whether it is a Full
  backup or holds only the Changes since the last full one, its size, and the passkey that opens
  it: Current passkey, Earlier passkey with that passkey's fingerprint when the index knows it, or
  Not encrypted. Full backup missing marks changes whose full backup is gone.
- **Restore…** on a point replaces your data with it, after a confirmation. A point made under
  an earlier passkey asks for that passkey, which is used for this restore only. The data it
  replaces is kept as a single safety copy, `pre_restore/pre-restore-<timestamp>.db`, until the
  next restore. A point older than data you have now (such as presets you made) asks again,
  naming what would be discarded.
- **Verify** checks that every point's file is intact. With **Full check** it also rebuilds the
  database of every point that the current passkey opens or that is not encrypted; one made under
  an earlier passkey is listed as "not checked in full, which needs the passkey it was made with".
  The key button **Check with its passkey…** on such a point checks it with the passkey you type.
  If the passkey from that time does not open it, try one you were changing to when a passkey
  change was interrupted.
- **Rebuild index** reconstructs the backup index from the backup files, after copying it to
  `backups/index.json.<time>.bak`. A rebuild that finds fewer points than the index lists asks
  before replacing it, and so does one that can use none of the files, naming each with the
  reason. Replacing the index then starts an empty one, so that backups go on; the files stay.
  When files cannot be used because the directory's `.salt` is missing, it asks nothing, keeps
  the index and says to put that file back.
- **Replace database from file…** loads a plaintext copy made by Export database or `admc db
  dump`, after a confirmation and a backup point of your current data. A copy whose schema
  version differs from this build's is refused.

Verify and Rebuild index show their progress and **Cancel** in their row and keep running when
Settings closes, with a spinner beside the gear and a notification when they end. A restore and
a database replace cover the window until they finish. Only one of these runs at a time, so a
second one waits or says what it waits for.

After you unlock, the app opens the backup index once. A passkey change that was interrupted is
finished then. If its journal matches neither the current passkey nor the one before it, a
notification that stays leads to Data & security, where the backup point list shows the steps to fix
it by hand, with the paths: delete the journal, after renaming the index saved before the change
over `backups/index.json` when an older build left one. Then close and reopen Settings. Until then
backups, Change passkey and the actions above are unavailable, and the hourly and closing backups
are skipped.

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

The first command prints the session ID to stderr. If the reply breaks off, `admc` prints why and exits with status 1, and neither the message nor what arrived of the reply is saved. In a [group chat](#group-chat) both are.

When the next message would take a continued session past `[summarization] trigger_percent` of its context, `admc` condenses the older messages into a Summary first, by the same rule as the desktop app. It prints "Condensing conversation…" and the outcome to stderr, and the reply alone goes to stdout. If condensing fails, `admc` prints a warning and sends with the oldest messages left out, and the exit status is still 0. Pass `--no-summarize` to skip condensing for one run. A session keeps the persona and characters it was created with, so `--continue` with `-p` or `-c` is accepted only when it names the session's own, and otherwise exits with status 2 and an error naming both. A session whose characters were all deleted instead takes `-c` and saves its turn as a new session with them, which is never condensed.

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

Make one member of the cast reply to a message in an existing group with `--speaker`:

```sh
admc -d ~/chat --continue <session-uuid> --speaker bob -m "Bob, your rebuttal?"
```

## Author's Note

Keep short steering text attached to the session from the CLI:

```sh
admc --note "Keep replies concise" --note-depth 3 -m "hello"
admc --note "Keep replies concise" --note-top -m "hello"
```

`--note-depth` controls how close to the latest messages the note is placed. `--note-top` pins it near the system prompt.

## World Books

World books add keyword-triggered context. Imported World books can also be managed through `admc import` and `admc edit worldbook`.

## File Attachments

Use `@<path>` in a message to attach a file snapshot:

```text
Summarize @notes/project-plan.md
```

Adamantine Chat stores the attached snapshot with the message, so retries and branch changes keep using the same file content.

Bytes piped to `admc` are attached as a file named `stdin`, ahead of the files the message names. With `[files] enabled = false`, piped stdin is not attached and `@<path>` text is sent as typed.

The model sees `[project-plan.md]` in place of a token that names one of the message's attachments; any other `@` text, such as `email@example.com` or `\@name`, is sent exactly as typed. A file that cannot be attached (missing, unreadable, over a size limit, not text or a PDF, or longer than the context on its own) stops the send with a reason naming it, and nothing is stored. Each file is counted with the server's tokenizer, so a backend with no tokenize endpoint refuses every attachment.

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

A date such as `before:2026-01-15` means midnight UTC at the start of that day. A date and time
with an offset, such as `before:2026-01-15T12:00:00+02:00`, means that instant, whatever the
offset. `before:` finds messages strictly earlier than its bound and `after:` those at or later.
