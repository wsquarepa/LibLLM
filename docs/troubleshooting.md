# Troubleshooting

## Cannot Connect To The API

Adamantine Chat expects a llama.cpp-compatible text completions server at the configured base URL. The default is `http://localhost:5001/v1`, and Adamantine Chat sends requests to `/v1/completions`.

Check:

- The server is running.
- The port and host match `--api-url`, `ADAMANTINE_API_URL`, or `api_url` in `config.toml`.
- The server supports `/v1/completions`, not only `/v1/chat/completions`.
- TLS settings are correct if you use HTTPS.

For a self-signed HTTPS server, use:

```sh
admc --tls-skip-verify -m "hello"
```

## Forgot Passkey

There is no passkey recovery. Without the passkey, encrypted data cannot be opened.

You can start over with a new data directory:

```sh
admc -d ./new-data --no-encrypt -m "hello"
```

If you intentionally want a fresh default profile, move the old default data directory out of the way first so you still have a copy.

## Sessions Appear Missing

Make sure you are using the same data directory and encryption mode as before:

```sh
admc -d ./project-data -m "hello"
admc -d ./project-data --no-encrypt -m "hello"
```

Encrypted sessions also require the same passkey.

## Plaintext And Encrypted Modes Are Mixed

Adamantine Chat rejects unsafe combinations:

- `--no-encrypt` on an encrypted data directory.
- `--passkey` on a plaintext data directory.
- Creating a new encrypted salt beside an existing database without `.salt`.

Use a different `--data` directory if you want a separate encryption mode.

## A Character, Persona, World Book, Or Session Is Stuck

Use `admc db` to inspect or repair rows directly:

```sh
admc db sql "SELECT id, name FROM personas;"
admc db sql "SELECT id, name FROM characters WHERE deleted_at IS NULL;"
admc db shell --write
```

Before making manual edits, create or verify a backup:

```sh
admc recover list
admc db dump backup.db
```

## Another Process Is Writing

A write command exits with code `4` when another process holds the data directory's writer lock. The stderr message names the directory and, when readable, the holder's pid:

```text
another process (pid 1234) is writing to /path/to/data
```

Wait for that process to finish or stop it before retrying. Read-only commands such as `db sql`, `db shell`, `db dump`, `search`, `recover list`, and `recover verify` remain available.

The lock is held on the empty file `<data_dir>/.lock`; its holder's pid is published atomically in `<data_dir>/.lock.pid`. Do not delete `.lock`: removing it can let two writers use different lock files. The OS releases the lock when a process exits, so a stale pid in the sidecar does not block a new writer.

## Database Schema Is Older Than This Build

A read-only command (`search`, `db dump`, and `db sql` or `db shell` without `--write`) exits with code `5` when the database was last written by an older build. Read-only commands hold no writer lock, so they never upgrade the schema. Run any writing `admc` command (for example `admc -d <dir> -m "hi"` or `admc import`) or open the desktop app once, then retry.

## Database Schema Is Newer Than This Build

The desktop app and `admc` refuse a database that a newer version wrote, with "update the app to open it", and leave it as it was. This happens after going back to an earlier version. Update to at least the version that last opened the database, or restore a backup made before that update with `admc recover restore <id>`.

## Update Problems

Check the installed version:

```sh
admc --version
```

Try updating a known channel:

```sh
admc update stable
admc update preview
```

For private repository access, set `GITHUB_TOKEN` or `GH_TOKEN`.

## Recover From A Backup

```sh
admc recover list
admc recover verify
admc recover restore <id>
```

This also works when `data.db` is missing or damaged. Keep the directory's `.salt` file: the keys of every encrypted backup are derived from it, so no encrypted backup opens without it.

For encrypted backups from an older passkey, use `--archived-passkey` or `ADAMANTINE_ARCHIVED_PASSKEY`.

## Debug Logs

Create a debug log for a run:

```sh
admc --debug ./adamantine-debug.log -m "hello"
admc -m "hello" --debug ./single-run.log
```

Set the log filter:

```sh
admc --debug ./adamantine-debug.log --log-filter debug -m "hello"
ADAMANTINE_LOG=info,adamantine_storage::db=debug admc --debug ./adamantine-debug.log -m "hello"
```

`admc` ignores `ADAMANTINE_LOG` unless `--debug` is set. The desktop app always honours it and writes its log to stderr, so start it from a terminal to see the log. Without it the desktop app logs only warnings and errors, and it refuses to start when `ADAMANTINE_LOG` is not valid Unicode or not a valid filter:

```sh
ADAMANTINE_LOG=debug adamantine
```

Clean up temporary logs:

```sh
admc --cleanup
```

## Dev Build Requires `--data`

A local development build may print:

```text
You are running a dev build. Use --data/-d to specify a data directory.
```

Run it with an explicit data directory:

```sh
./target/release/client --data ./dev-data -m "hello"
./target/debug/client --data ./dev-data --no-encrypt -m "hello"
```

To run a dev build against your real default data directory on purpose, set `ADAMANTINE_DEV_DEFAULT_DATA_DIR=1`; the one-time move of the old `libllm` data directory then applies to that build too.
