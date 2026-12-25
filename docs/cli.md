# CLI Reference

This page covers `admc`, the headless CLI. The desktop app (`adamantine`) shares its data directory; see the [Usage Guide](usage.md). Run `admc --help`, or `admc <command> --help`, for the exact help text of your installed version.

## Top-Level Options

These go before a subcommand, as in `admc -d ./data recover list`, and override the matching `config.toml` values for that run.

| Option | Description |
|---|---|
| `-V`, `--version` | Print version and exit |
| `-d`, `--data <PATH>` | Data directory, created when there is none at this path |
| `--passkey <PASSKEY>` | Passkey of the data directory; requires `-d`. `ADAMANTINE_PASSKEY` does the same, and is ignored without `-d` |
| `--no-encrypt` | Use or create a data directory without encryption; requires `-d`. Every command on such a directory needs it |
| `-m`, `--message <TEXT>` | Send one message and exit; use `-` to read stdin |
| `--continue <SESSION_ID>` | Continue a saved session by ID; requires `-m` and `-d` |
| `-r`, `--system-prompt <TEXT>` | Override the system prompt for this run, including a card's system prompt |
| `-p`, `--persona <NAME>` | Persona for a session with or without a character |
| `-c`, `--character <NAME_OR_PATH>` | Character card name or file path; repeat for group chats; requires `-p` |
| `--scenario <TEXT>` | Scenario of a new session; a group's is set only when it is created |
| `--note <TEXT>` | Override the session author's note for this run. Blank text clears it for the run |
| `--note-depth <N>` | Place the author's note near the Nth message from the end; requires `--note` |
| `--note-top` | Put the author's note just below the system prompt, as `--note-depth 0` does; requires `--note` |
| `--chat-mode <MODE>` | Speaker mode of a new group chat, how the next speaker is picked: `action-value` (the default, By talkativeness in the app), `round-robin`, `weighted-random`, or `directed` |
| `--talkativeness <VALUES>` | Per-character weights of a new group chat, such as `alice=0.7,bob=0.3` |
| `--speaker <NAME>` | Make this member of a group chat's cast reply, printed as `Name: text`; exits with code 2 outside a group or for a name not in the cast |
| `--no-summarize` | Do not condense the session for this run, even when condensing is on |
| `-t`, `--template <NAME>` | Instruct preset by its exact, case-sensitive name, such as `Mistral V3-Tekken`, `ChatML`, or `Raw`; an unknown name fails and lists the valid ones |
| `--temperature`, `--top-k`, `--top-p`, `--min-p`, `--repeat-last-n`, `--repeat-penalty` `<N>` | Sampling values |
| `--max-tokens <N>` | Maximum tokens to generate; `-1` means unlimited |
| `--api-url <URL>` | API base URL without `/completions`; also `ADAMANTINE_API_URL` |
| `--tls-skip-verify` | Disable TLS certificate verification |
| `--auth-type <TYPE>` | API auth type: `none`, `basic`, `bearer`, `header`, or `query` |
| `--auth-basic-username`, `--auth-header-name`, `--auth-query-name` `<NAME>` | The name each auth type sends its secret with |
| `--debug <PATH>` | Write a debug log to a specific path |
| `--log-filter <FILTER>` | Set the debug log filter; requires `--debug` |
| `--timings [PATH]` | Write a timings report; defaults to `./timings.log` when no path is given |
| `--cleanup` | Remove Adamantine Chat temporary debug logs and exit |

Secret auth values come from environment variables, so they do not appear in shell history or process listings: `ADAMANTINE_AUTH_BASIC_PASSWORD`, `ADAMANTINE_AUTH_BEARER_TOKEN`, `ADAMANTINE_AUTH_HEADER_VALUE` and `ADAMANTINE_AUTH_QUERY_VALUE`.

```sh
ADAMANTINE_AUTH_HEADER_VALUE=secret admc --auth-type header --auth-header-name X-Api-Key -m "hello"
```

## Exit Codes

| Code | Meaning |
|---|---|
| `0` | Success, also when you decline a restore or an update |
| `1` | Any other failure, such as a missing database or one written by a newer version |
| `2` | The request is not valid, or you declined `db dump` or `db import` |
| `3` | `db import` was given a file whose schema does not match |
| `4` | [Another process is writing](#writer-lock) to the data directory |
| `5` | A read-only command found a database an older version wrote; run a writing command or open the desktop app once to upgrade it |

## Passkey Sources

`admc` looks for the passkey of an encrypted directory in this order:

1. `--passkey` or `ADAMANTINE_PASSKEY`.
2. The [remembered device](#remembered-device).
3. The [askpass program](#passkey-from-a-program).
4. A prompt on the terminal, when stdin and stderr are both terminals and no askpass program is set. Otherwise the command fails and names the missing passkey.

A `-m` run never prompts. When the first three give no passkey for an encrypted directory, it answers without saving the session and says so on stderr, or fails with `--continue`.

### Passkey From A Program

Set `ADAMANTINE_ASKPASS` to the path of an executable that prints the passkey to stdout, so the passkey never appears in shell history or a process listing:

```sh
ADAMANTINE_ASKPASS=~/bin/adamantine-pass admc -d ./project-data -m "hello"
```

where `adamantine-pass` is a one-line script such as `#!/bin/sh` followed by `op read "op://Personal/Adamantine/passkey"` (1Password) or `pass show adamantine`.

- The value is a single path; use a wrapper script to pass arguments. An empty value counts as unset.
- The program is run with no arguments, with stdin closed, and with the prompt text in `ADAMANTINE_ASKPASS_PROMPT` (`Adamantine Chat passkey`, or `Adamantine Chat archived passkey` when an archived passkey is wanted). `--archived-passkey` and `ADAMANTINE_ARCHIVED_PASSKEY` outrank it for the archived passkey.
- The passkey is stdout minus one trailing newline (and the carriage return before it); spaces and everything else are kept. The output must be UTF-8.
- A program that cannot be started, a non-zero exit, empty output or output that is not UTF-8 is an error. It names the program and gives the operating system's reason, or the exit status and the program's stderr.

The desktop app reads the same variable and runs the program before it shows the unlock screen. If the program fails or prints a wrong passkey, the unlock screen appears with the reason.

### Remembered Device

The desktop app can store the derived key set (never the passkey) in the system credential store (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows) when "Remember on this device" is checked on the unlock screen. `admc` reads that entry only when `[unlock] remember_device` is `true` in the directory's `config.toml`, which the app sets; it never writes or removes the entry.

When the entry is missing, no longer matches the directory or its salt, or the credential store cannot be reached, `admc` prints `Warning: Remembered device not used: ...` on stderr and tries the next source. A remembered device that requires [OS sign-in](configuration.md#os-re-authentication) runs that check first, and is not used when stdin is not a terminal.

## One-Off And Persistent Messages

```sh
admc -m "hello"
admc -m - < prompt.txt
admc -d ./data --no-encrypt -m "save this session"
admc -d ./data --no-encrypt --continue <session-id> -m "continue it"
```

Without `--data`, `-m` does not save the session. A saved run stores your message and its attachments with the reply once the reply is complete; a group chat stores your message first and keeps what arrived of a reply that fails.

The prompt uses the session's author's note, the regex rules for what is sent to the model, context trimming and any World books that apply. Rules for replies before saving apply to the stored reply. A run without `--data` reads the presets and regex rules of the default data directory when it can open that database without asking for a passkey; when it cannot, it uses the built-in presets and no regex rules.

## Subcommands

### `update`

```sh
admc update
admc update stable
admc update preview
admc update -y nextgen
```

Without a channel, `admc update` opens a picker on a terminal and updates to stable elsewhere. `-y` skips the question asked before a downgrade or a change of channel; without a terminal, either is refused unless you pass it. Another channel may behave differently or expect a different database, and a database one version has upgraded does not open in an older one.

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

Without a subcommand, `recover` opens an interactive menu on a terminal.

`recover` also works when `data.db` is missing, empty or damaged. In an encrypted directory, the other commands that need the database then name the `recover` commands to run. The exception is `db import`, which writes its copy where `data.db` is missing or empty. Its passkey must then open a backup of the directory, if any is encrypted, so that a mistyped one does not lock you out of the new database.

No encrypted backup opens without the directory's `.salt` file, whatever the passkey. When it is missing, the commands that need a key say so and create no new one, and `rebuild-index` does not offer to replace the index: put the file back from a copy of the data directory. When `data.db` is missing or empty too, the desktop app and the commands that open the database refuse the directory in the same way. Backups that are not encrypted still open: `recover list` and `recover restore`, with `--no-encrypt`, bring one back. Without a copy of the file you can start fresh in another, empty data directory, or after moving the `backups` folder out of this one.

`list` and `verify` do not take the writer lock, so they run while the desktop app is open. They never write the backup index, so they cannot do the maintenance it sometimes needs:

- When the index format is older than this build, both say that the backup index needs maintenance and exit non-zero.
- When a passkey change is unfinished or still running, `verify` does the same. `list` shows the points and warns on stderr, because `restore` needs an id from it.

The desktop app does the maintenance when it unlocks the directory. So do `restore`, `rebuild-index` and the interactive menu. When an index of an older format cannot be updated, `restore` and `db import` say to check the passkey and name `rebuild-index`, which leaves out the files that stop the update.

When there are backup files but the index is missing, unreadable or empty, `list`, `verify` and `restore` name `rebuild-index` and exit non-zero. After a rebuild that could use none of the files and that you let replace the index, they treat the directory as one without backups. A warning on stderr then says when another rebuild can help: with another passkey, or after you put a good copy of a file back.

#### Backups Under An Earlier Passkey

`list` gives each backup made under an earlier passkey the status `archived`. Use `--archived-passkey` or `ADAMANTINE_ARCHIVED_PASSKEY` to verify or restore one. `restore` says when that passkey is the wrong one. For a backup whose passkey the index does not know (`archived unknown`) it cannot tell a wrong passkey from a damaged file, and says so. If the passkey from that time does not open it, try one you were changing to when a passkey change was interrupted.

#### What `restore` Refuses And Keeps

A backup made before a table of your content (presets, regex rules or macros) was added to the database holds none of its rows. `restore` refuses such a backup when the live table holds items you made or built-ins you changed, and names each table with how many of its rows would be lost. It also refuses an old backup when the live database cannot be read to tell. `--discard-newer-data` restores it anyway. The interactive menu cannot discard data, so it prints the command to run.

A backup made by a newer version of the app is refused before anything is replaced, with or without `--discard-newer-data`, because this version could not open the result. Update first.

Each restore keeps one safety copy of the database it replaced, `pre_restore/pre-restore-<timestamp>.db` in the data directory (with a `-wal` file beside it when the database had one). The previous safety copy is removed only after the new one is written. Backup retention never touches it.

#### Rebuilding The Index

`rebuild-index` reconstructs `backups/index.json` from the backup files and warns about each file it cannot use. A backup made under a passkey other than the current one is kept, but the index no longer knows which passkey that was, and it records no content hash, so a full check of it relies on its encryption alone. When it finds fewer points than the index lists, or can use none of the files, it asks before it replaces the index; without a terminal to ask on it leaves the index as it was and exits non-zero. Either way the old index is copied aside and no backup file is removed.

When the journal of an interrupted passkey change, `backups/.rekey.journal`, is damaged, `restore`, `rebuild-index` and `verify` change nothing and give the steps, and `list` shows the points with the same steps on stderr: keep a copy of `backups/`, move the journal out of it, then run `rebuild-index` with the passkey that opens the database, or with the old or the new one when the database is gone.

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
admc import --type persona persona.txt
admc import --type prompt system.txt
admc import card.json lore.json card2.png
```

Types for `--type` are `character` (`char`), `worldbook` (`wb`, `book`), `persona`, `prompt` (`system-prompt`), `instruct`, `context`, `reasoning`, `sampling`, and `macro`.

Without `--type`, a `.png` is a character card and a `.json` file is recognised by what it holds:

- a Macro file by its `"kind": "macro"`;
- a preset by its own keys, including a SillyTavern master export that holds several (see [presets](configuration.md#importing-preset-files-with-admc-import));
- a World book by its `entries`;
- a character card by a `spec` that begins with `chara_card`, a `data` object, or a field such as `description` or `first_mes`.

A `chara_card` `spec` makes the file a card whatever else it holds, and a file that names another `spec`, such as `lorebook_v3`, is never read as a card: unless it matches another kind, it fails and the message names that `spec`. A JSON file that matches nothing fails with `could not detect the content type` and the `--type` values to choose from.

Themes are imported only in the [desktop app](usage.md#importing-files).

A `.txt` file always needs `--type`, and names the persona or system prompt by its file name without the extension. Each item of a file is reported on its own line, and what of it was left out, such as `2 disabled entries left out`, on a line of its own. An item whose name is already stored is reported as an error and never overwritten.

### `search`

```sh
admc search "redact pii"
admc search "role:user redact" --limit 50
admc search "\"exact phrase\"" --json
admc search "after:2025-12-01 before:2026-01-15 redact" --full
```

Prints at most `--limit` results (default `200`), as a JSON array with `--json`, and with the whole message instead of a snippet with `--full`. The query syntax is the one of [search in the app](usage.md#search).

### `preset`

```sh
admc preset forget-dismissals
```

`list`, `show`, `export`, `import`, `rename`, `duplicate`, `delete`, `edit`, `default` and `restore` manage the stored presets; see [configuration](configuration.md#managing-presets-with-admc-preset).

`forget-dismissals` forgets every server template suggestion dismissed in the desktop app, so each is offered again, and prints how many there were. See `server_template_match` in [configuration](configuration.md#presets).

### `db`

Direct database inspection and repair.

```sh
admc db sql "SELECT id, name FROM personas WHERE deleted_at IS NULL;"
admc db sql --write "UPDATE personas SET name = 'Me', name_key = 'me' WHERE name_key = 'user' AND deleted_at IS NULL;"
admc db shell
admc db shell --write
admc db dump backup.db
admc db import edited.db
```

`sql` runs one statement, with or without its final `;`. `--format` prints its rows as `table` (the default), `pipe`, `csv` or `json`. Without `--write`, `sql` and `shell` are read-only. With it, `shell` still starts read-only until you type `.write on`.

`shell` has dot-commands; `.help` lists them. In a plaintext directory it keeps your SQL statements in `<data_dir>/.db_shell_history`, except one that starts with a space; `--private` keeps none. In an encrypted directory statements are kept only until you leave the shell. Earlier versions kept them on disk there too: if that file is still there, `shell` says so when it starts. It is **not encrypted**, so delete it if you do not need it.

Characters and personas are keyed by UUID (`id`); their `name_key` is the trimmed, lowercased `name` that keeps names unique regardless of case, so a manual rename sets both. A deleted character or persona keeps its row and name with `deleted_at` set, and its name can be used again, so leave those rows out as above.

`dump` writes a **decrypted** SQLite copy, and `import` replaces the live database from such a file after it takes a backup, with your `[backup]` settings. Both ask before they replace something; `--yes` skips the question.

Every command that opens the database refuses one written by a newer version of the app, leaves it unchanged, and asks you to update. A one-off `-m` without `--data` prints this as a warning and goes on with the built-in presets. `db import` and `recover restore` replace such a database instead of opening it, so they still run.

## Writer Lock

Every command that writes to the data directory holds an exclusive lock on `<data_dir>/.lock`, through any automatic backup. A second writer exits immediately with code `4` and prints `another process (pid <pid>) is writing to <data_dir>` on stderr. The desktop app holds the lock while it has a directory open.

These take no lock, so they run while the app is open: `search`, `db dump`, `db sql` and `db shell` without `--write`, `recover list`, `recover verify`, `preset list`, `preset show`, `preset export`, and one-off prompts without `--data`.
