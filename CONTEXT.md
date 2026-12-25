# Adamantine Chat

A desktop chat app, with a headless CLI beside it, for the llama.cpp completions API. A conversation is a tree of messages held in encrypted local storage; characters, personas, world books, and presets shape the prompt sent to the model.

## Language

### Conversation

**Session**:
One saved conversation: its message tree, the character it is with, and its settings. The one name for it in every text; only "group chat" keeps the other word.
_Avoid_: chat, thread

**Message tree**:
The branching structure of a session's messages. Every message has one parent and may have several children.
_Avoid_: history, log

**Branch**:
One sibling among a message's children. Retrying or editing a message creates a new branch instead of replacing it. Editing a user message so that its attachments change branches above its first file snapshot instead, and that message's branch controls step through both kinds of edit.
_Avoid_: fork, alternative

**Fork**:
A new session copied from the branch path up to one message, with the original's settings and links.

**Branch path**:
The chain of messages from the head back to the root; the part of the tree that is visible and sent to the model.

**Head**:
The message currently at the end of the branch path.

**Turn prompt**:
The complete text assembled for one model request from the branch path, system prompt, character, persona, world book entries, and author's note.

**Group chat**:
A session in which several characters take turns replying. It keeps its cast, talkativeness, speaker mode and scenario from creation because its history was written under those settings.

**Cast**:
The characters attached to a group chat, two to eight, in order. It is chosen at creation. Deleting a character removes them from group casts without relabelling their past replies.
_Avoid_: members list, roster

**Speaker**:
The cast member who wrote a reply, recorded on the message rather than in its text.

**Talkativeness**:
A cast member's share of automatic turns, from 0 (never picked automatically) to 1.

**Speaker mode**:
How a group chat picks the next speaker: action value, which the app calls "By talkativeness", weighted random, round robin, or directed.
_Avoid_: chat mode, turn-order mode

**Action value**:
A cast member's time until its next automatic turn; the lowest goes next in action-value mode.

**Turn chain**:
The run of automatic replies, one speaker at a time, that follows a user message.

**Forced turn**:
A reply from a named cast member, asked for with `@Name`, `admc --speaker` or the "Who speaks next?" banner, that bypasses the speaker mode and starts no turn chain.

### Prompt shaping

**Character card**:
An imported character definition (name, description, scenario, greetings) that the model speaks as. Its description is the model-facing definition; its human-facing summary, shown in the app, is its About text. About never enters the prompt.
_Avoid_: bot, agent

**Authored object**:
Something the user creates or imports in the Library: a character card, persona, system prompt, world book, preset, regex rule, macro or theme. Each is identified by a UUID, except a macro and a theme, which are known by name. The name is free text, unique within its kind regardless of case (a regex rule's need not be unique), and renaming changes nothing else.
_Avoid_: slug (as an identity)

**Deleted character**:
A character card whose content was deleted but whose UUID and name remain, so the sessions and messages that used it still name it. It appears in no list or picker, and a session left with only deleted characters cannot send.

**Alternate greeting**:
An extra opening message on a character card. A new one-character session stores the first message and each alternate greeting as sibling branches of its first reply.

**Persona**:
The user's own identity as presented to the model.
_Avoid_: user profile

**Deleted persona**:
A persona whose UUID and name remain on its sessions. Its picture and description are gone. Its sessions can still send, and `{{user}}` keeps the name.

**System prompt**:
Standing instructions placed at the top of every turn prompt. An authored object in the Library; every session links one, Assistant or Roleplay by default, and edits reach every linked session from its next turn. A character card's own system prompt overrides it, or extends it through `{{original}}`.

**Character definition**:
The character card's model-facing fields (description, personality, scenario, example messages) rendered through the session's context preset at every turn. Never stored in the session.
_Avoid_: character prompt

**World book**:
A set of entries injected into the turn prompt when their keywords appear in recent messages. It applies to a session when the session attaches it or when it is a global world book.
_Avoid_: lorebook

**Entry**:
One item of a world book: its keys, its content, and the depth and order at which it is injected when it activates. Its optional title names it in the app and never reaches the model.
_Avoid_: lore item, world info

**Global world book**:
A world book attached to every session by the "Attach to every session" switch in its Library detail panel, in addition to each session's own attachments. The usage count in the panel measures only direct attachments and is hidden for a global World book with none.
_Avoid_: default world book

**Active entry**:
An entry that activated in the last turn prompt sent for a session. The World books menu lists active entries, and the chip's tooltip gives their count. Active entries are held in memory.

**Author's note**:
A short instruction injected as a system message at a fixed depth in the turn prompt, or above the history at depth 0. A session has its own, and a character card may carry one that is injected in addition.

**Preset**:
A named bundle of settings, identified by a UUID and stored in the database. Instruct presets define the chat template, context presets define prompt assembly, and reasoning presets define how model thinking is handled. Each kind has a default that cannot be deleted. Instruct, context and reasoning presets are global: the Settings default of each kind applies to every session.

**Sampling preset**:
The preset kind holding sampling parameters. Unlike the other kinds, every session links to one; the built-in Default cannot be deleted.

**Built-in preset**:
A preset seeded with a fixed, well-known UUID. It can be edited, and restored to its bundled copy; Raw (instruct) and Off (reasoning) are locked and cannot be changed at all.

**Server template**:
The chat template the server reports for its loaded model. It is compared with every instruct preset, and a better match than the active one is offered in a docked banner.
_Avoid_: model template, Jinja template

**Turn prompt preview**:
The turn prompt a preset editor shows, rendered from its unsaved draft against the current session or a fixed sample conversation, with whitespace made visible.

**Regex rule**:
A pattern-and-replacement in one global ordered list, applied to the message roles it targets at the scopes it lists: display, sent to the model (`PromptSend`), replies before saving (`PromptRecv`, rewriting a reply once as it is stored), and export. Only replies before saving changes stored text.

**Macro**:
A named template with positional placeholders (`{{1}}`, `{{2..}}`, `{{}}`), run from the composer with `/macro <name> <args>`. Its expansion is sent and stored as an ordinary user message.
_Avoid_: snippet, quick reply

**Name placeholder**:
`{{char}}` or `{{user}}` in stored text, replaced with the character's and persona's names each time the text is shown, built into a turn prompt or exported, and only in sessions with a character card. In a group prompt `{{char}}` is the speaker, except in the cast's descriptions, personalities and examples, where it is the member described. Never stored substituted.
_Avoid_: macro, template variable

### Files and condensing

**Attachment**:
A text file or PDF attached to a user message: a thumbnail in the composer before sending, a chip in the message header after. Stored as one file snapshot per file.
_Avoid_: file reference, upload

**File snapshot**:
The system message holding an attachment's extracted text between fixed delimiters, placed directly above its user message and never re-read from disk.
_Avoid_: snapshot (alone)

**File reference**:
An `@<path>` token in `admc` message text, read into a file snapshot at send time. The desktop app has none.

**Summary**:
A message that stands in for the older part of a branch path in every later turn prompt. It is edited in place, never by branching.

**Condensing**:
Replacing the older part of a branch path with a summary when the turn prompt nears the context limit, keeping the last few messages verbatim.
_Avoid_: auto-summarization, compaction

**File summary**:
A model-generated condensation of one attachment, used only inside a condensing request in place of the file's text, and generated only when condensing or the user asks for it.

### Storage and safety

**Data directory**:
The per-user location holding the database, config, custom themes, and backups.

**Passkey**:
The secret from which the key set is derived.
_Avoid_: password, passphrase

**Key set**:
The database key and the backup key derived from the passkey and salt. Unlocking yields a key set, or only its database key in an `admc` command that touches no backup; the passkey itself is discarded.

**Askpass program**:
An executable named by `ADAMANTINE_ASKPASS` that prints the passkey, used instead of a prompt.

**Remembered device**:
An opt-in entry in the OS credential store holding a key set, bound to one data directory and salt.
_Avoid_: saved password

**OS re-authentication**:
An operating-system identity check (polkit, Touch ID or the account password, Windows Hello) that a remembered device can require before its key set is used. A UI gate, not encryption. UI copy calls it "OS sign-in".
_Avoid_: biometric lock, app lock

**Writer lock**:
The exclusive lock a process holds on a data directory while it may write to it. The desktop app holds it for its lifetime.

**Backup point**:
One entry in the backup set: a base holding the whole database, or a diff against the base before it, which the app calls "Full" and "Changes". Taken on close and hourly when the database changed since the newest point, before a risky operation, or on demand.
_Avoid_: snapshot

**Chain**:
A base backup point and the diffs that depend on it; restoring any point replays its chain. No text the user sees says "chain": it names the backup.

**Archived chain**:
A chain whose key was made under an earlier passkey; replaying it needs that passkey. Its points show "Earlier passkey".

**Safety copy**:
The single copy of the live database a restore keeps before replacing it, overwritten by the next restore.

**Verify**:
The check that every backup point's file exists and matches its recorded hash. A full check also replays every chain not archived against its recorded content hash, and reports each archived chain as not replayed. The desktop app labels it "Check backups".

**Rebuild index**:
Reconstructing the backup index from the backup files, after copying the old index aside. A rebuild that finds fewer points than the old index is saved only once confirmed.

**Data operation**:
Work that needs what the data directory holds to stay as it is, or that rewrites it: a backup, a restore, a database replace, a passkey change, Rebuild index, an import commit, Verify, Export database, or a backup index read. The desktop app runs one at a time; scheduled backups skip while one runs.
_Avoid_: job, task

**Row operation**:
A long data operation started from a row of Settings › Data & security, Check backups, Rebuild index or Export database, which shows its progress and Cancel in that row and keeps running when Settings closes.

**Database loan**:
Handing the open database and key set to the worker of a restore or a database replace, which closes the connection, replaces the file and reopens the database before handing it back. The window takes no input meanwhile.

**Export**:
A file rendered from one branch path as Markdown or HTML (human-readable, showing what the chat shows) or JSONL (lossless, in the SillyTavern chat-log shape).
_Avoid_: transcript, save

**Export database**:
A decrypted SQLite copy of the whole database, taken in one read transaction, for backup or inspection. `admc db dump` is its command-line form.
_Avoid_: dump (except as the command name), backup

**Migration**:
A numbered schema upgrade step applied once, when a process that may write opens the database.

**Override**:
A setting forced from the command line or environment; Settings shows it read-only.
_Avoid_: flag

### Interface

**Start screen**:
The chat pane with no session open. The sidebar's New session button, Ctrl+N in the sidebar and `/clear` open it. Sending from the centred composer saves a session with the Assistant system prompt and docks the composer at the bottom. A message left there unsent waits there. Choose a character… opens the wizard.

**Sidebar**:
The pane listing sessions, with the search field and the Library and New session buttons.

**Message search**:
Full-text search over every stored message of every session and branch, from the sidebar's search field or `admc search`, with one query language for both. It is distinct from the sidebar's filter on session names. Choosing a hit moves the session's branch path to the matched message.
_Avoid_: find

**Library**:
The modal holding every authored object: characters, personas, world books, system prompts, presets, regex rules, macros, and themes.

**Import view**:
The Library's review step for imported files: one row per item with its detected kind, name and preview, where name collisions are resolved before anything is stored. The preview describes the item’s contents and the row’s collision choice shows whether the item will be skipped.

**Settings**:
The modal holding configuration values only. A setting that picks an authored object links into the Library to edit it.
_Avoid_: preferences

**Chip**:
One of three per-session controls in the composer footer, in this order: World books, Sampling preset, Prompt. Each opens a menu. The docked banner opens the replacement picker for a deleted character.

**Command drawer**:
The list of slash commands docked above the composer, filtered by the command name being typed in the composer. Typing `/` at the start of the composer opens it; Ctrl/Cmd+K focuses the composer and types that `/` when the composer is empty, or lists every command but `/macro` over a message, which stays as it is.
_Avoid_: command palette

**Mention drawer**:
The list of characters docked above the composer while an `@` and the start of a name are typed: a group's cast, or a one-character chat's character. Choosing a cast member puts a mention chip in the draft, which sends as that member's forced turn; choosing the one character types its name.

**Docked banner**:
A message about the open session shown directly above the composer, with actions.

**Unsaved-changes guard**:
The dialog shown when leaving an editor with unsaved changes, offering Save, Discard, or Cancel.

**Theme**:
A named set of window colours and type settings that declares itself light or dark. The built-ins Light and Dark ship with the app; custom themes are files in the data directory's `themes/` folder, the one authored kind kept outside the database.
_Avoid_: skin, colour scheme

**Derived colour**:
A theme colour the theme leaves unset, which the toolkit computes from the theme's base colours (background, foreground, primary and the rest) or the mode's default.
_Avoid_: inherited colour

**Code block**:
A fenced block of code in a message, shown syntax-highlighted for the language named on its fence, under a header with that language, if the fence names one, and a Copy action that copies exactly the code shown. Inline code spans are not code blocks.
_Avoid_: snippet
