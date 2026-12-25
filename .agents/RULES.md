# RULES.md

`CLAUDE.md` and `AGENTS.md` are symlinks to this file.

Adamantine Chat is a Rust chat client for the llama.cpp completions API: a GPUI desktop app (`adamantine`) and a headless CLI (`admc`) in a Cargo workspace under `crates/`. Design judgment the checks cannot make is in `.agents/STANDARDS.md`.

## Verify

Before building, read `BUILD.local.md` in the primary checkout if present (the first entry in `git worktree list --porcelain`) and apply its settings to every Cargo invocation, including delegated checks.

Run focused checks while you work and `cargo xtask ci` for final verification: repository rules (`cargo xtask lint`), fmt, clippy, rustdoc, nextest, doctests. It takes 1 to 5+ minutes and tees every step to one log whose path it prints first. Re-read that log instead of re-running:

- failures: `grep -A30 -E "^ +FAIL \[|^---- .* stdout ----|^error" <log>`
- results: `grep -E "^ +Summary|^test result:" <log>`
- time per step: `grep -E "^=====|^step took" <log>`

Start it only on a commit you have finished reviewing yourself; after a failed step, get that step or test passing on its own before starting it again. As the main conversation, run it with `run_in_background: true` and end your turn until it finishes; never start a second run while one is in flight. As a dispatched subagent, run it in the foreground with `timeout: 600000`.

Run one CLI integration module with `cargo test --workspace --test integration <module>::`, one GUI module with `cargo nextest run --workspace --test root_view -E 'test(/^<module>::/)'`. For these two crates, `-p` resolves other dependency features than `cargo xtask ci` and builds GPUI, reqwest and others a second time; `-E` alone narrows what runs, not what is built. `cfg(windows)` code is only linted by `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings` (needs that target and `mingw-w64`).

## Commits

One subject line, `type(scope): summary`, no body. Split a change that needs more.

## Issue tracker

Specs and tickets are markdown under `.scratch/<feature>/`: see `docs/agents/issue-tracker.md` and `docs/agents/triage-labels.md`.
