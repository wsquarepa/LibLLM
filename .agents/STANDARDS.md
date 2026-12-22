# Standards

Judgment calls that `cargo xtask ci` cannot check. A rule here that becomes checkable moves into `xtask/src/lint.rs`, a lint or a test and leaves this file.

## Where code goes

- `adamantine-core`: the domain model and pure logic. It reads user data only from explicit `&Path` arguments.
- `adamantine-config`: the process boundary for configuration: data-directory resolution and `config.toml`. A change to the file goes through `adamantine_config::edit_at`, which holds the write lock from read to write, never `load` then `save`.
- `adamantine-storage`: SQLCipher access, SQL migrations, repositories, search.
- `adamantine-protocol`: the llama.cpp HTTP client, tokenizer, summarization.
- `adamantine-backup`: snapshots, diff chains, retention, rekey, and its own index-format migrations.
- `adamantine-diagnostics`: tracing setup, log files, the `--timings` report, startup sysinfo.
- `adamantine-app`: every operation both front ends share: prompt assembly, sessions, probes, imports, backups. When `admc` and the desktop app would both need it, it lives here.
- `adamantine-cli` and `adamantine-gui`: argument parsing and terminal I/O, or views that render app state and turn input into app calls. No business logic.

A new crate needs a distinct dependency set or a stable domain concept, never just a file move. `lib.rs` holds the crate's docs and `pub mod` lists. Re-export only what the crate's `error` module defines: a full path names the owning module.

## Interface

An element earns its place only if the user can act on it or it tells them something the screen does not already show. A choice fixed at creation gets no control or label afterwards.

## Interfaces

- Judge a module by the width of its interface, not its length: a large module behind a small interface is fine; many unrelated entry points must be split.
- `pub(crate)` across modules, `pub` only when another workspace crate uses it. Nothing is published, so `pub` carries no stability promise.
- Make invalid states unrepresentable: enums, newtypes, validated constructors. No boolean flag parameters that switch behavior; split the function or name the variants.
- A trait needs several implementations, or one plus a test double for something a unit test cannot run. Otherwise use the concrete type.
- Group a state struct's fields by borrow pattern: when a change must borrow one concern mutably while reading another, that failing borrow marks the substruct.

## Errors

- Library crates return `thiserror` enums named `<Domain>Error` after the subsystem, with `#[source]` chains.
- `Option` means expected absence, never a failure with its context dropped. Never discard an error silently or replace it with a generic message.
- Panics are for bugs only: the `reason` of a production `#[expect(clippy::expect_used)]` names the structural invariant.
- Fallible cleanup gets an explicit `close`/`finish`/`commit` returning `Result`, never only a destructor.

## State and concurrency

- Configuration is typed and passed explicitly; raw environment and CLI strings stay in `adamantine-config` and the binaries.
- A `static` holding state is for what is process-wide by nature. Pass anything else explicitly rather than adding its file to `SANCTIONED_GLOBALS` in `xtask/src/lint.rs`.
- Never block inside async code. In the GUI, application futures run through `tokio_bridge::spawn` or `spawn_blocking`; never block the GPUI foreground. Work that must not delay quitting (the close backup) runs on `cx.background_executor()` and holds the guard on what it writes.

## Logging

`tracing` with structured fields, never values formatted into the message. Levels: `TRACE` per frame or keystroke, `DEBUG` state transitions and individual repository operations, `INFO` one line per user-visible event (`admc` logs `info` by default, so nothing per row), `WARN` retries and degraded fallbacks, `ERROR` unrecoverable. Time blocks with an entered `info_span!` or `adamantine_core::timed_result!` so the `--timings` report sees them. Never log secrets, passkeys, message bodies or full request payloads.

## Unsafe code

An OS re-authentication shell exposes only an `OsAuthenticator`, and the mapping of the OS's answer lives in a safe sibling module tested on every platform.

## Dependencies

Add a dependency only when it replaces non-trivial code; check its license, maintenance and transitive cost, and turn off default features that pull in runtimes, TLS or OS support you do not use.

## Tests

- Test at the boundary being protected: unit tests beside private logic, `tests/` for public API, subprocess tests through `common::client_bin()` for the CLI contract (exit codes, stdout/stderr split, environment), golden tests for parsers, migrations, importers and exporters.
- Use temporary directories: `adamantine_config::data_dir()` falls back to the user's real one, also in test builds.
- `wiremock` for HTTP, never the network. Name a test after the behavior it proves.

## Documentation

Rustdoc goes on anything whose behavior the signature does not show, and always on fallible functions (their errors) and functions that can panic on caller input. Prose that a change invalidates is corrected in the same change.
