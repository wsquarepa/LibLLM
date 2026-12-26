# Usage Guide

This guide covers the desktop app (`adamantine`) and, at the end, [scripting with `admc`](#scripting-with-admc). Both use the same data directory.

## Keyboard Shortcuts

On macOS, read Cmd for Ctrl and Forward Delete (Fn+Delete) for Delete. The function keys may need Fn there.

| Keys | Action |
|---|---|
| Ctrl+1 / Ctrl+2 / Ctrl+3 | Focus the sidebar, the messages or the composer |
| Ctrl+B | Show or hide the sidebar |
| Ctrl+F | Go to the search field of the sidebar, or of the open dialog |
| Ctrl+, | Open Settings |
| Cmd+Q (macOS only) | Quit |
| Tab / Shift+Tab | Move between controls and the links in messages, scrolling to the one that gets the focus |
| Enter / Space | Activate the focused control or open the selected session |
| Escape | Empty the search or filter field that has the focus; else close the drawer, menu, dialog or inline editor, or stop the streaming reply |
| Up / Down, then Enter | Choose in the command drawer or an open menu |
| Shift+F10 / Menu | Open the menu of the focused session, message or Library item |
| **Composer** | |
| Enter or Ctrl+Enter | Send |
| Shift+Enter | Insert a newline |
| Ctrl+K | Open the command drawer |
| Ctrl+O | Attach files |
| Tab | Fill in the highlighted command or name in a drawer |
| Delete / Backspace | Remove the focused attachment |
| **Sidebar** | |
| Up / Down | Move between sessions without opening one |
| Ctrl+N | Open the start screen |
| F2 / Delete | Rename the session, or ask to delete it |
| **Messages** | |
| Up / Down | Move between messages |
| Left / Right | Previous or next branch |
| R / C / E / F | Retry (replies only), copy, edit or fork |
| **New-session wizard** | |
| Down, in the filter | Go to the cards |
| Space / Enter | Pick the card at the cursor, or drop a picked character |
| Ctrl+Enter | Next step, or create the session on the last one |
| **Library** | |
| Enter | Edit the selected item, as a double-click does (in a narrow window, show its details) |
| Ctrl+N / Ctrl+D | New item, or duplicate the selected one |
| F2 | Edit a character, persona, system prompt, regex rule, macro or theme; rename any other item |
| Delete | Ask to delete the selected item |
| Space | Switch the selected regex rule on or off |
| Alt+Up / Alt+Down | Move the selected regex rule |
| Ctrl+S | Save the open editor |
| Ctrl+Shift+E | Expand or collapse a long text field |

In a chip's menu, Enter picks the highlighted row; in the World books menu it turns the book on or off, as Space does, and the menu stays open. F2 edits the highlighted character, sampling preset, system prompt or World book. Ctrl+D duplicates a sampling preset or system prompt. Ctrl+N creates a sampling preset, a system prompt, a World book or, in the menu that replaces a deleted character, a character.

With "Send with Enter" switched off in Settings › General, Enter inserts a newline in the composer, and Ctrl+Enter or Shift+Enter sends. The editor in a message's row keeps the keys above.

## The Window

The app draws its own bar across the top of the window, with the sidebar toggle and the minimise, maximise or restore, and close controls. Drag the bar to move the window and double-click it to maximise or restore it. A window manager that keeps its own title bar on Linux keeps the controls on that bar.

The sidebar lists the saved sessions, the most recently changed first. A row shows the character's picture (a monogram where there is none), the session's name, the first line of its last message, and how long ago that message was sent or, after a week, on which date. Beside the search field are the **Library** and **New session** buttons, and the gear at the bottom opens Settings. Opening a session, by click or Enter, puts the keyboard in its composer. Right-click a row for **Rename**, **Export as** and **Delete**.

The search field filters the rows by name as you type. From three characters it also lists, under **Messages**, at most 200 hits in the text of every stored message, on every branch, best first. It takes the [query language](#search) of `admc search`. A hit shows who wrote the message, then its text around the first match; a long name and the text on either side are cut short so that the match shows. Enter on a hit opens its session at that message and keeps the query and results.

## New Sessions

Choose **New session** (+) in the sidebar, press Ctrl+N there or run `/clear` to open the start screen. Your previous session keeps its unsent message, and a message you leave on the start screen waits there. On launch, the app reopens the last session or shows the start screen if there are no sessions.

Under **What should we chat about today?**, type a message and send it. This creates a session with the Assistant system prompt and the default persona, if set. The composer moves to the bottom once the session is saved.

For a session with a character, select **Choose a character…** below the composer. A message already typed goes along into the session the wizard creates. The wizard has three steps.

1. Choose a character from the grid of cards; in a wide window the About text and first message of the card at the cursor are beside it. Choosing two to eight starts a [group chat](#group-chats), whose cast is in the order picked.
2. Choose a persona. The default persona is preselected; without one the wizard starts on **No persona**.
3. Choose the sampling preset, which starts on Default. **Create session** opens the new session with the character's greeting.

Escape or the close button closes the wizard without creating anything. While no character is stored, the first step offers **Import a character…** and **Create a character…** instead of the grid.

The character and persona are the session's for good: the prompt is built from the current card at every turn and the messages do not record who spoke, so changing either later would rewrite the conversation. The one exception is a deleted character, which the banner's **Choose a character…** button replaces.

Deleting a persona removes its picture and description for good. Existing sessions keep the name on messages and in `{{user}}` and can still send without the description. A new persona can use the same name, but cannot take its place in those sessions.

### Group chats

For a group, the last step also sets each member's talkativeness, the speaker mode (By talkativeness, Weighted random, Round robin or Directed) and an optional scenario. After each message the members reply one at a time, each under their own name and portrait, until the mode hands the turn back. Stop ends the whole run of replies.

- Type `@` and a name to have that member reply, with or without a message.
- `/next` lets the members keep talking without writing anything. A Directed group picks nobody, so its command list leaves `/next` out.
- When nobody can reply on their own, a **Who speaks next?** banner offers a button per member.
- The group keeps its cast, talkativeness, speaker mode and scenario from creation because its history was written under those settings. Deleting a character removes them from group casts. When one member is more likely to reply than the others, the line under the composer names them.

## Writing Messages

The line under the composer says what Enter does now, such as send, save an open edit, retry the reply or, in a group chat, who likely replies next or that the next speaker is picked at random. When what you typed cannot be sent or run now, the line says why and what to do or wait for, and what you typed stays. Pressing Enter then marks that line, or shows a note over the composer when there is more to say than the line holds.

A message that is not sent belongs to its session, or to the start screen. It waits there, with its files, while you look at another session. It is not stored, so closing the window over one asks first and says where it is. The same question names an edit or a reply that is not saved, and an author's note or a setting that could not be saved. Closing the window a second time does not wait to hear whether a note or a setting was saved. When a restored or replaced database no longer has the open session, its message moves to the start screen. If another message waits there, it is shown in a notification instead, like the messages of other sessions that are gone.

The three chips beside Send open World books, Sampling preset and Prompt, in that order. The World books chip shows how many books apply to the session. Its tooltip also reports how many entries were active in the last turn when there were any. A chip's tooltip has its whole text. In a narrow window every chip shows only its icon.

### Commands

Type `/` into an empty composer, or press Ctrl+K, to list the commands. Type to filter them by name, alias or description, then press Enter or click one to run it. Escape closes the list and puts back what you typed. To send a message that starts with a slash, begin it with two (`//`).

| Command | What it does |
|---|---|
| `/clear`, `/new` | Open the start screen without creating a session |
| `/retry` | Ask for another version of the last reply |
| `/continue`, `/cont` | Go on from where the last reply stops |
| `/macro <name> <args>`, `/m` | Send a [macro](#macros) |
| `/next` | Let a group's cast speak again |

Over a message you are writing, Ctrl+K lists every command but `/macro`. Choosing one runs it and leaves the message as it is.

### Attachments

Attach text files and PDFs with the paperclip, Ctrl+O, a drop on the composer or a paste. Pasting the path of a file offers **Attach** or **Paste as text**. Each file is read straight away into a thumbnail under the draft with its name, size and token count. A file that cannot be attached is refused with the reason, there or, on the start screen, above the headline, until you dismiss it. Many files scroll inside the card. Send waits until every file is read.

The text of each file is stored ahead of the message, so Retry and branches reuse it even after the file changes or is deleted. In the session, a message's files show as chips in its header and under **Attachments** in its menu. Enter or a click on a thumbnail or a chip shows the text exactly as the model receives it.

Each file is counted with the server's tokenizer, so a server with no tokenize endpoint refuses every attachment. The size limits are in [`[files]`](configuration.md#file-attachments).

## Reading And Changing Messages

The controls under a message are visible while the pointer is over it or the keyboard focus is in it: the previous and next branch, **Retry**, **Copy**, **Edit**, **Fork** and **Show stored text**. Its menu holds the same actions, **Copy code** for its code blocks and **Export up to here as**. While a reply is streaming its controls are already there, but only Copy, which takes what has arrived, works before it ends, and its menu holds Copy alone.

- **Retry** asks for another version of a reply, as a new branch.
- **Edit** stores the changed message as a new branch. Your own message opens in the composer, where you can also add and remove its files; what you were writing is set aside until you send or cancel the edit. A reply is edited in its row. The message being edited is marked.
- **Fork** creates a new session from the conversation up to and including that message, with the same character, persona, presets and other settings, and opens it. The original stays as it is, except that forking while a reply streams stops that reply.
- **Export up to here as** writes the conversation up to and including that message as HTML or Markdown to read, or as JSONL in SillyTavern's chat-log shape. **Export as** in a session's menu in the sidebar writes the whole conversation.

A reply's reasoning is folded under a label that says how long it took, such as "Thought for 8s" or "Thought for 2m 5s". "Show thinking by default" in Settings › General sets whether it starts expanded.

When a reply breaks off, because the server reports an error or the connection is lost, what arrived of it is kept, as it is after Stop or when the window closes while the reply streams. The line over the composer says what happened, and **Details** shows the error as it came. When the cause is set in Settings › Connection, such as a wrong address, **Open Settings** beside Retry goes there; in a narrow chat it is a gear. `/continue` goes on from where the reply stops. Retry asks for another version, or continues again when it was a `/continue` that failed.

When your message is the last one and nothing is answering it, for instance after Stop before anything arrived, the line over the composer says so and offers **Retry**. When a reply cannot be saved, the line offers **Save**, and the reply offers only Copy until it is stored.

## Steering A Session

### Sampling presets

A sampling preset is a named set of sampling parameters. The Sampling preset chip chooses the one the session uses, from the next message on. **Edit**, **Duplicate** and **New preset…** in its menu open the preset's editor in the Library, and Save or Cancel brings you back to the session. Duplicate opens an unsaved draft here, but stores the copy at once in the Library.

The editor has a slider and a number box for each parameter, and **Reset to defaults** puts the built-in values back without saving them. Deleting a preset moves the sessions that use it to Default, after a confirmation that says how many there are. Default cannot be deleted.

### System prompts

Every session links one system prompt: the built-in Roleplay when it has a character and the built-in Assistant otherwise. Choose another in the Prompt chip's menu to apply it from the next turn. Each row has an **Edit** button that opens that prompt in the Library and a **Duplicate** button that opens a draft copy. **New prompt…** opens a blank draft. Saving either draft creates a prompt and links it to the session.

A character's own system prompt replaces the linked prompt, or wraps it where it contains `{{original}}`. The menu then says "Overridden by" or "Extended by" that character's card, and a group chat says each speaker's card may override the prompt.

### Author's note

The Prompt chip's menu also holds the session's author's note, a steering instruction the model reads as a system message at a depth you set, counted in messages from the end. It is stored when its field loses focus or the menu closes. Blank text removes it.

**Insert at depth** takes a whole number from 0 to 999, where 0 puts the note at the top. The chip has a dot on its icon while there is a note, and its tooltip says where the note lands.

A card can have a note of its own. With one character the menu shows it read-only with where it lands, and **Edit character…** opens the Library; in a group each speaker's card note is added on their turn. Where the two notes share a position, the session's note comes after the card's.

### World books

A World book adds its entries to the prompt when their keywords appear in recent messages. Attach one to a session in the World books chip's menu, or to every session with **Attach to every session** in the book's details in the Library. Select an entry in **Active in last turn** to open its World book editor at that entry.

### Macros

A macro is a named template sent from the composer. `/macro <name> <args>` fills the template's placeholders from the arguments and sends the result at once as your message, with any attached files. The name is matched ignoring case, and the command drawer lists the macros as you type it.

The arguments are the text after the name and the one whitespace character that follows it:

- `{{}}` is all of it, its spacing kept.
- `{{1}}`, `{{2}}` and so on are single words, split on whitespace with no quoting.
- `{{2..4}}` or `{{2...4}}` is words 2 to 4, and `{{3..}}` or `{{3...}}` is word 3 and every one after it, joined by single spaces.

A word that was not given expands to nothing. `{{char}}` and `{{user}}` are sent as written, and a session with a character shows them as the character's and persona's names. `\{{` writes a literal `{{`. The macro's editor in the Library shows the exact text a template sends for sample arguments.

## Library

The Library, opened from the sidebar, holds your characters, personas, World books, system prompts, presets, regex rules, macros and themes. Create, edit, duplicate, rename and delete them there. World books, macros, themes and instruct, context and reasoning presets can be exported to a file, and characters and personas can have a picture. A picture you choose is scaled down if a side is longer than 2048 pixels; the file you chose is not changed. Names are free text, and no two items of a kind share one.

Cancel returns to where you opened the editor. When you open an editor from a session chip or Settings, Back takes you to the Library list. Leaving an editor with changes that are not saved asks whether to save or discard them, including when you close the window.

In an instruct preset, **System same as user** makes system turns use the Input sequence and suffix. The System fields are disabled while the switch is on, and their values are kept.

Built-in instruct, context and reasoning presets can be edited, except Raw and Off. **Restore built-in** puts an edited one back, and **Restore deleted built-ins** on their lists brings deleted ones back.

Regex rules apply in the order of their list. A rule has the message roles it applies to and where: in the display, in the prompt, in a reply as it is stored, or in an export. Its editor shows what the pattern and replacement make of a sample text.

### Importing files

Drop character cards, World books, personas, system prompts, presets, macros or themes anywhere on the window, or use **Import…** in a Library list, and the Library opens at the **Import view**. A drop on the composer attaches the files instead, and so does a drop elsewhere when no import reads any of them; the window says which of the two a drop would do. Sampling presets and regex rules have no Import… in their lists; drop a sampling preset file on the window.

Each file is imported as what it holds, whichever list it was picked from, by the same rules as [`admc import`](cli.md#import). Character cards may be JSON, or PNG with SillyTavern-compatible metadata. A `.txt` file picked from the Personas or System prompts list takes that list's kind. Any other `.txt`, or a file no kind recognises, offers a choice of the kinds that read it. The view shows one row per item, with its kind, its name and a preview line, also for a SillyTavern master export or a theme file that holds several. A file that cannot be imported shows why on its row and is left out.

A name that is already taken offers **Rename** (the default, which adds " (2)", or "-2" to a macro's name), **Replace** or **Skip**. Replace asks first and says how many sessions use the item. **Import N** stores the rows, each on its own, and shows how each went. When any row replaces an item other than a theme, a backup point is taken first, and if that backup fails nothing is imported. Backups do not cover themes.

### Themes

Choose the theme in Settings › Appearance. The Library's **Themes** list holds the built-in Light and Dark, which are read-only, and every custom theme. **New** starts a theme in the window's current mode, and **Duplicate** copies any theme, Light and Dark included.

The editor has the theme's name, its mode, the base colours, the app's own colours and the other colours the app draws in collapsed groups. An empty field is derived from the base colours, and its resolved value shows as the placeholder. The whole window previews the draft as you edit, and leaving without saving puts the configured theme back. Saving keeps every key the form does not show, such as fonts and keys added by hand. Renaming the theme in use updates the setting, and deleting it resets the setting to Default.

Each custom theme is a [file](configuration.md#custom-themes) in the data directory's `themes/` folder, which **Show in folder** opens. The window reloads a file you edit, add or remove by hand at once. When the file of the theme being edited changes on disk, the editor offers **Reload**, or **Keep editing**, after which Save writes the draft over the file. Importing a file that holds several themes stores each as a file of its own.

## Passkey

On first launch you choose a passkey, or go on without encryption. **There is no passkey recovery.**

**Remember on this device**, on the unlock screen, stores the key set in the system credential store, so the next launch does not ask. Settings › Data & security forgets the device, and can require [OS sign-in](configuration.md#os-re-authentication) before the key is used.

**Change passkey**, there too, takes a backup point first and forgets the remembered device. Use **Cancel** or Escape to leave the form before submitting. A change that was interrupted is finished after you next unlock. When its journal matches neither the current passkey nor the one before it, a notification that stays leads to Data & security, which shows the steps to fix it by hand. Until then Change passkey and everything under [Backups](#backups) except Export database are unavailable, and the hourly and closing backups are skipped.

## Backups

Automatic backups are taken when the window closes, every hour while the app runs, and after an `admc -m` run that saves, each only when the database changed since the newest backup point. **Automatic backups** in Settings › Data & security switches them off.

A backup is always taken before a passkey change, a database replace, `admc db import` and an import that replaces an item. If it fails, nothing is changed. How long points are kept is under [Backups in Configuration](configuration.md#backups).

On macOS, quitting from the Dock or logging out with the app open skips the backup on closing and does not ask about a message that is not sent or a change that is not saved, so quit with Cmd+Q or close the window instead.

Settings › Data & security offers:

- **Back up now**, also with automatic backups off.
- **Backup points**, newest first, each with when it was taken and its age; points taken in the same minute show their seconds. A point that is not like the others says so: Earlier passkey, Not encrypted in an encrypted directory, or Full backup missing for changes whose full backup is gone. Hovering a point shows whether it is stored in full or as the changes since the last full one, its size, and an earlier passkey's fingerprint when the index knows it.
- **Restore…** on a point replaces your data with it, after a confirmation. A point made under an earlier passkey asks for that passkey. The data it replaces is kept as a single safety copy, `pre_restore/pre-restore-<timestamp>.db`, until the next restore. A point older than data you have now (such as presets you made) asks again, naming what would be discarded.
- **Check backups** makes sure every point's file is intact. When a full backup's file is not, it also says how many later points need it and are lost with it. With **Full check** it also rebuilds the database of every point that the current passkey opens or that is not encrypted. **Check with its passkey…** on a point made under an earlier passkey checks it with the passkey you type. See also [backups under an earlier passkey](cli.md#backups-under-an-earlier-passkey).
- **Rebuild index** reconstructs the backup index from the backup files, after copying it to `backups/index.json.<time>.bak`. It asks before it saves an index with fewer points than the old one, or an empty one when it can use none of the files; the files stay. When the directory's `.salt` is missing, it keeps the index and says to put that file back.
- **Export database** saves a **decrypted** SQLite copy of the whole database, after a confirmation when the directory is encrypted.
- **Replace database** loads a copy made by Export database or `admc db dump`, after a confirmation and a backup point of your current data. A copy whose schema version differs from this build's is refused.

Check backups, Rebuild index and Export database show their progress and **Cancel** in their row and keep running when Settings closes. A restore and a database replace cover the window until they finish. Only one of these runs at a time.

## Scripting With `admc`

```sh
admc -m "Summarize this file" < document.txt
echo "Translate to French: hello world" | admc -m -
admc -c character_name -p persona_name -m "hello"
```

Without `--data`, nothing is saved. `-p` works on its own, and `-c` needs it. [CLI Reference](cli.md) lists every flag.

### Persistent scripted conversations

Use a data directory to save and continue a session:

```sh
admc -d ./project-data --no-encrypt -m "Explain quantum computing"
admc -d ./project-data --no-encrypt --continue <session-id> -m "Now explain it to a 5-year-old"
```

The first command prints the session ID to stderr. For an encrypted directory, leave out `--no-encrypt` and give the passkey through one of the [passkey sources](cli.md#passkey-sources).

If the reply breaks off, `admc` prints why and exits with status 1, and neither the message nor what arrived of the reply is saved. In a group chat both are.

When the next message would take a continued session past `[summarization] trigger_percent` of its context, `admc` condenses the older messages into a summary first, as the desktop app does, and says so on stderr. If condensing fails, it prints a warning and sends with the oldest messages left out, and the exit status is still 0. `--no-summarize` skips condensing for one run.

A session keeps the persona and characters it was created with, so `--continue` with `-p` or `-c` is accepted only when it names the session's own, and otherwise exits with status 2. A group also keeps its settings: `--continue` with `--scenario`, `--chat-mode` or `--talkativeness` exits with status 2. A session whose characters were all deleted instead takes `-c` and saves its turn as a new session with them.

### Group chats from the terminal

Repeat `-c` to start a group chat, and use `--speaker` to make one member of an existing group's cast reply:

```sh
admc -d ./project-data --no-encrypt -c alice -c bob -p me --scenario "A debate on the merits of Rust" -m "Begin the debate"
admc -d ./project-data --no-encrypt --continue <session-id> --speaker bob -m "Bob, your rebuttal?"
```

### Files in a message

Use `@<path>` in an `admc` message to attach a file. The desktop app does not read such paths.

```sh
admc -m "Summarize @notes/project-plan.md"
```

The model sees `[project-plan.md]` in place of a token that names one of the message's attachments; any other `@` text, such as `email@example.com` or `\@name`, is sent exactly as typed. Bytes piped to `admc` are attached as a file named `stdin`, ahead of the files the message names. A file that cannot be attached (missing, unreadable, over a size limit, not text or a PDF, or longer than the context on its own) stops the send with a reason naming it, and nothing is stored. With `[files] enabled = false`, piped stdin is not attached and `@<path>` text is sent as typed.

## Search

The sidebar's search field and `admc search` take the same queries:

| Form | Example |
|---|---|
| Terms, each matched as a prefix | `redact pii` |
| Phrase | `"redact pii"` |
| Role filter | `role:user redact` |
| Date before | `before:2026-01-15 redact` |
| Date after | `after:2025-12-01 redact` |
| Session name | `session:feature redact` |
| Raw FTS5 | `m:redact OR pii` |

A filter needs a term or a phrase beside it.

A date such as `before:2026-01-15` means midnight UTC at the start of that day. A date and time with an offset, such as `before:2026-01-15T12:00:00+02:00`, means that instant. `before:` finds messages strictly earlier than its bound and `after:` those at or later.
