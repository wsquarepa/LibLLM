# Adamantine Chat

A desktop app and CLI chat client for local LLMs. Adamantine Chat focuses on text-completions APIs, branching conversations, encrypted local storage, character cards, worldbooks, and script-friendly CLI usage.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/wsquarepa/Adamantine/master/install.sh | sh
```

The install script supports Linux and macOS, asks which release channel to install, and writes the `admc` binary to an existing install location or `~/.local/bin`. See [Installation](docs/install.md) for release downloads, source builds, and custom install locations.

## Quickstart

Adamantine Chat requires a running llama.cpp-compatible server exposing an OpenAI-compatible `/v1/completions` endpoint. The default base URL is `http://localhost:5001/v1`.

> [!NOTE]
> Adamantine Chat uses the text completions endpoint. It does not support `/v1/chat/completions`.

Start the desktop app with `adamantine` (or "Adamantine Chat" in your launcher) and set the server URL in its settings. The headless `admc` CLI shares the same data directory, so a chat started in one can be continued from the other.

With the CLI, use another server URL with either form:

```sh
admc --api-url http://localhost:8080/v1 -m "hello"
ADAMANTINE_API_URL=http://localhost:8080/v1 admc -m "hello"
```

## Common Commands

```sh
# One-off prompt, not saved
admc -m "Summarize this file" < document.txt

# Persistent scripted conversation
admc -d ./project-data --no-encrypt -m "Explain quantum computing"
admc -d ./project-data --no-encrypt --continue <session-id> -m "Explain it more simply"

# Roleplay session
admc -c character_name -p persona_name -m "hello"

# Direct database inspection
admc db sql "SELECT slug, name FROM personas;"
```

## Documentation

- [Installation](docs/install.md): install script, release assets, source builds, and update channels.
- [Usage Guide](docs/usage.md): one-off prompts, saved sessions, characters, files, and search.
- [CLI Reference](docs/cli.md): verified command-line flags, subcommands, authentication options, and database commands.
- [Configuration](docs/configuration.md): data directories, encryption, API/auth settings, sampling, backups, file attachments, summaries, themes, and macros.
- [Troubleshooting](docs/troubleshooting.md): connection problems, passkeys, TLS issues, stuck data, updates, and recovery.

## Highlights

- **Branching conversations:** retry or edit messages without losing older responses.
- **Local-first storage:** sessions, characters, personas, worldbooks, and prompts stay in your local data directory.
- **Encrypted storage:** sessions use a passkey-protected local database, unlocked in the desktop app or with `--passkey`, or plaintext with `--no-encrypt`.
- **Character and group chats:** attach one or more character cards, use personas, and steer multi-character sessions.
- **Backup and recovery:** automatic versioned backups, taken after every saved `admc` session, when the desktop app's window closes and hourly while it runs, with configurable retention; restore any snapshot with `admc recover`.
- **Direct database access:** inspect, repair, or export your data with `admc db sql`, `admc db shell`, and `admc db dump`.
- **Script-friendly workflow:** use `admc -m` for one-off prompts and saved conversations.

## Contributing

Bug reports and feature requests: [GitHub Issues](https://github.com/wsquarepa/Adamantine/issues)

Local development uses the Rust stable toolchain:

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets
```

The full verification suite (fmt, clippy, tests, docs) is also available as `cargo xtask ci`. It runs the tests with [cargo-nextest](https://nexte.st), which must be installed.

## License

This project is licensed under the [GNU General Public License v3.0](LICENSE).
