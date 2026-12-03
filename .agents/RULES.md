# RULES.md

The canonical source for this file is `.agents/RULES.md`. Both `CLAUDE.md` and `AGENTS.md` in the repo root are symlinks to it.

## What This Is

Adamantine Chat is a Rust chat client for the llama.cpp completions API: a GPUI desktop app (`adamantine`) and a headless CLI (`admc`), organized as a Cargo workspace under `crates/`. Read `README.md` for the user-facing overview and `.agents/STANDARDS.md` for crate roles, boundaries, and coding conventions. Domain vocabulary is in `CONTEXT.md`; durable decisions are in `docs/adr/`; the release procedure is in `docs/releasing.md`.

## Build and Test

`cargo xtask ci` is the one command for the full verification suite. It runs, in order and stopping at the first failure: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace --no-fail-fast`, `cargo test --workspace --doc` (nextest does not run doctests), and `cargo doc --workspace --no-deps`. The test step needs [cargo-nextest](https://nexte.st) installed; nextest runs every test in its own process and runs test binaries in parallel. CI runs the same suite on Linux (with GPUI's system libraries installed) for every push and PR to `nextgen` and `master`, plus release-mode builds of both binaries on macOS and Windows, and the same strict clippy on Windows, where code gated on `cfg(windows)` is compiled and `PathBuf` is 8 bytes larger, which tips `result_large_err` over its 128-byte limit. To run it from Linux, install the `x86_64-pc-windows-gnu` target and `mingw-w64`, then run `OPENSSL_NO_VENDOR=0 cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings` (`OPENSSL_NO_VENDOR=0` because the vendored OpenSSL has no system copy to link for that target).

Every step is teed live to your terminal and to a single timestamped log (`<tempdir>/adamantine-ci-<date>-<time>-<rand>.log`). The path is printed at the start (`xtask ci: logging to …`) and again on success. Re-running the suite just to see its output burns 1-to-5 minutes of CPU; re-read that log instead.

### Builds take time

`cargo xtask ci` typically takes 1 to 5+ minutes. A clean run produces no `error:` or `warning:` lines and exits 0.

**Controller agents (the main conversation):** back `cargo xtask ci` (and any long build) with `run_in_background: true`, then **end your turn**. Do not emit further tool calls or text until the completion notification fires. Do not poll, re-run, or start a second run while one is in flight; duplicate runs burn CPU and block on lock contention.

**Dispatched subagents:** do **not** background it. Run it synchronously in the foreground with `timeout: 600000` (Bash's maximum) and read the output inline. If it ends up backgrounded by accident, stop and report BLOCKED.

### Verifying results

Grep the log; do not `tail` it. Below, `<log>` is the printed path.

Tests passed when nextest's `Summary` line reports no failures and every doctest binary shows `0 failed` (some legitimately report `0 tests`):

```sh
grep -E "^ +Summary|^test result:" <log>
```

A failing test's full stdout and stderr are already in the log, printed under its `FAIL` line; do not re-run a narrower `cargo test -p ...` to see them again:

```sh
grep -A30 -E "^ +FAIL \[|^---- .* stdout ----" <log>
```

Clippy is clean when this is empty:

```sh
grep -E "^error|^warning:" <log>
```

Only re-run `cargo xtask ci` after editing code to fix a failure.

### Test suites

Integration tests in `crates/cli/tests/` link as one binary, `integration` (`crates/cli/tests/integration/main.rs`), so a change relinks one executable instead of fifteen. Its modules are `attachments`, `business_logic`, `cli`, `configuration`, `content`, `data_dir_migration`, `danger_subprocess`, `db_subcommand`, `file_summary`, `group_chats`, `import_subcommand`, `persistence`, `recover_subcommand`, `tokenization`, `world_books`; keep this list in sync, and add new CLI integration tests as modules there rather than as new files in `crates/cli/tests/`. Run one module with `cargo test -p adamantine-cli --test integration <module>::`. Shared helpers are in `crates/cli/tests/integration/common/mod.rs`, declared once in `main.rs`; modules reach it with `use crate::common;`. Fixtures shared with the app and GUI tests stay in `crates/cli/tests/fixtures/`.

The `attachments`, `cli`, `configuration`, `danger_subprocess`, `data_dir_migration`, `db_subcommand`, `group_chats`, `import_subcommand`, `recover_subcommand`, and `world_books` modules spawn the compiled `admc` binary via `common::client_bin()` to test the CLI contract end-to-end (exit codes, stderr/stdout split, env-var passkey, `--no-encrypt` data dirs). Use `.output()`, not `.status()`, so stderr is captured in failure messages. The `edit` regression test uses an `$EDITOR` mock on Unix. The `update` subcommand needs network access.

The app crate has five integration test binaries in `crates/app/tests/`: `askpass`, `import`, `remembered_device`, `sessions_store`, `writer_lock_process`. Keep this list in sync too.

The GUI crate has two integration test binaries. Keep this list in sync.

- `root_view` (`crates/gui/tests/root_view/main.rs`) drives the whole window through the root view under GPUI's headless test context (`gpui-pre` `test-support`, enabled as a dev-dependency) against a wiremock completions server. wiremock needs a tokio reactor that GPUI's test executor lacks, so each test owns a `tokio::runtime::Runtime` for the mock server and calls `cx.executor().allow_parking()` before awaiting a view task that waits on the GUI's own runtime.
- `crates/gui/tests/signal_quit.rs` spawns the compiled `adamantine` binary under `ZED_HEADLESS=1` to verify Unix signal handling, geometry saves and backup behavior. The process test runs on Linux and requires local Unix socket access.

Each GPUI test binary is expensive to link, so `root_view` stays one binary with a module per area. Its modules are `attachment_edits`, `attachments`, `backups`, `branching`, `chat`, `command_drawer`, `composer`, `composer_chips`, `condensing`, `import`, `library`, `messages`, `new_chat`, `os_sign_in`, `passkey`, `presets`, `rebuild`, `regex_rules`, `remembered_device`, `rendering`, `restore`, `settings`, `sidebar`, `slash_commands`, `startup`, `themes`, `update_notice`, `verify`, `window`, `world_books`; keep this list in sync, and add new root view tests to these modules, or as a new module there, rather than as new files in `crates/gui/tests/`. Run one module with `cargo test -p adamantine-gui --test root_view <module>::`. That filter matches substrings, so `chat::` also selects `new_chat`; `cargo nextest run -p adamantine-gui -E 'binary(root_view) & test(/^chat::/)'` selects only `chat`. Set-up and helpers that more than one module uses are in `crates/gui/tests/root_view/support.rs`, declared once in `main.rs`; modules reach them with `use crate::support::*;`. A helper that a single module uses stays in that module.

### OnceLock constraint

`config::set_data_dir()` uses `OnceLock` and can only be called once per process. Each integration-test binary is a separate process (the whole CLI suite is one binary), so the rule applies per-binary: the first call in a binary uses `.unwrap()`; subsequent calls in other tests of the same binary use `.ok()` to tolerate "already set". When in doubt, pass an explicit path through your call chain instead of relying on `data_dir()`.

## Commit messages

Keep commits to a single subject line: `type(scope): summary`. No body, no bullet points. If a change cannot be summarized in one line, split it into multiple commits.

## Agent skills

### Issue tracker

Issues and specs live as markdown files under `.scratch/<feature>/` in this repo. See `docs/agents/issue-tracker.md`.

### Triage labels

The five canonical triage roles use their default names (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `CONTEXT.md` at the repo root is the glossary and `docs/adr/` holds decisions. See `docs/agents/domain.md`.
