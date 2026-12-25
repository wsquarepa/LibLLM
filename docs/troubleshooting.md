# Troubleshooting

The `admc` commands below work on the default data directory. For another one, put `-d <dir>` before the subcommand. A plaintext directory, also the default one, needs `-d <dir> --no-encrypt`.

## Cannot Connect To The API

Adamantine Chat sends requests to `/v1/completions` of a llama.cpp-compatible server. The default base URL is `http://localhost:5001/v1`.

Check:

- The server is running.
- The port and host match `--api-url`, `ADAMANTINE_API_URL`, or `api_url` in `config.toml`. In the app, Settings › Connection has **Test connection**.
- The server supports `/v1/completions`, not only `/v1/chat/completions`.
- For a self-signed HTTPS certificate, `admc --tls-skip-verify` or "Skip TLS certificate verification" in Settings accepts it.

## Forgot Passkey

Nothing opens encrypted data [without its passkey](usage.md#passkey). You can start over with a new data directory (`--data ./new-data`). For a fresh default directory, move the old one out of the way first, so you still have a copy.

## Sessions Appear Missing

Make sure you use the same data directory as before. `admc -m` saves nothing without `--data`, or when an encrypted directory gets no passkey. A directory that does not exist yet is created empty.

## Plaintext And Encrypted Modes Are Mixed

A data directory [stays encrypted or plaintext](configuration.md#encryption). A plaintext directory, also the default one, opened by `admc` without `--no-encrypt` fails with:

```text
the data directory has data.db but no .salt
```

Pass `-d <dir> --no-encrypt` if the directory is plaintext. If it is encrypted, its `.salt` file is lost: put it back from a copy of the directory, because nothing encrypted opens without it.

## A Character, Persona, World Book, Or Session Is Stuck

Use `admc db` to inspect or repair rows directly. Take a copy before you change anything; the copy is **not encrypted**:

```sh
admc db dump backup.db
admc db sql "SELECT id, name FROM characters WHERE deleted_at IS NULL;"
admc db shell --write
```

The shell starts read-only: type `.write on` before the statement that repairs the row.

## Another Process Is Writing

A write command exits with code `4` when another process, usually the desktop app, holds the data directory's [writer lock](cli.md#writer-lock):

```text
another process (pid 1234) is writing to /path/to/data
```

Close the app or wait for that process to finish. Commands that only read remain available.

The lock is held on the empty file `<data_dir>/.lock`, and its holder's pid is in `<data_dir>/.lock.pid`. **Do not delete `.lock`**: removing it can let two writers use different lock files. The operating system releases the lock when a process exits, so a file left behind never blocks a new writer.

## Database Schema Is Older Than This Build

A read-only command exits with code `5` when the database was last written by an older build, because only a command that holds the writer lock may upgrade it. Run any writing `admc` command or open the desktop app once, then retry.

## Database Schema Is Newer Than This Build

The desktop app and `admc` refuse a database that a newer version wrote, with "update the app to open it", and leave it as it was. This happens after going back to an earlier version. Update to at least the version that last opened the database, or restore a backup made before that update with `admc recover restore <id>`.

## Update Problems

Check the installed version with `admc --version`, then name a channel: `admc update stable` or `admc update preview`. For private repository access, set `GITHUB_TOKEN` or `GH_TOKEN`.

## Recover From A Backup

```sh
admc recover list
admc recover verify
admc recover restore <id>
```

This also works when `data.db` is missing or damaged. Keep the directory's `.salt` file: no encrypted backup opens without it. If it is lost, put it back from a copy of the directory; without a copy, start fresh in another, empty data directory, or move the `backups` folder out of this one first. For a backup made under an earlier passkey, use `--archived-passkey`; see [`recover`](cli.md#recover).

## Debug Logs

```sh
admc --debug ./adamantine-debug.log -m "hello"
admc --debug ./adamantine-debug.log --log-filter info,adamantine_storage::db=debug -m "hello"
```

`--log-filter` can also come from `ADAMANTINE_LOG`, which `admc` ignores without `--debug`. `admc --cleanup` removes the temporary logs.

The desktop app writes its log to stderr, so start it from a terminal to see it. It logs only warnings and errors unless `ADAMANTINE_LOG` sets a filter, and refuses to start when that is not a valid one:

```sh
ADAMANTINE_LOG=debug adamantine
```

## Dev Build Requires `--data`

A program from a local `cargo build` refuses to use the default data directory, so that testing leaves your sessions alone:

```text
You are running a dev build. Use --data/-d to specify a data directory.
```

```sh
./target/debug/admc --data ./dev-data --no-encrypt -m "hello"
```

To run it against your default data directory on purpose, set `ADAMANTINE_DEV_DEFAULT_DATA_DIR=1`; the one-time move of the old `libllm` data directory then applies to that build too.
