# CLI Reference

This page covers `admc`, the headless CLI. The desktop app (`adamantine`) shares its data directory; see the [Usage Guide](usage.md).

Run `admc --help` for the exact help text for your installed version.

## Top-Level Options

| Option | Description |
|---|---|
| `-V`, `--version` | Print version and exit |
| `-d`, `--data <PATH>` | Data directory, created when there is none at this path |
| `--continue <SESSION_ID>` | Continue a saved session by ID; requires `-m` and `-d` |
| `--passkey <PASSKEY>` | Passkey of the data directory; requires `-d`. The `ADAMANTINE_PASSKEY` environment variable is ignored without `-d`. |
| `--no-encrypt` | Use or create a data directory without encryption; requires `-d` |
| `-m`, `--message <TEXT>` | Send one message and exit; use `-` to read stdin |
| `-r`, `--system-prompt <TEXT>` | Override the system prompt for this run, including a card's system prompt |
| `-p`, `--persona <NAME>` | Persona for a session with or without a character |
| `-c`, `--character <NAME_OR_PATH>` | Character card name or file path; repeat for group chats |
| `--note <TEXT>` | Override the session author's note for this run. Blank text clears it for the run |
| `--note-depth <N>` | Place the author's note near the Nth message from the end; requires `--note` |
| `--note-top` | Pin the author's note near the system prompt; requires `--note` |
| `--api-url <URL>` | API base URL without `/completions`; also supports `ADAMANTINE_API_URL` |
| `-t`, `--template <NAME>` | Instruct preset by its exact, case-sensitive name, such as `Mistral V3-Tekken`, `Llama 3 Instruct`, `ChatML`, `Phi`, `Alpaca`, or `Raw`; an unknown name fails and lists the valid ones |
| `--temperature <N>` | Sampling temperature |
| `--top-k <N>` | Top-K sampling |
| `--top-p <N>` | Top-P sampling |
| `--min-p <N>` | Min-P sampling |
| `--repeat-last-n <N>` | How many of the last tokens the repeat penalty looks at |
| `--repeat-penalty <N>` | Repeat penalty strength |
| `--max-tokens <N>` | Maximum tokens to generate; `-1` means unlimited |
| `--chat-mode <MODE>` | Speaker mode of a group chat, how the next speaker is picked: `action-value` (By talkativeness in the app), `round-robin`, `weighted-random`, or `directed` |
| `--talkativeness <VALUES>` | Per-character weights, such as `alice=0.7,bob=0.3` |
| `--scenario <TEXT>` | Set the session scenario |
| `--speaker <NAME>` | Make this member of a group chat's cast reply, printed as `Name: text`; exits with code 2 outside a group or for a name not in the cast |
| `--tls-skip-verify` | Disable TLS certificate verification |
| `--no-summarize` | Do not condense the conversation for this run, even when condensing is on |
| `--auth-type <TYPE>` | API auth type: `none`, `basic`, `bearer`, `header`, or `query` |
| `--auth-basic-username <NAME>` | Basic auth username |
| `--auth-header-name <NAME>` | Header auth field name |
| `--auth-query-name <NAME>` | Query auth parameter name |
| `--debug <PATH>` | Write a debug log to a specific path |
| `--log-filter <FILTER>` | Set the debug log filter; requires `--debug` |
| `--timings [PATH]` | Write a timings report; defaults to `./timings.log` when no path is given |
| `--cleanup` | Remove Adamantine Chat temporary debug logs and exit |

Secret auth values come from environment variables so they do not appear in shell history or process listings:

```sh
ADAMANTINE_AUTH_BASIC_PASSWORD=secret admc --auth-type basic --auth-basic-username alice -m "hello"
ADAMANTINE_AUTH_BEARER_TOKEN=sk-... admc --auth-type bearer -m "hello"
ADAMANTINE_AUTH_HEADER_VALUE=secret admc --auth-type header --auth-header-name X-Api-Key -m "hello"
ADAMANTINE_AUTH_QUERY_VALUE=secret admc --auth-type query --auth-query-name api_key -m "hello"
```

CLI flags override matching `config.toml` values for that run.

## Passkey From A Program

Set `ADAMANTINE_ASKPASS` to the path of an executable that prints the passkey to stdout, so the passkey never appears in shell history or a process listing:

```sh
ADAMANTINE_ASKPASS=~/bin/adamantine-pass admc -d ./project-data -m "hello"
```

where `adamantine-pass` is a one-line script such as `#!/bin/sh` followed by `op read "op://Personal/Adamantine/passkey"` (1Password) or `pass show adamantine`.

- The program is run with no arguments, with stdin closed, and with the prompt text in `ADAMANTINE_ASKPASS_PROMPT` (`Adamantine Chat passkey`, or `Adamantine Chat archived passkey` when an archived passkey is wanted).
- The passkey is stdout minus one trailing newline (and the carriage return before it); spaces and everything else are kept. The output must be UTF-8.
- A non-zero exit, empty output or output that is not UTF-8 is an error that reports the exit status and the program's stderr, if it wrote any, and `admc` exits non-zero.
- A program that cannot be started has no exit status or stderr. The error names the program and gives the operating system's reason, such as a missing file or denied permission, and `admc` exits non-zero.
- The passkey is looked up in this order: `--passkey` or `ADAMANTINE_PASSKEY`, then the key set of a remembered device (see below), then the askpass program, then a prompt on the terminal. `admc` prompts only when stdin and stderr are both terminals; otherwise it fails and names the missing passkey, so a command that pipes or redirects either one needs one of the earlier sources. With `ADAMANTINE_ASKPASS` set, `admc` never prompts on the terminal; `ADAMANTINE_ARCHIVED_PASSKEY` and `--archived-passkey` likewise outrank askpass for the archived passkey.
- An empty `ADAMANTINE_ASKPASS` counts as unset. The value is a single path; use a wrapper script to pass arguments.

The `adamantine` desktop app reads the same variable. For an encrypted data directory it runs the program before showing the unlock screen and opens straight into the app when the passkey works. If the program fails, prints nothing, or prints a wrong passkey, the unlock screen appears with a note naming the reason.

## Remembered Device

The desktop app can store the derived key set (never the passkey) in the system credential store (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows) when "Remember on this device" is checked on the unlock screen. `admc` reads that entry when no passkey is given and `[unlock] remember_device` is `true` in the directory's `config.toml` (the app sets it; see [Configuration](configuration.md#unlock)), so a directory remembered by the app opens without a prompt. With the setting off, `admc` never touches the credential store. `admc` never writes or removes the entry.

An entry that is missing, no longer matches the directory or its salt, or a credential store that cannot be reached, is reported on stderr as `Warning: Remembered device not used: ...` and the next source is tried. On Linux any program the user runs can read the entry from the keyring. A remembered device that requires OS sign-in runs that check first, and never when stdin is not a terminal; see [Configuration](configuration.md#os-re-authentication).

## One-Off And Persistent Messages

```sh
admc -m "hello"
admc -m - < prompt.txt
admc -d ./data --no-encrypt -m "save this session"
admc -d ./data --no-encrypt --continue <session-id> -m "continue it"
```

Without `--data`, `-m` does not save the session. With a writable session, the user message,
attachments and reply are saved together after a successful completion. The prompt uses the
session's author's note, prompt-send regex rules, context trimming and any applicable World books
from the open database. Prompt-receive regex rules apply to the stored reply. A run without
`--data` reads the regex rules of the default data directory when it can read that database
without asking for a passkey, as it reads the presets; when it cannot, no regex rules apply.

## Subcommands

### `update`

```sh
admc update
admc update stable
admc update preview
admc update feature/branch
admc update -y feature/branch
```

`admc update` opens an interactive picker on a TTY and updates stable in non-interactive shells.

### `recover`

```sh
admc recover
admc recover list
admc recover restore <id>
admc recover restore --yes <id>
admc recover restore --discard-newer-data <id>
admc recover verify
admc recover verify --full
admc recover rebuild-index
```

Use `ADAMANTINE_ARCHIVED_PASSKEY` or `--archived-passkey` when verifying or restoring encrypted backups made under an earlier passkey. `restore` says when that passkey is the wrong one. For a backup whose passkey the index does not know (see `rebuild-index`) it cannot tell a wrong passkey from a damaged file, and says so. If the passkey from that time does not open it, try one you were changing to when a passkey change was interrupted.

`list` and `verify` do not take the writer lock, so they run while the desktop app is open, and they never write the backup index. When the index format is older than this build, they say that the backup index needs maintenance and exit non-zero. A passkey change left unfinished, or one the app is making, is maintenance too for `verify`; `list` shows the points all the same, because `restore` needs an id from it, and warns on stderr that the change is pending. The desktop app does that maintenance when it unlocks the directory, and so do `restore`, `rebuild-index` and the interactive menu. When the index is missing, unreadable or empty while there are backup files, they and `restore` name `rebuild-index` and exit non-zero.

`recover` also works in a directory whose `data.db` is missing, empty or damaged. In an encrypted one, every other command that needs the database then names the `recover` commands to run, except that `db import` writes its copy to a directory whose `data.db` is missing or empty.

`rebuild-index` reconstructs `backups/index.json` from the backup files and warns about each file it cannot use. A backup made under a passkey other than the current one is kept, and the index no longer knows which passkey that was; it records no content hash, so a full check of it relies on its encryption alone, and it restores with `--archived-passkey`. When it finds fewer points than the index lists, or can use none of the files, it asks before it replaces the index; without a terminal to ask on it leaves the index as it was, names that way on and exits non-zero. Either way the old index is copied aside and no backup file is removed.

No encrypted backup opens without the directory's `.salt` file, whatever the passkey. When it is missing, the commands that need a key say so and create no new one, and `rebuild-index` does not offer to replace the index: put the file back from a copy of the data directory.

When the journal of an interrupted passkey change, `backups/.rekey.journal`, is damaged, `restore`, `rebuild-index` and `verify` change nothing and give the steps, and `list` shows the points with the same steps on stderr: keep a copy of `backups/`, move the journal out of it, then run `rebuild-index` with the passkey that opens the database, or with the old or the new one when the database is gone.

A backup made before a table of your content (sampling, instruct, context or reasoning presets) was added to the database holds none of its rows, and the upgrade removed the `[sampling]` section and preset files some of them came from. `restore` refuses such a backup when the live table holds rows a new database would not have, those you made and built-ins you changed, and names each table the backup predates with how many of its rows would be lost. Built-ins left as they came are not counted, so an old backup over a database with nothing of yours in those tables restores without asking. It also refuses an old backup when the live database cannot be read to tell. `--discard-newer-data` restores it anyway; `--discard-presets` still works as its old name for one release. The interactive menu cannot discard data, so it prints the command to run.

A backup made by a newer version of the app is refused before anything is replaced, with or without `--discard-newer-data`, because this version could not open the result. Update first.

Each restore keeps one safety copy of the database it replaced, `pre_restore/pre-restore-<timestamp>.db` in the data directory (with a `-wal` file beside it when the database had one). The previous safety copy is removed only after the new one is written. Backup retention never touches it.

### `edit`

```sh
admc edit character <name>
admc edit worldbook <name>
```

Opens the item as JSON in `$EDITOR`, `vi` when unset, and saves what the editor leaves. `$EDITOR` is a shell command, so it may have arguments, as in `EDITOR="code --wait"`; quote a program whose path has a space.

The JSON is a decrypted copy in a folder of its own in the data directory. On Linux and macOS only you can open that folder; on Windows it has the data directory's permissions. `admc` removes it when the edit ends, also when you stop `admc` or the editor fails. If what you typed cannot be saved, such as JSON with a typo or a name that is taken, nothing stored changes, the copy stays, and the error prints its path. Delete it once you have what you need from it.

### `import`

```sh
admc import card.json
admc import card.png
admc import --type persona persona.txt
admc import --type prompt system.txt
admc import macro.json
admc import card.json lore.json card2.png
```

Supported forced types are `character`, `char`, `worldbook`, `wb`, `book`, `persona`, `prompt`, `system-prompt`, `instruct`, `context`, `reasoning`, `sampling`, and `macro`.

Without `--type`, a `.png` is a character card and a `.json` file is recognised by what it holds: a Macro file by its `"kind": "macro"`, a preset by its own keys, including a SillyTavern master export that holds several (see [presets](configuration.md#importing-preset-files-with-admc-import)), a World book by its `entries`, and a character card by a `spec` that begins with `chara_card`, a `data` object or a field such as `description` or `first_mes`. Such a `spec` makes the file a card whatever else it holds, and a file that names another `spec`, such as `lorebook_v3`, is never read as a card: unless it matches another kind, it fails and the message names that `spec`. A JSON file that matches none of these, such as one with only a `name`, fails with `could not detect the content type` and the `--type` values to choose from. A `.txt` file always needs `--type`. A persona or system prompt is named by its file name without the extension and surrounding spaces, as written. Each item of a file is reported on its own line. What of it was left out, such as `2 disabled entries left out` for a SillyTavern World book, follows on a line of its own. An item whose name is already stored is reported as an error and never overwritten.

### `search`

```sh
admc search "redact pii"
admc search "role:user redact" --limit 50
admc search "\"exact phrase\"" --json
admc search "after:2025-12-01 before:2026-01-15" --full
```

Options:

- `--limit <N>`: maximum result count, default `200`.
- `--json`: emit a JSON array.
- `--full`: print full message content instead of snippets.

### `preset`

```sh
admc preset forget-dismissals
admc preset export --kind instruct ChatML chatml.json
admc preset import --kind instruct chatml.json
```

`export` and `import` write a preset to a JSON file and store one from it, and `list`, `show`,
`rename`, `duplicate`, `delete`, `edit`, `default` and `restore` manage the rest; see
[configuration](configuration.md#managing-presets-with-admc-preset).

`forget-dismissals` forgets every server template suggestion dismissed in the desktop app, so each
is offered again, and prints how many there were. See `server_template_match` in
[configuration](configuration.md#presets).

### `db`

Use `admc db` for direct database inspection and repair.

```sh
admc db sql "SELECT id, name FROM personas;"
admc db sql --write "UPDATE personas SET name = 'Me', name_key = 'me' WHERE name_key = 'user';"
admc db shell
admc db shell --write
admc db dump backup.db
admc db dump --yes backup.db
admc db import edited.db
admc db import --yes edited.db
```

`sql` and `shell` are read-only unless you pass `--write`. Characters and personas are keyed by UUID (`id`); their `name_key` is the trimmed, lowercased `name` that keeps names unique regardless of case, so a manual rename sets both. A deleted character keeps its row with `deleted_at` set. `dump` writes a decrypted SQLite copy. `import` replaces the live database from a plaintext SQLite file and creates a backup first, with your `[backup]` settings.

Read-only database commands and `search` exit with code `1` on a missing database. Run a writing command or open the desktop app to create it first. An older schema exits with code `5`.

Every command that opens the database refuses one written by a newer version of the app, with exit code `1`, leaves it unchanged, and asks you to update. A one-off `-m` without `--data` reads only your presets from it, so it prints this as a warning and goes on with the built-in ones. `db import` and `recover restore` replace such a database instead of opening it, so they still run.

`db shell` supports dot-commands such as `.help`, `.tables`, `.schema`, and `.read`.

Commands that write to the data directory hold an exclusive writer lock at `<data_dir>/.lock` before opening the database and through any automatic backup. These include saved `-m` prompts, `--continue`, `import`, `edit`, `preset forget-dismissals` and the other `preset` commands but `list`, `show` and `export`, `recover restore`, `recover rebuild-index`, `db import`, and `db sql` / `db shell` with `--write`. The interactive recovery menu also takes the lock because it can restore or rebuild.

A second writer exits immediately with code `4` and prints `another process (pid <pid>) is writing to <data_dir>` on stderr (without the pid when the sidecar is missing or unparsable). Read-only database commands, `search`, `recover list`, `recover verify`, and one-off prompts without `--data` do not take the lock. The OS lock file stays empty; the holder publishes its pid atomically in `<data_dir>/.lock.pid`. Both files remain after release; the OS releases the lock when the holder exits.
