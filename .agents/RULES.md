# RULES.md

`CLAUDE.md` and `AGENTS.md` are symlinks to this file.

Adamantine Chat is a Rust chat client for the llama.cpp completions API: a GPUI desktop app (`adamantine`) and a headless CLI (`admc`) in a Cargo workspace under `crates/`. Design judgment the checks cannot make is in `.agents/STANDARDS.md`.

## Verify

Before building, read `BUILD.local.md` in the primary checkout if present. The first entry in `git worktree list --porcelain` identifies that checkout. Apply its build settings to every Cargo invocation, including delegated checks. Reuse one target directory per active worktree. Run focused checks during iteration and the full suite for final verification.

`cargo xtask ci` runs everything: repository rules (`cargo xtask lint`), fmt, clippy with `-D warnings`, nextest, doctests, rustdoc with `-D warnings`. It takes 1 to 5+ minutes and tees every step to one log whose path it prints first. Re-read that log instead of re-running:

- failures: `grep -A30 -E "^ +FAIL \[|^---- .* stdout ----|^error" <log>`
- results: `grep -E "^ +Summary|^test result:" <log>`

As the main conversation, run it with `run_in_background: true` and end your turn until it finishes; never start a second run while one is in flight. As a dispatched subagent, run it in the foreground with `timeout: 600000`.

Run one CLI integration module with `cargo test -p adamantine-cli --test integration <module>::`, one GUI module with `cargo nextest run -p adamantine-gui -E 'binary(root_view) & test(/^<module>::/)'`. `cfg(windows)` code is only linted by `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings` (needs that target and `mingw-w64`).

## Commits

One subject line, `type(scope): summary`, no body. Split a change that needs more.

## Issue tracker

Specs and tickets are markdown under `.scratch/<feature>/`: see `docs/agents/issue-tracker.md` and `docs/agents/triage-labels.md`.
