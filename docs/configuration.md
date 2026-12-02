# Configuration

Configuration lives in `<data_dir>/config.toml`. The default data directory is `~/.local/share/adamantine/`. Versions before 4.0 used `~/.local/share/libllm/`; on first run Adamantine Chat moves that directory to the new name once, and stops with an error naming both paths if both exist. A directory chosen with `--data` is never moved.

Edit the file directly while Adamantine Chat is not running.

## Data Directory

Use `--data` / `-d` to choose a directory:

```sh
admc -d ./project-data -m "hello"
admc -d ./project-data --no-encrypt -m "hello"
```

Useful files and directories:

```text
<data_dir>/
  config.toml
  data.db
  .salt
  backups/
```

`config.toml` stores settings. `data.db` stores conversations and user content. `.salt` is required for encrypted data. `backups/` stores recovery points when backups are enabled.

## Encryption

Use `--passkey` or `ADAMANTINE_PASSKEY` for encrypted saved CLI sessions, or `ADAMANTINE_ASKPASS` to fetch the passkey from a program such as a password-manager CLI; see [CLI Reference](cli.md#passkey-from-a-program).

Use plaintext storage only when you explicitly want it:

```sh
admc -d ./data --no-encrypt -m "hello"
```

Important behavior:

- There is no passkey recovery.
- `--no-encrypt` and `--passkey` require `--data`.
- A data directory must keep the same encryption mode. Adamantine Chat rejects `--no-encrypt` on encrypted data and rejects `--passkey` on plaintext data.

## Example Config

```toml
api_url = "http://localhost:5001/v1"
worldbooks = ["fantasy-lore", "tech-terms"]
tls_skip_verify = false

[auth]
type = "none"

[appearance]
theme_mode = "system"

[summarization]
enabled = true
context_size = 131072
trigger_percent = 90
keep_last = 4

[files]
enabled = true
per_file_bytes = 524288
per_message_bytes = 4194304

[backup]
enabled = true
keep_all_days = 7
keep_daily_days = 30
keep_weekly_days = 90
rebase_threshold_percent = 50
rebase_hard_ceiling = 10
```

## API URL

Set the base URL without `/completions`:

```toml
api_url = "http://localhost:5001/v1"
```

Override it for one run:

```sh
admc --api-url http://localhost:8080/v1 -m "hello"
ADAMANTINE_API_URL=http://localhost:8080/v1 admc -m "hello"
```

## Authentication

Configure API authentication in `[auth]` or with CLI flags plus secret environment variables.

```toml
[auth]
type = "bearer"
token = "sk-..."
```

CLI examples:

```sh
ADAMANTINE_AUTH_BEARER_TOKEN=sk-... admc --auth-type bearer -m "hello"
ADAMANTINE_AUTH_BASIC_PASSWORD=secret admc --auth-type basic --auth-basic-username alice -m "hello"
ADAMANTINE_AUTH_HEADER_VALUE=secret admc --auth-type header --auth-header-name X-Api-Key -m "hello"
ADAMANTINE_AUTH_QUERY_VALUE=secret admc --auth-type query --auth-query-name api_key -m "hello"
```

## Update Check

The desktop app looks for a newer release through the GitHub API. `ADAMANTINE_UPDATE_API_BASE`
points that check at another base URL, which is not sent `GITHUB_TOKEN` or `GH_TOKEN`. It does
not change where `admc update` looks.

## Presets

Instruct, context and reasoning presets live in the database. These `config.toml` settings choose
one of each by its identity, a UUID:

- `instruct_preset`: prompt format for the model. The default is `Mistral V3-Tekken`.
- `template_preset`: context preset for character and persona formatting. The default is `Default`.
- `reasoning_preset`: how the model's thinking is wrapped. The default is `Off`.

A setting that is absent, or that names no stored preset, gives the default of its kind, and `admc`
says so on stderr in the second case. The three defaults cannot be deleted.

Built-in instruct presets are `Mistral V3-Tekken`, `Llama 3 Instruct`, `ChatML`, `Phi`, `Alpaca`
and `Raw`. Built-in reasoning presets include `Off` and `DeepSeek`.

To choose an instruct preset by name for one run, use `admc -t <NAME>`. The name must match
exactly, including case, and an unknown name stops the run with the list of valid ones.

### Upgrading from preset files

Versions before 4.0 kept presets as JSON files in `<data_dir>/presets/`. The upgrade works once:

- Every file in `presets/instruct/`, `presets/template/` and `presets/reasoning/` is imported and
  named after the file. A file named like a built-in preset replaces that built-in's content. The
  exceptions are an instruct file named `Raw` and a reasoning file named `Off`, which earlier
  versions never read: each is imported as a preset of your own, called `Raw (imported)` or
  `Off (imported)`, with a number added if that name is taken.
- Preset names in `config.toml` are rewritten to identities. As in 3.x, a name there matches in
  any case, with an exact match preferred. The 3.x aliases `llama2` and
  `mistral` mean `Mistral V3-Tekken`, and an empty `reasoning_preset` means `Off`. A name that
  matches no preset is left as it is. If the file cannot be rewritten, the next start tries again.
- Imported files are then deleted, along with the preset folders that leaves empty. A file that
  cannot be read or parsed stays where it is. `admc` names it on stderr, and the desktop app names
  it in a notification that stays until dismissed.

A run of `admc` with no saved session reads the presets the same way it reads sampling, described
below. When it cannot read the database, only the built-in presets are available to it.

## Sampling

Sampling presets live in the database. The first upgrade imports any existing `[sampling]`
settings into the built-in Default preset and removes that section from `config.toml`. Every
existing and new session starts out linked to Default.

CLI flags override individual parameters for one run. For a saved session, any parameters you
leave unspecified come from its linked preset.

```sh
admc --temperature 0.5 --top-p 0.9 --max-tokens 512 -m "hello"
```

A run with no saved session, such as the one above, takes the parameters you leave unspecified
from the first of these that applies:

1. The Default preset, when the database can be read without asking for a passkey. This covers a
   plaintext directory, and an encrypted one whose key comes from the remembered device or from
   `ADAMANTINE_ASKPASS`. Reading never creates, upgrades or writes the database.
2. The `[sampling]` section of `config.toml`, while it is still there because it has not been
   imported yet.
3. The built-in values. If the Default preset is in an encrypted database that could not be read,
   one line on stderr says so.

Looking for the preset never stops a run. A problem, such as a database that cannot be read, or an
askpass program that fails or prints a passkey that does not open the database, is reported as a
warning on stderr and the run continues from step 2.

A run given `--data` for an encrypted directory has no saved session when no key is available
without a prompt, so it starts at step 2.

## Summarization

Auto-summarization keeps long sessions usable as they approach the configured context limit.

```toml
[summarization]
enabled = true
context_size = 131072
trigger_percent = 90
keep_last = 4
# api_url = "http://localhost:5001/v1"
# prompt = "Summarize the conversation..."
```

Disable in config:

```toml
[summarization]
enabled = false
```

`admc --no-summarize` turns condensing off for one run.

In the desktop app, Settings › Generation has a **Context** group with these values: Context size, Condense long conversations, Trigger at % of context, Messages kept verbatim, Summary API URL (empty means the main URL) and Conversation summary prompt, which has Expand and Reset to default. They save as soon as they are entered and apply to the next send. The trigger must be a whole number from 1 to 100, and the context size and the messages kept verbatim a whole number of 1 or more; Settings refuses anything else and keeps the saved value. The prompt cannot be empty.

## File Attachments

File attachments use `@<path>` tokens in messages. Configure limits under `[files]`:

```toml
[files]
enabled = true
per_file_bytes = 524288
per_message_bytes = 4194304
summary_prompt = "Summarize this file. Focus on facts useful for answering questions."
```

In the desktop app, Settings › Generation has an **Attachments** group with Allow attachments, Per-file limit and Per-message limit (both in bytes, 1 or more) and File summary prompt, which has Expand and Reset to default and cannot be empty. The values save as soon as they are entered, and Settings refuses a limit that is not a whole number of 1 or more and keeps the saved one. They apply at once: turning attachments off removes the attach button and the shortcut, and files still being read are refused.

`summary_prompt` is the instruction of a file summary: the short summary that stands in for an attached file when the conversation is condensed. A file is summarized only when condensing first needs it, once per session for the same text, and a file whose summary fails, or that is too large to summarize, is condensed as "summary unavailable". The `summarize_mode` setting of 3.x is ignored and dropped the next time the settings are saved.

## Backups

Backups are enabled by default.

```toml
[backup]
enabled = true
keep_all_days = 7
keep_daily_days = 30
keep_weekly_days = 90
rebase_threshold_percent = 50
rebase_hard_ceiling = 10
```

`enabled` governs automatic backups only: the desktop app takes one when its window closes, and every hour while it runs if the database changed since the newest backup point. The backups taken before a passkey change and before `admc db import` are always taken, with these settings, and a failure stops the change or the import. In the desktop app, Settings › Data & security lists the backup points, edits these values, and offers Back up now, which takes a backup point even with `enabled = false`. Its Verify checks that every backup file is intact, and with Full check also replays every chain made under the current passkey; an archived chain is checked on its own with "Check with its passkey…" on one of its points. Rebuild index reconstructs the backup index from the backup files as `admc recover rebuild-index` does, after copying the old index to `backups/index.json.pre-rebuild.bak`, and asks before saving an index with fewer points than the old one.

Use `admc recover` to list, verify, and restore backup points.

## Appearance

```toml
[appearance]
theme_mode = "system"   # "system" follows the operating system and changes live; or "light" / "dark"
```

`theme_mode` defaults to `"system"`. The `theme` and `[theme_colors]` settings from earlier versions were removed in 4.0: a config file that still contains either one fails to load with an error naming the key. Delete them and use `theme_mode`.

## Composer

```toml
[composer]
send_with_enter = true   # false: Shift+Enter sends and Enter adds a line
```

The desktop app's "Send with Enter" switch under Settings, General, writes this key. It affects the composer only; the inline message editor always saves with Enter. Ctrl+Enter (Cmd+Enter on macOS) sends in either case.

## Messages

```toml
[messages]
show_thinking = false   # true: a reply's reasoning starts expanded
```

The desktop app's "Show thinking by default" switch under Settings, General, writes this key. Opening or closing one reply's reasoning by hand overrides it for that reply while the chat stays open.

## Window

The desktop app writes this table as you move, resize and collapse things; every key is optional. Sizes are logical pixels.

```toml
[window]
width = 1200.0
height = 800.0
# x = 100.0            # no saved position by default: the window is centred
# y = 100.0
sidebar_width = 260.0
sidebar_collapsed = false
# last_session = "..."  # id of the session open when the app last ran; reopened on launch
```

## Unlock

```toml
[unlock]
remember_device = false   # true while this directory has a remembered device
```

The desktop app sets `remember_device` to `true` after "Remember on this device" stores the key set in the system credential store, and back to `false` when you forget the device. If the store cannot be reached while forgetting, the setting is still turned off, and the app says that the entry may remain in the store under the service `dev.wsquarepa.Adamantine`, where you can remove it. The credential store is only consulted while it is `true`; with `false` neither `adamantine` nor `admc` touches it. Do not set it by hand: with no entry in the store, a `true` value shows "Remembered device not used: no remembered entry found".

## Macros

```toml
[macros]
refactor = "Refactor the following code to be more idiomatic Rust: {{}}"
compare = "Compare {{1}} with {{2}}"
translate = "Translate from {{1}} to {{2}}: {{3..}}"
```

## Regex Rules

Regex rules live under `[[regex]]` entries in `config.toml`:

```toml
[[regex]]
name = "hide-thoughts"
pattern = "(?s)<think>.*?</think>"
replacement = ""
scope = ["display", "export"]
target = ["assistant"]
enabled = true
```
