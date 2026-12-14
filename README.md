# Adamantine Chat

Chat with a local model from a desktop window or a terminal. Retry a reply or edit an earlier message to start a new branch. The original conversation stays available.

Adamantine can encrypt your sessions, character cards and World books on disk. It sends prompts to the model server you choose. You need a running llama.cpp-compatible server with `/v1/completions` support. The default base URL is `http://localhost:5001/v1`.

## Desktop

[Install the desktop app](docs/install.md#desktop-app) or [build both clients from source](docs/install.md#build-from-source). Open **Adamantine Chat** from your launcher or run `adamantine`. Choose a passkey on first launch, then set your server URL in Settings.

Press **Ctrl+K** (**Cmd+K** on macOS) in a session to see commands. Try `/retry` for a different answer or `/continue` to extend the last one.

## Terminal

The [CLI installer](docs/install.md#install-script) installs only `admc`. With an installed release, send a message or pipe in a document without saving a session.

```sh
admc --api-url http://localhost:8080/v1 -m "hello"
admc -m "Summarize this file" < document.txt
```

To [save or resume a conversation](docs/usage.md#persistent-scripted-conversations), pass the data directory with `-d`. Both clients can use the same directory. Close the desktop app before writing to it from the terminal.

## Guides

- [Keyboard shortcuts, character cards and group chats](docs/usage.md)
- [CLI flags and database commands](docs/cli.md)
- [Configuration, encryption and backups](docs/configuration.md)
- [Troubleshooting and recovery](docs/troubleshooting.md)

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
