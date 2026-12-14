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
worldbooks = ["0b9e4c2a-6f1d-4e8b-9a35-2c7d1f0e8b64"]
tls_skip_verify = false

[auth]
type = "none"

[appearance]
theme = "default"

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

A setting that is absent, or that holds no stored preset's UUID, gives the default of its kind, and
`admc` says so on stderr in the second case. A preset name written there is rewritten to that
preset's UUID, as described in the upgrade below, whenever the desktop app or a writing `admc`
command opens the data directory, and is never resolved when a turn runs. The exception is a run of
`admc` with no saved session in a directory not yet upgraded, one with no database or whose database
does not hold the presets yet: it reads such a name as the rewrite would, without writing it. The
three defaults and `Raw` cannot be deleted. Preset names are unique within their kind, ignoring
case.

Built-in instruct presets are `Mistral V3-Tekken`, `Llama 3 Instruct`, `ChatML`, `Phi`, `Alpaca`
and `Raw`. Built-in reasoning presets include `Off` and `DeepSeek`.

To choose an instruct preset by name for one run, use `admc -t <NAME>`. The name must match
exactly, including case, and an unknown name stops the run with the list of valid ones.

### Managing presets with `admc preset`

`admc preset` manages the presets of every kind without the desktop app, under the same rules.
`--kind` is `sampling`, `instruct`, `context` or `reasoning`, and a preset is named by its exact
name, including case. A name that matches none fails and lists the valid names.

```sh
admc preset list --kind instruct              # names, marked default, built-in, edited built-in, locked
admc preset show --kind context "Default"     # the preset as JSON
admc preset export --kind instruct ChatML chatml.json  # SillyTavern-compatible JSON in a file
admc preset import --kind instruct chatml.json         # a new preset, named by the file
admc preset rename --kind reasoning DeepSeek "DeepSeek R1"
admc preset duplicate --kind sampling Default # stores "Default copy"
admc preset delete --kind instruct ChatML
admc preset edit --kind instruct ChatML       # opens the JSON in $EDITOR
admc preset default --kind instruct ChatML    # the Settings default; not for sampling
admc preset restore --kind instruct ChatML    # an edited built-in back to its bundled copy
admc preset restore --kind instruct --deleted # every deleted built-in at its original identity
```

- `edit` saves what the editor leaves, name and content together, or nothing. The editor and what
  happens to text that cannot be saved are as for [`admc edit`](cli.md#edit). A story string with
  an error, such as an `{{#if}}` with no `{{/if}}`, is refused as the desktop app refuses it; a
  warning does not stop a save.
- `default` sets `instruct_preset`, `template_preset` or `reasoning_preset`. Sampling has no
  Settings default, since each session links to its own sampling preset, so `--kind sampling` is
  refused. Deleting the preset a setting names points the setting at the kind's default.
- Raw (instruct) and Off (reasoning) cannot be edited, renamed or deleted. The default of each
  kind cannot be deleted. Deleting a sampling preset moves the sessions that use it to Default and
  says how many.
- `restore` resets an edited built-in preset of instruct, context or reasoning to its bundled
  name and content; a built-in that was never edited is refused with "nothing to restore".
  `restore --deleted` brings back every deleted built-in of the kind. Either refuses a built-in
  whose name another preset now holds, in any case, naming it on stderr, and `--deleted` then
  exits non-zero after restoring the others. Restore covers only instruct, context and reasoning
  presets, so `--kind sampling` is refused.
- `export` writes the preset to `<path>`, replacing a file already there, as the same JSON `show`
  prints: the SillyTavern preset shape of its kind with `name` set to the preset's name. A sampling
  preset is one flat object of `name`, `temperature`, `top_k`, `top_p`, `min_p`, `repeat_last_n`,
  `repeat_penalty` and `max_tokens`.
- `import` reads `<path>` as a preset of the given kind, whatever keys it has, and stores it under
  a new identity. It never replaces: a preset of the kind that already has the file's name, in
  any case, fails the command and changes nothing. A missing `name` takes the file name without its
  extension, and a key the file lacks is empty (a sampling parameter takes its Default value). The
  file is `.json`, at most 1 MiB, and keys the kind does not use are ignored. Unlike a preset
  created in the editor, an imported story string may have errors, which the desktop app then
  shows in the editor. A SillyTavern master export is imported with `admc import` below, which
  recognises it.
- `list`, `show` and `export` only read the database, so they work while the desktop app is open,
  but they do not upgrade a data directory: on one that has not been upgraded they fail with exit
  code 5, and any other `admc` command that writes upgrades it. Every other `admc preset` command,
  `import` included, takes the writer lock and fails with exit code 4 while the desktop app or
  another writer holds the data directory.

`server_template_match` decides what the desktop app does when the chat template the server
reports for its loaded model matches an instruct preset other than `instruct_preset`:

- `"ask"` (the default): a banner above the composer names the match and offers to switch.
- `"always"`: a confident match becomes `instruct_preset` on its own, announced in a
  notification; a closest match or no match is offered as under `"ask"`.
- `"never"`: the server is never asked for its chat template.

The template is compared at startup, after a Connection setting is saved, and when the server
reports a different model. A dismissed suggestion is not offered again; `admc preset
forget-dismissals` or Settings › Generation forgets every dismissal. `admc` itself never compares
templates.

### Importing preset files with `admc import`

`admc import <file>.json` recognises a preset file by the keys it holds, never by whether it parses,
so a preset is never taken for a character card. The first match of these decides:

1. A SillyTavern master export: an `instruct`, `context`, `sysprompt` or `reasoning` key holding
   an object. Each object becomes an item of its own, an instruct, context or reasoning preset or a
   system prompt, and each is reported, stored or refused on its own. The `sysprompt` object's
   `name` and `content` become a system prompt, named by the file name when `name` is missing; its
   other keys are ignored.
2. An instruct preset: an `input_sequence` or an `output_sequence`.
3. A context preset: a `story_string`.
4. A reasoning preset: both a `prefix` and a `suffix`.
5. A sampling preset: a `temperature` and at least one of `top_k`, `top_p`, `min_p`,
   `repeat_last_n`, `repeat_penalty` and `max_tokens`.

`--type instruct|context|reasoning|sampling` skips the recognition and reads the file as that kind.
A master export has no type and is only recognised. As for `admc preset import`, a name already
taken in the kind fails that item and nothing is overwritten.

In the desktop app, drop a preset file on the window, and the Import view shows one row per item
with a line such as "Instruct · 2 stop sequences", "Context · story string, 3 variables",
"Reasoning · <think>…</think>", "Sampling · temperature 1.2, top-p 0.9" or "System prompt · 28
characters". A name that is already taken is renamed, replaced or skipped as for every other import;
Replace keeps the stored preset's identity. **Export…** in the details of an instruct, context or
reasoning preset in the Library writes it with the file dialog.

### Upgrading from preset files

Versions before 4.0 kept presets as JSON files in `<data_dir>/presets/`. The files are imported
once, and the name-to-UUID rewrite of `config.toml` runs whenever the desktop app or a writing
`admc` command opens the data directory:

- Every file in `presets/instruct/`, `presets/template/` and `presets/reasoning/` is imported and
  named after the file. A file named like a built-in preset replaces that built-in's content. The
  exceptions are an instruct file named `Raw` and a reasoning file named `Off`, which earlier
  versions never read: each is imported as a preset of your own, called `Raw (imported)` or
  `Off (imported)`, with a number added if that name is taken.
- Preset names lose surrounding whitespace, and a blank name becomes `Unnamed`. Presets of a kind
  whose names then differ only in case are told apart: built-in presets keep their names, and each
  other one, in name order, whose name is taken is renamed `<name> (2)`, `<name> (3)` and so on,
  skipping names already taken. Every rename is logged.
- Preset names in `config.toml` are rewritten to identities. A name still means the preset it
  meant in 3.x, even when that preset was renamed above. As in 3.x, a name there matches in any
  case, with an exact match preferred, and `Raw` and `Off` always mean the built-ins. The 3.x
  aliases `llama2` and `mistral` mean `Mistral V3-Tekken` unless a preset has exactly that name,
  and an empty `reasoning_preset` means `Off`. A name that matches no preset is left as it is,
  and is tried again on the next open, as is a file that cannot be rewritten.
- Imported files are then deleted, along with the preset folders that leaves empty. A file that
  cannot be read or parsed stays where it is. `admc` names it on stderr, and the desktop app names
  it in a notification that stays until dismissed.

A run of `admc` with no saved session reads the presets and the regex rules the same way it reads
sampling, described below. When it cannot read the database, only the built-in presets are
available to it, and no regex rules apply.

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

## World Books

`worldbooks` lists the World books attached to every session, each by its identity, a UUID. The
Library's "Attach to every session" switch on a World book adds it to the list or removes it, and
deleting a book removes it too.

```toml
worldbooks = ["0b9e4c2a-6f1d-4e8b-9a35-2c7d1f0e8b64"]
```

Versions before 4.0 listed World books by name. The first start after the upgrade rewrites each
name to the UUID of the book it names and drops a name that names no book. If the file cannot be
rewritten, the names still apply and the next start tries again.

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

In the desktop app, Settings › Generation has a **Context** group with these values: Context size, Condense long conversations, Condense at % of context, Messages kept verbatim, Summary API URL (empty means the main URL) and Conversation summary prompt, which has Expand and Reset to default. They save as soon as they are entered and apply to the next send. That percentage must be a whole number from 1 to 100, and the context size and the messages kept verbatim a whole number of 1 or more; Settings refuses anything else and keeps the saved value. The prompt cannot be empty.

## File Attachments

File attachments use `@<path>` tokens in messages. Configure limits under `[files]`:

```toml
[files]
enabled = true
per_file_bytes = 524288
per_message_bytes = 4194304
summary_prompt = "Summarize this file. Focus on facts useful for answering questions."
```

In the desktop app, Settings › Generation has an **Attachments** group with Allow attachments, Per-file limit (KB) and Per-message limit (KB), which show the bytes of the config as kilobytes of 1024 bytes, rounded up, and File summary prompt, which has Expand and Reset to default and cannot be empty. The values save as soon as they are entered, and Settings refuses a limit that is not a whole number of 1 or more and keeps the saved one. They apply at once: turning attachments off removes the attach button and the shortcut, and files still being read are refused.

`summary_prompt` is the instruction of a file summary: the short summary that stands in for an attached file when the conversation is condensed. A file is summarized only when condensing first needs it, once per session for the same text, and a file whose summary fails, or that is too large to summarize, is condensed as "summary unavailable". The `summarize_mode` setting of 3.x is ignored and dropped the next time the settings are saved.

## Group Chats

```toml
[group_chat]
max_consecutive_turns = 6
nudge_prompt = "[Write the next reply only as {{char}}.]"
```

`max_consecutive_turns` is the most replies the characters of a group give in a row before the app waits for you; a value outside 1 to 50 counts as the nearer bound. `nudge_prompt` is sent just before each group reply, with `{{char}}` standing for the speaker and `{{user}}` for your persona. An empty or blank value sends none.

In the desktop app, Settings › Generation has a **Group chats** group with Max consecutive replies (a whole number from 1 to 50; Settings refuses anything else and keeps the saved value) and Speaker nudge, which has Expand and Reset to default. They save as soon as they are entered and apply to the next turn. No environment variable or flag overrides them.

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

`enabled` governs automatic backups only: the desktop app takes one when its window closes, and every hour while it runs if the database changed since the newest backup point. The backups taken before a passkey change and before `admc db import` are always taken, with these settings, and a failure stops the change or the import. In the desktop app, Settings › Data & security lists the backup points, edits these values (`enabled` as Automatic backups, `rebase_threshold_percent` as New full backup at (%) and `rebase_hard_ceiling` as Changes between full backups), and offers Back up now, which takes a backup point even with `enabled = false`. Its Verify checks that every backup file is intact, and with Full check also rebuilds the database of every point the current passkey opens; one made under an earlier passkey is checked on its own with its "Check with its passkey…" button. Rebuild index reconstructs the backup index from the backup files as `admc recover rebuild-index` does, after copying the old index to `backups/index.json.<time>.bak`. It asks before saving an index with fewer points than the old one, or an empty one when it can use none of the files.

Use `admc recover` to list, verify, and restore backup points.

## Appearance

```toml
[appearance]
theme = "default"   # "default" follows the operating system and changes live; or "light" / "dark" / a custom theme's name
chat_width = "medium"   # "thin", "medium" or "wide"
```

`theme` defaults to `"default"`, which shows the built-in Light or Dark to match the operating system's light/dark preference and follows it live. `"light"` and `"dark"` always show that built-in. Any other value names a custom theme, matched without regard to case, which is always shown; its declared mode decides whether the window renders light or dark. A value that matches `default`, `light` or `dark` in any letter case is the keyword, which is why no custom theme may be called Default, Light or Dark. The desktop app sets it under Settings › Appearance, which lists Default, Light, Dark and then every custom theme of either mode in name order.

`chat_width` defaults to `"medium"`. The message column and the composer under it take 40% (`"thin"`), 60% (`"medium"`) or 80% (`"wide"`) of the chat pane's width, centered, though never less than the narrowest chat pane the window allows. The desktop app sets it under Settings › Appearance and applies it at once.

A custom theme is a gpui-component theme file in the data directory's `themes/` folder: a `.json` theme set whose `themes` array holds one theme with a `name` and a `mode` of `"light"` or `"dark"`. Fonts, radii, the window radius, the shadow and the syntax highlighting it leaves out come from the built-in of its mode, and its `highlight` block is merged over that built-in's key by key. Colours it leaves out are derived from its own base colours, such as `background` and `primary.background`; only `primary.foreground`, when the theme leaves it out and the derived value would read below 4.5:1 on the primary button, becomes black or white instead. Theme names are unique without regard to case, and no custom theme may be called Default, Light or Dark. A file that is not a valid theme, such as one that does not parse, holds more than one theme, has no mode, shares its name with another file or has a colour the toolkit cannot read, is not offered: the Library lists it with the file, key and value at fault, and a notification that stays until dismissed says how many themes could not be loaded. When `theme` names a custom theme that is missing or invalid, the window shows the built-in that matches the operating system's appearance, and a notification names the theme and the built-in shown in its place; the config is never rewritten, so fixing the file brings the theme back. A theme that turns invalid while it is shown stays on screen as its last valid version. The `theme` and `[theme_colors]` settings from earlier versions were removed in 4.0: a config file that still contains either one fails to load with an error naming the key. Delete them and use `theme`.

## Composer

```toml
[composer]
send_with_enter = true   # false: Ctrl+Enter (Cmd+Enter on macOS) sends and Enter adds a line
```

The desktop app's "Send with Enter" switch under Settings, General, writes this key. It affects the composer only; the inline message editor always saves with Enter. Ctrl+Enter (Cmd+Enter on macOS) sends in either case, and Shift+Enter sends while the switch is off.

## Messages

```toml
[messages]
show_thinking = false   # true: a reply's reasoning starts expanded
```

The desktop app's "Show thinking by default" switch under Settings, General, writes this key. Opening or closing one reply's reasoning by hand overrides it for that reply while the session stays open.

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

## OS re-authentication

A remembered device can also require OS sign-in: turn on **Require OS sign-in to unlock** in Settings › Data & security, below the Remembered device row (the row appears only while this directory has a remembered device). Turning it on runs the check once, and it stays off if the check does not pass. Turning it off asks for nothing. The choice is recorded in the remembered entry itself, not in `config.toml`, so it goes away with the entry when you forget the device or change the passkey.

**What it protects against.** Someone at your unlocked desk who opens Adamantine Chat: before the remembered key is used, the operating system asks who you are. The check runs only at launch, when the remembered key is about to open the data directory; once unlocked, the keys are in memory and the app does not ask again.

**What it does not protect against.** It is a check in the app, not encryption. Any program you run can still read the remembered key from the system keyring and open the data directory without it. Forget the device if that matters to you.

**Linux: polkit.** The app asks polkit for the action `dev.wsquarepa.Adamantine.unlock`, which requires you to authenticate as yourself (`auth_self`) every time and in every session, active, inactive or remote such as SSH, so your desktop's polkit agent prompts and your PAM configuration applies, including modules such as fprintd or howdy. The action must be installed in the system polkit actions directory; until it is, the Settings row says why and cannot be turned on, as when there is no polkit authority. It can always be turned off.

- The AUR package `adamantine-chat` installs it to `/usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy`.
- The tarball ships `dev.wsquarepa.Adamantine.policy` beside `install.sh`, which installs only for your user and leaves it alone. Install it with `sudo install -Dm644 dev.wsquarepa.Adamantine.policy /usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy`; uninstalling the app leaves it in place, and `sudo rm /usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy` removes it.
- In a tarball or AppImage install, the locked row offers **Install polkit action…** while the action is missing. It writes the policy file built into the app to a temporary file and copies it into `/usr/share/polkit-1/actions` with `pkexec /usr/bin/install`, so your desktop asks once for an administrator's password. The row shows the install running and unlocks once polkit lists the action. polkit can take a moment to load the new file; until it does, the row says so, and reopening Settings shortly after unlocks it. If you cancel or the copy fails, the row shows `pkexec`'s exit status and error output and offers the install again. Without `pkexec`, the row points here for the manual steps.
- The AppImage carries no separate copy of the policy file. To install it by hand, take `packaging/linux/dev.wsquarepa.Adamantine.policy` from the source of your version and run the same `sudo install` command. Deleting the AppImage leaves the installed file in place; the same `sudo rm` command removes it.
- An administrator can change who may pass the check with a polkit rules file.

**macOS: LocalAuthentication.** The app asks macOS to confirm the Mac's owner, so the system prompt accepts Touch ID, a paired Apple Watch, or your account password, and a Mac without Touch ID asks for the password. It never asks for Touch ID alone, which would lock those Macs out. Release builds are not code signed and the check does not need them to be: if macOS will not run it for the app or for `admc`, that front end reports the check unavailable with the reason and LocalAuthentication's error code, and the Settings row is locked with it.

**Windows: Windows Hello.** The app asks Windows Hello to verify you, which accepts whatever Hello sign-in you have set up (a PIN, a fingerprint or face recognition), and the prompt is owned by the app's window. That window-owned request needs Windows 11 (build 22000 or later). On an older build, or when Windows Hello is not set up for your account, turned off by policy, or has no device, the Settings row is locked with the reason and launch goes on to the next way to unlock as when the check cannot run. The prompt says "Use the remembered key to open your sessions".

**When the check does not pass,** nothing is locked out and nothing is counted; the operating system applies its own limits. If you cancel the prompt or the operating system refuses you, the app goes on to the next way to unlock: the askpass program if `ADAMANTINE_ASKPASS` is set, then the passkey field. If the check cannot run (no polkit agent answered, no polkit authority, the action is not installed; on macOS, no account password or a check macOS refused to run; on Windows, Windows Hello not set up or a build older than 22000), it does the same and, once unlocked, shows a notice "OS sign-in unavailable: ..." that opens Settings › Data & security.

**`admc`** runs the same check before it uses a remembered device that requires OS sign-in, and never when a passkey is given with `--passkey` or `ADAMANTINE_PASSKEY`. If the check is cancelled, denied, or cannot run, `admc` prints one `Warning: Remembered device not used: OS sign-in ...` line on stderr naming the outcome, and the reason when it cannot run, then goes on to the askpass program and then the passkey prompt. With neither, it fails with the usual missing-passkey error.

- **In a terminal on Linux,** `admc` starts polkit's text agent, `pkttyagent`, for its own process just before the check. In a desktop session the desktop's polkit agent still answers; without one, as over SSH, the password prompt appears in the terminal. Over SSH that prompt needs a logind session, which the usual login through `pam_systemd` provides. Without one (some containers, or an SSH server without `pam_systemd`), polkit finds no agent for the terminal, and the check is reported unavailable. If `pkttyagent` is not installed, the check still runs and is reported unavailable when no agent answers.
- **In a terminal on macOS,** `admc` asks for the same system prompt as the app.
- **In a terminal on Windows,** `admc` shows the Windows Hello prompt owned by its console window, or by the foreground window when it has no console window. If neither can be found, the check is reported unavailable rather than showing a prompt no window owns.
- **In a script,** meaning whenever stdin is not a terminal (a pipe, a redirect, cron, CI), `admc` never runs the check, on every platform, so it cannot raise a desktop prompt or wait for one. It prints `Warning: Remembered device not used: OS sign-in is unavailable: stdin is not a terminal` and goes on to the next source. Give a script `ADAMANTINE_ASKPASS` or a passkey, or leave OS sign-in off for a directory a script opens unattended.

## Regex Rules

Regex rules live in the database, edited in the desktop app's Library › Regex rules, and are no
longer a `config.toml` setting.

The first 4.0 start imports the `[[regex]]` entries of a 3.x `config.toml`, in order and as
written, then removes them from the file; if the file cannot be rewritten, the next start tries
again. A `[[regex]]` table added to the file after that is removed without being imported. Before
the file is rewritten, each entry the database does not already hold is written exactly as you
wrote it to `regex-rules-not-imported-<UTC date and time>.toml` beside `config.toml` (a name that is
taken gets `-2`, `-3` and so on), and is named: by `admc` on stderr, which also prints the file's
path, and by the desktop app in a notification that stays until dismissed and offers Show in folder.
If that file cannot be written, the table stays in `config.toml`, the failure is reported the same
way, and the next start tries again.
