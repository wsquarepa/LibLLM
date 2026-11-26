# LibLLM

A CLI chat client for local LLMs. LibLLM focuses on text-completions APIs, branching conversations, encrypted local storage, character cards, worldbooks, and script-friendly CLI usage.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/wsquarepa/LibLLM/master/install.sh | sh
```

The install script supports Linux and macOS, asks which release channel to install, and writes the `libllm` binary to an existing install location or `~/.local/bin`. See [Installation](docs/install.md) for release downloads, source builds, and custom install locations.

## Quickstart

LibLLM requires a running llama.cpp-compatible server exposing an OpenAI-compatible `/v1/completions` endpoint. The default base URL is `http://localhost:5001/v1`.

> [!NOTE]
> LibLLM uses the text completions endpoint. It does not support `/v1/chat/completions`.

The desktop app is coming in 4.0; the CLI remains available.

Use another server URL with either form:

```sh
libllm --api-url http://localhost:8080/v1 -m "hello"
LIBLLM_API_URL=http://localhost:8080/v1 libllm -m "hello"
```

## Common Commands

```sh
# One-off prompt, not saved
libllm -m "Summarize this file" < document.txt

# Persistent scripted conversation
libllm -d ./project-data --no-encrypt -m "Explain quantum computing"
libllm -d ./project-data --no-encrypt --continue <session-id> -m "Explain it more simply"

# Roleplay session
libllm -c character_name -p persona_name -m "hello"

# Direct database inspection
libllm db sql "SELECT slug, name FROM personas;"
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
- **Encrypted storage:** saved CLI sessions use a passkey-protected local database with `--passkey`, or plaintext with `--no-encrypt`.
- **Character and group chats:** attach one or more character cards, use personas, and steer multi-character sessions.
- **Backup and recovery:** automatic versioned backups with configurable retention; restore any snapshot with `libllm recover`.
- **Direct database access:** inspect, repair, or export your data with `libllm db sql`, `libllm db shell`, and `libllm db dump`.
- **Script-friendly workflow:** use `libllm -m` for one-off prompts and saved conversations.

## Contributing

Bug reports and feature requests: [GitHub Issues](https://github.com/wsquarepa/LibLLM/issues)

Local development uses the Rust stable toolchain:

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets
```

The full verification suite (fmt, clippy, tests, docs) is also available as `cargo xtask ci`.

## License

This project is licensed under the [GNU General Public License v3.0](LICENSE).
