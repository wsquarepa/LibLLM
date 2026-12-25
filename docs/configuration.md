# Configuration

Settings live in `<data_dir>/config.toml`. The desktop app writes the file from Settings, saving each value as soon as you enter it and keeping the saved one when it refuses what you typed. Edit the file by hand only while Adamantine Chat is not running. Every key is optional, and the values shown below are the defaults unless a comment says otherwise. `admc` flags override some of them for one run; see the [CLI Reference](cli.md).

## Data Directory

The default is `~/.local/share/adamantine/` on Linux, `~/Library/Application Support/adamantine` on macOS and `%APPDATA%\adamantine` on Windows. Choose another with `--data` / `-d`, which both programs take:

```sh
adamantine --data ./project-data
admc -d ./project-data -m "hello"
```

Versions before 4.0 used a directory named `libllm` in the same place. The first run moves it to the new name once, and stops with an error naming both paths if the old one holds data and the new one already exists, even empty. A directory chosen with `--data` is never moved.

| File | Holds |
|---|---|
| `config.toml` | Settings |
| `data.db` | Sessions, the Library's content and presets |
| `.salt` | What the keys are derived from together with the passkey. **Without it no encrypted data or backup opens** |
| `backups/` | Backup points |
| `pre_restore/` | The database the last restore replaced |
| `themes/` | Custom themes |
| `.db_shell_history` | The SQL you typed in [`admc db shell`](cli.md#db), in a plaintext directory |

## Encryption

A data directory is encrypted with a passkey, or is plaintext, for good: `--no-encrypt` is refused on encrypted data and `--passkey` on plaintext data.

- For an encrypted directory, `admc` takes the passkey from one of its [passkey sources](cli.md#passkey-sources).
- For a plaintext directory, `admc` needs both `--data` and `--no-encrypt` on every command, also when it is the default directory.

`config.toml`, including an API secret stored in `[auth]`, and `themes/` are never encrypted. Neither is a `.db_shell_history` that an earlier version left in an encrypted directory; you can delete it.

## Connection

```toml
api_url = "http://localhost:5001/v1"
tls_skip_verify = false

[auth]
type = "none"
```

`api_url` is the base URL without `/completions`. `[auth]` takes one of these shapes:

```toml
[auth]
type = "basic"     # with username and password
# type = "bearer"  # with token
# type = "header"  # with name and value
# type = "query"   # with name and value
username = "alice"
password = "secret"
```

For one run, use the `admc` flags or `ADAMANTINE_API_URL` and the [`ADAMANTINE_AUTH_*` variables](cli.md#top-level-options).

## Update Check

The desktop app looks for a newer release through the GitHub API. `ADAMANTINE_UPDATE_API_BASE` points that check at another base URL, which is not sent `GITHUB_TOKEN` or `GH_TOKEN`. It does not change where `admc update` looks.

## Default Persona

`default_persona` holds the UUID of the persona new sessions start with, also those `admc` creates without `-p`. Choose it in Settings › General.

## Presets

Instruct, context, reasoning and sampling presets live in the database. These settings choose one of each of the first three by its identity, a UUID:

- `instruct_preset`: prompt format for the model. The default is `Mistral V3-Tekken`; the other built-ins are `Llama 3 Instruct`, `ChatML`, `Phi`, `Alpaca` and `Raw`.
- `template_preset`: context preset for character and persona formatting. The default is `Default`.
- `reasoning_preset`: how the model's thinking is wrapped. The default is `Off`; `DeepSeek` is also built in.

A setting that is absent, or that holds no stored preset's UUID, gives the default of its kind, and `admc` says so on stderr in the second case. `admc -t <NAME>` chooses an instruct preset for one run by its exact name.

`server_template_match`, set in Settings › Generation as **When the server's template matches another preset**, decides what the desktop app does when the chat template the server reports for its loaded model matches an instruct preset other than `instruct_preset`:

- `"ask"` (the default, **Suggest it** in Settings): a banner above the composer names the match and offers to switch.
- `"always"` (**Switch to it**): a confident match becomes `instruct_preset` on its own, announced in a notification; a closest match or no match is offered as under `"ask"`.
- `"never"` (**Do nothing**): the server is never asked for its chat template.

The template is compared at startup, after a Connection setting is saved, and when the server reports a different model. A dismissed suggestion is not offered again; `admc preset forget-dismissals` or Settings › Generation forgets every dismissal. `admc` itself never compares templates.

### Managing presets with `admc preset`

`--kind` is `sampling`, `instruct`, `context` or `reasoning`, and a preset is named by its exact name, including case. A name that matches none fails and lists the valid names. Names are unique within their kind, ignoring case.

```sh
admc preset list --kind instruct              # names, marked default, built-in, edited built-in, locked
admc preset show --kind context "Default"     # the preset as JSON
admc preset export --kind instruct ChatML chatml.json  # SillyTavern-compatible JSON in a file
admc preset import --kind instruct chatml.json         # a new preset, named by the file
admc preset rename --kind reasoning DeepSeek "DeepSeek R1"
admc preset duplicate --kind sampling Default # stores "Default (copy)"
admc preset delete --kind instruct ChatML
admc preset edit --kind instruct ChatML       # opens the JSON in $EDITOR
admc preset default --kind instruct ChatML    # the Settings default; not for sampling
admc preset restore --kind instruct ChatML    # an edited built-in back to its bundled copy
admc preset restore --kind instruct --deleted # every deleted built-in at its original identity
```

- Raw (instruct) and Off (reasoning) cannot be edited, renamed or deleted, and the default of each kind cannot be deleted.
- `delete` points a setting that names the preset at the kind's default, and moves the sessions that use a deleted sampling preset to Default and says how many.
- `edit` saves what the editor leaves, name and content together, or nothing; the editor and text that cannot be saved are as for [`admc edit`](cli.md#edit). A story string with an error, such as an `{{#if}}` with no `{{/if}}`, is refused; a warning does not stop a save.
- `default` and `restore` cover only instruct, context and reasoning presets. Each session links to its own sampling preset, so sampling has no Settings default.
- `restore` refuses a built-in that was never edited, and one whose name another preset now holds, in any case. `restore --deleted` names each it could not bring back on stderr and exits non-zero after restoring the others.
- `export` replaces a file already at `<path>`. A sampling preset is one flat object of `name`, `temperature`, `top_k`, `top_p`, `min_p`, `repeat_last_n`, `repeat_penalty` and `max_tokens`; the other kinds have SillyTavern's shape.
- `import` reads `<path>` as the given kind, whatever keys it has, and never replaces: a name already stored fails the command. A missing `name` takes the file name without its extension, a key the file lacks is empty (a sampling parameter takes its Default value), and keys the kind does not use are ignored. The file is `.json`, at most 1 MiB. An imported story string may have errors, which the desktop app then shows in the editor.
- `list`, `show` and `export` only read the database, so they work while the desktop app is open. The others need the [writer lock](cli.md#writer-lock).

### Importing preset files with `admc import`

`admc import <file>.json` recognises a preset file by the keys it holds. The first match of these decides:

1. A SillyTavern master export: an `instruct`, `context`, `sysprompt` or `reasoning` key holding an object. Each object becomes an item of its own, stored or refused on its own. The `sysprompt` object's `name` and `content` become a system prompt, named by the file name when `name` is missing.
2. An instruct preset: an `input_sequence` or an `output_sequence`.
3. A context preset: a `story_string`.
4. A reasoning preset: both a `prefix` and a `suffix`.
5. A sampling preset: a `temperature` and at least one of `top_k`, `top_p`, `min_p`, `repeat_last_n`, `repeat_penalty` and `max_tokens`.

`--type instruct|context|reasoning|sampling` skips the recognition and reads the file as that kind. A master export has no type and is only recognised. A name already taken in the kind fails that item and nothing is overwritten.

The desktop app recognises the same files; see [importing](usage.md#importing-files).

## Sampling

Each session uses the parameters of its linked sampling preset, which is Default until you choose another. `admc` flags override individual parameters for one run.

An `admc` run with no saved session takes the parameters you leave unspecified from the first of these that applies:

1. The Default preset, when the database can be read without asking for a passkey: a plaintext directory, or an encrypted one whose key comes from the remembered device or from `ADAMANTINE_ASKPASS`. Reading never creates, upgrades or writes the database.
2. The `[sampling]` section an earlier version left in `config.toml`, until it is imported.
3. The built-in values.

Looking for the preset never stops a run. A problem, such as an askpass program that fails, is a warning on stderr.

## World Books

`worldbooks` lists the World books attached to every session, each by its UUID. The Library's "Attach to every session" switch on a World book adds it to the list or removes it, and deleting a book removes it too.

```toml
worldbooks = ["0b9e4c2a-6f1d-4e8b-9a35-2c7d1f0e8b64"]   # empty by default
```

## Summarization

Condensing keeps a long session usable as it approaches the context limit: a summary stands in for its older messages in the prompt. `admc --no-summarize` turns it off for one run.

```toml
[summarization]
enabled = true
context_size = 131072
trigger_percent = 90
keep_last = 4
# api_url = "http://localhost:5001/v1"   # by default the main api_url
# prompt = "Summarize the conversation..."
```

These are the **Context** group of Settings › Generation and apply to the next send. `context_size` is in tokens, and a smaller size the server reports wins. `trigger_percent` is a whole number from 1 to 100, the share of the context at which condensing starts. `keep_last` is how many of the newest messages stay word for word, 1 or more.

## File Attachments

```toml
[files]
enabled = true
per_file_bytes = 524288
per_message_bytes = 4194304
# summary_prompt = "Summarize this file..."
```

These are the **Attachments** group of Settings › Generation, which shows the limits in kilobytes of 1024 bytes, rounded up. They apply at once: turning attachments off removes the attach button and the shortcut, and files still being read are refused.

`summary_prompt` is the instruction for the short summary that stands in for an attached file when the session is condensed. A file is summarized only when condensing first needs it, once per session for the same text, and a file whose summary fails, or that is too large to summarize, is condensed as "summary unavailable".

## Group Chats

```toml
[group_chat]
max_consecutive_turns = 6
nudge_prompt = "[Write the next reply only as {{char}}.]"
```

`max_consecutive_turns` is the most replies the characters of a group give in a row before the app waits for you; a value outside 1 to 50 counts as the nearer bound. `nudge_prompt` is sent just before each group reply, with `{{char}}` standing for the speaker and `{{user}}` for your persona. A blank value sends none. They are Max consecutive replies and Speaker nudge in Settings › Generation and apply to the next turn.

## Backups

```toml
[backup]
enabled = true
keep_all_days = 7
keep_daily_days = 30
keep_weekly_days = 90
rebase_threshold_percent = 50
rebase_hard_ceiling = 10
```

`enabled` switches automatic backups on and off; [Backups in the Usage Guide](usage.md#backups) says when each backup is taken.

Every point younger than `keep_all_days` is kept, then the newest of each day until `keep_daily_days`, the newest of each week until `keep_weekly_days`, and the newest of each month after that. A point whose file, or whose full backup, is missing or damaged is kept too, but never in place of a good one.

A point holds the whole database or only what changed since the last full backup. The next point is a full one once the changes reach `rebase_threshold_percent` of the last full backup's size, or after `rebase_hard_ceiling` points of changes. It is also a full one when the changes alone could not be restored, or when the last full backup cannot be read. The damaged file is left as it is, so you can still put a good copy back.

Settings › Data & security edits these values and lists and restores the points. `admc recover` does the same from a terminal; see the [CLI Reference](cli.md#recover).

## Appearance

```toml
[appearance]
theme = "default"       # or "light", "dark", or a custom theme's name
chat_width = "medium"   # or "thin", "wide"
```

`"default"` shows the built-in Light or Dark to match the operating system's preference and follows it live. `"light"` and `"dark"` always show that built-in. Any other value names a custom theme, matched without regard to case.

`chat_width` is the share of the chat pane the message column and the composer take: 40% (`"thin"`), 60% (`"medium"`) or 80% (`"wide"`), but at least 480 px, or the whole pane where it is narrower than that.

### Custom themes

A custom theme is a gpui-component theme file in the data directory's `themes/` folder: a `.json` theme set whose `themes` array holds one theme with a `name` and a `mode` of `"light"` or `"dark"`, which decides whether the window renders light or dark.

- Fonts, radii, the shadow and the syntax highlighting it leaves out come from the built-in of its mode, and its `highlight` block is merged over that built-in's key by key.
- Colours it leaves out are derived from its own base colours, such as `background` and `primary.background`. A derived `primary.foreground` that would read below 4.5:1 on the primary button becomes black or white instead.
- Names are unique without regard to case, and none may be Default, Light or Dark.

A file that is not a valid theme is not offered: the Library lists it with the file, key and value at fault, and a notification says how many themes could not be loaded. When `theme` names a custom theme that is missing or invalid, the window shows the built-in that matches the operating system's appearance and a notification names both; the config is not rewritten, so fixing the file brings the theme back. If the chosen theme is the only invalid file and the app shows a built-in instead, the fallback notification also serves as the warning about that file. A theme that turns invalid while it is shown stays on screen as its last valid version.

## Composer And Messages

```toml
[composer]
send_with_enter = true   # false: Ctrl+Enter (Cmd+Enter on macOS) sends and Enter adds a line

[messages]
show_thinking = false    # true: a reply's reasoning starts expanded
```

Both are switches in Settings › General. `send_with_enter` affects the composer only: the editor in a message's row always saves with Enter. Opening or closing one reply's reasoning by hand overrides `show_thinking` for that reply while the session stays open.

## Window

The desktop app writes this table as you move, resize and collapse things. Sizes are logical pixels.

```toml
[window]
width = 1200.0
height = 800.0
# x = 100.0              # no saved position by default: the window is centred
# y = 100.0
sidebar_width = 260.0
sidebar_collapsed = false
# last_session = "..."   # the session reopened on launch
# dismissed_release = "4.1.0"   # the release you chose to skip
```

## Unlock

```toml
[unlock]
remember_device = false   # true while this directory has a remembered device
```

The desktop app sets this to `true` after "Remember on this device" stores the key set in the system credential store, and back to `false` when you forget the device. While it is `false`, neither program touches the credential store. Do not set it by hand: with no entry in the store, a `true` value shows "Remembered device not used: no remembered entry found".

If the store cannot be reached while forgetting, the setting is still turned off, and the app says that the entry may remain in the store under the service `dev.wsquarepa.Adamantine`, where you can remove it.

## OS re-authentication

A remembered device can also require OS sign-in: turn on **Require OS sign-in to unlock** in Settings › Data & security, below the Remembered device row (the row appears only while this directory has a remembered device). Turning it on runs the check once, and it stays off if the check does not pass. Turning it off asks for nothing. The choice is recorded in the remembered entry itself, not in `config.toml`, so it goes away with the entry when you forget the device or change the passkey.

**What it protects against.** Someone at your unlocked desk who opens Adamantine Chat: before the remembered key is used, the operating system asks who you are. The check runs only at launch; once unlocked, the keys are in memory and the app does not ask again.

**What it does not protect against.** It is a check in the app, not encryption. Any program you run can still read the remembered key from the system keyring and open the data directory without it. Forget the device if that matters to you.

**When the check does not pass,** nothing is locked out and nothing is counted; the operating system applies its own limits. The app goes on to the next way to unlock: the askpass program if `ADAMANTINE_ASKPASS` is set, then the passkey field. If the check could not run at all, the app also shows a notice "OS sign-in unavailable: ..." once unlocked, and the Settings row is locked with the reason until the cause is gone. An install that cannot run the check can still turn the requirement off.

### Linux: polkit

The app asks polkit for the action `dev.wsquarepa.Adamantine.unlock`, which requires you to authenticate as yourself (`auth_self`) every time and in every session, also over SSH. Your desktop's polkit agent prompts and your PAM configuration applies, including modules such as fprintd or howdy. An administrator can change who may pass the check with a polkit rules file.

The action must be installed as `/usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy`:

- The AUR package `adamantine-chat` installs it.
- In a tarball or AppImage install, the locked row says that OS sign-in is not set up yet and offers **Set up OS sign-in…** while the action is missing. It copies the policy file built into the app with `pkexec /usr/bin/install`, so your desktop asks once for an administrator's password. If you cancel or the copy fails, the row shows `pkexec`'s exit status and error output and offers the install again. polkit can take a moment to load the new file, and the row then says that OS sign-in is set up but not active yet; reopening Settings shortly after unlocks the row.
- By hand, take `dev.wsquarepa.Adamantine.policy` from the tarball, or `packaging/linux/dev.wsquarepa.Adamantine.policy` from the source of your version, and run:

```sh
sudo install -Dm644 dev.wsquarepa.Adamantine.policy /usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy
```

Uninstalling the tarball or deleting the AppImage leaves the file in place; `sudo rm /usr/share/polkit-1/actions/dev.wsquarepa.Adamantine.policy` removes it.

### macOS: LocalAuthentication

The system prompt accepts Touch ID, a paired Apple Watch, or your account password, and a Mac without Touch ID asks for the password. Release builds are not code signed and the check does not need them to be: if macOS will not run it for the app or for `admc`, that program reports the check unavailable with the reason and LocalAuthentication's error code.

### Windows: Windows Hello

Windows Hello accepts whatever Hello sign-in you have set up: a PIN, a fingerprint or face recognition. It needs Windows 11 (build 22000 or later). On an older build, or when Windows Hello is not set up for your account, turned off by policy, or has no device, the check cannot run.

### OS sign-in in `admc`

`admc` runs the same check before it uses a remembered device that requires OS sign-in, and never when a passkey is given. If the check is cancelled, denied, or cannot run, it prints one `Warning: Remembered device not used: OS sign-in ...` line on stderr and goes on to the next [passkey source](cli.md#passkey-sources).

- **In a script,** meaning whenever stdin is not a terminal (a pipe, a redirect, cron, CI), `admc` never runs the check, so it cannot raise a desktop prompt or wait for one. Give a script `ADAMANTINE_ASKPASS` or a passkey, or leave OS sign-in off for a directory a script opens unattended.
- **On Linux,** the desktop's polkit agent answers. Without one, as over SSH, polkit's text agent `pkttyagent` asks for the password in the terminal. Over SSH that needs a logind session, which the usual login through `pam_systemd` provides; some containers and SSH servers have none. Without that session or `pkttyagent`, the check is reported unavailable.
- **On Windows,** the prompt is owned by the console window, or by the foreground window when there is none. If neither can be found, the check is reported unavailable rather than showing a prompt no window owns.

## Settings From Earlier Versions

Versions before 4.0 kept presets in `<data_dir>/presets/` and sampling, regex rules and macros in `config.toml`. The desktop app or a writing `admc` command imports them once, then removes them from disk; the [4.0.0 release notes](release-notes/4.0.0.md) list each step. From then on these live in the database, so edit them in the Library or with `admc preset`.

### Regex Rules

A `[[regex]]` or `[macros]` table added to the file after that is removed without being imported, and each entry the database does not already hold is reported, by `admc` on stderr and by the desktop app in a notification. The rules of a `[[regex]]` table are first saved as you wrote them to `regex-rules-not-imported-<UTC date and time>.toml` beside `config.toml`. If that file cannot be written, the table stays in `config.toml` and the next start tries again.

A config file that still has the top-level `theme` or `[theme_colors]` setting fails to load with an error naming the key. Delete it and use `[appearance] theme`.
