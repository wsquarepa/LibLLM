# Adamantine Chat

A desktop chat app, with a headless CLI beside it, for the llama.cpp completions API. A conversation is a tree of messages held in encrypted local storage; characters, personas, world books, and presets shape the prompt sent to the model.

## Language

### Conversation

**Session**:
One saved conversation: its message tree, the character it is with, and its chat settings.
_Avoid_: chat, thread

**Message tree**:
The branching structure of a session's messages. Every message has one parent and may have several children.
_Avoid_: history, log

**Branch**:
One sibling among a message's children. Retrying or editing a message creates a new branch instead of replacing it.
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
A session in which several characters take turns replying.

### Prompt shaping

**Character card**:
An imported character definition (name, description, scenario, greetings) that the model speaks as. Its description is the model-facing definition; its human-facing summary, shown in the app, is its About text.
_Avoid_: bot, agent

**Persona**:
The user's own identity as presented to the model.
_Avoid_: user profile

**System prompt**:
Standing instructions placed at the top of every turn prompt.

**World book**:
A set of entries injected into the turn prompt when their keywords appear in recent messages.
_Avoid_: lorebook

**Author's note**:
A short instruction injected at a fixed depth in the turn prompt.

**Preset**:
A named bundle of settings, identified by a UUID and stored in the database. Instruct presets define the chat template, context presets define prompt assembly, and reasoning presets define how model thinking is handled. Each kind has a default that cannot be deleted.

**Sampling preset**:
The preset kind holding sampling parameters. Unlike the other kinds, every session links to one; the built-in Default cannot be deleted.

**Regex rule**:
A pattern-and-replacement applied to message text on display or before sending.

### Files

**File reference**:
A file attached to a message by path.

**File summary**:
A model-generated condensation of a referenced file, produced in the background and substituted into the turn prompt in place of the raw file.

### Storage and safety

**Data directory**:
The per-user location holding the database, config, presets, and backups.

**Passkey**:
The secret from which the key set is derived.
_Avoid_: password, passphrase

**Key set**:
The database key and the backup key derived from the passkey and salt. Unlocking yields a key set; the passkey itself is discarded.

**Askpass program**:
An executable named by `ADAMANTINE_ASKPASS` that prints the passkey, used instead of a prompt.

**Remembered device**:
An opt-in entry in the OS credential store holding a key set, bound to one data directory and salt.
_Avoid_: saved password

**Writer lock**:
The exclusive lock a process holds on a data directory while it may write to it. The desktop app holds it for its lifetime.

**Snapshot**:
A point-in-time backup of the database taken before a risky operation.

**Migration**:
A numbered schema upgrade step applied once when the database is opened.

**Override**:
A setting forced from the command line or environment; Settings shows it read-only.
_Avoid_: flag

### Interface

**Sidebar**:
The pane listing sessions, with the search field and the Library and New chat buttons.

**Library**:
The modal holding every authored object: characters, personas, world books, system prompts, presets, regex rules, macros, and themes.

**Settings**:
The modal holding configuration values only. A setting that picks an authored object links into the Library to edit it.
_Avoid_: preferences

**Chip**:
A per-session switch in the composer footer (character or cast, persona, sampling preset, world books, prompt) that opens a menu.

**Command drawer**:
The list of slash commands docked above the composer, filtered by the command name being typed in the composer. Typing `/` at the start of the composer opens it; Ctrl/Cmd+K focuses the composer and types that `/` when the composer is empty.
_Avoid_: command palette

**Docked banner**:
A message about the open session shown directly above the composer, with actions.

**Unsaved-changes guard**:
The dialog shown when leaving an editor with unsaved changes, offering Save, Discard, or Cancel.
