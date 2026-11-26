# Usage Guide

The desktop app is coming in 4.0; the CLI remains available.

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
