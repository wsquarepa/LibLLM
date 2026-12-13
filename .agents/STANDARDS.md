# Standards

Judgment calls that `cargo xtask ci` cannot check. The crate graph, manifest conventions, where unsafe code and globals may live, module naming and the test-binary layout are enforced by `xtask/src/lint.rs`; formatting and lint policy by `rustfmt.toml`, `clippy.toml` and the root `Cargo.toml`. A rule here that becomes checkable moves into one of those and leaves this file.

## Where code goes

- `adamantine-core`: the domain model and pure logic. It may load user data from explicit `&Path` arguments.
- `adamantine-config`: the process boundary for configuration: data-directory resolution and `config.toml`. A change to the file goes through `adamantine_config::edit` (or `edit_at`), which holds the write lock from read to write, never `load` then `save`.
- `adamantine-storage`: SQLCipher access, SQL migrations, repositories, search. A new migration adds its undo step to `db::migrations::rewind::rewind_schema` (`test-support`).
- `adamantine-protocol`: the llama.cpp HTTP client, tokenizer, summarization.
- `adamantine-backup`: snapshots, diff chains, retention, rekey, and its own index-format migrations.
- `adamantine-diagnostics`: tracing setup, log files, the `--timings` report, startup sysinfo.
- `adamantine-app`: every operation both front ends share: prompt assembly, sessions, probes, imports, backups. When `admc` and the desktop app would both need it, it lives here.
- `adamantine-cli` and `adamantine-gui`: argument parsing and terminal I/O, or views that render app state and turn input into app calls. No business logic.

A new crate needs a distinct dependency set or a stable domain concept, never just a file move. `lib.rs` holds the crate's docs and bare `pub mod` lists; do not re-export to shorten paths, since the full path names the owning module.

## Interfaces

- Judge a module by the width of its interface, not its length: a large module behind a small interface is fine; many unrelated entry points must be split.
- Private by default. `pub(crate)` across modules, `pub` only when another workspace crate uses it. Nothing is published, so `pub` carries no stability promise.
- Make invalid states unrepresentable: enums, newtypes, validated constructors. No boolean flag parameters that switch behavior; split the function or name the variants.
- A trait needs several implementations, or one plus a test double for something a unit test cannot run. Otherwise use the concrete type.
- Group a state struct's fields by borrow pattern: when a change must borrow one concern mutably while reading another, that failing borrow marks the substruct.

## Errors

- Library crates return `thiserror` enums named `<Domain>Error` after the subsystem, with `#[source]` chains.
- `Option` means expected absence, never a failure with its context dropped. Never discard an error silently or replace it with a generic message.
- A production `expect` needs `#[expect(clippy::expect_used, reason = "...")]` naming the structural invariant; panics are for bugs only. Test-only helper files outside `#[cfg(test)]` carry the same attribute (file-level `#![expect]` when the whole file is helpers).
- Fallible cleanup gets an explicit `close`/`finish`/`commit` returning `Result`, never only a destructor.

## State and concurrency

- Configuration is typed and passed explicitly; raw environment and CLI strings stay in `adamantine-config` and the binaries.
- A process global (a `static` holding state that changes while the process runs) is allowed only where the thing it guards is process-wide: config (data-directory override, write lock), diagnostics (subscriber state), the rustls crypto provider install, the SQLCipher log suppression, and state compiled only for tests (the export holds, the kill-point recording, the highlighter construction count). `SANCTIONED_GLOBALS` in `xtask/src/lint.rs` lists each file with its reason. A `static` of constant data, such as a lazily built syntax table or a `WorkSlot` descriptor whose running work lives in `AppView`, is not a global. The GUI's `main` replaces the panic hook once (`panic_hook::install`) so a markdown panic cannot print a private message.
- Each binary owns its tokio runtime. In the GUI, application futures run through `tokio_bridge::spawn` or `spawn_blocking`; never block the GPUI foreground. Work that must not delay quitting (the close backup) runs on `cx.background_executor()` and holds the guard on what it writes.
- Never block inside async code. Pass cancellation and shutdown explicitly.

## Logging

`tracing` with structured fields, never values formatted into the message. Levels: `TRACE` per frame or keystroke, `DEBUG` state transitions and individual repository operations, `INFO` one line per user-visible event (`admc` logs `info` by default, so nothing per row), `WARN` retries and degraded fallbacks, `ERROR` unrecoverable. Time blocks with an entered `info_span!` or `adamantine_core::timed_result!` so the `--timings` report sees them. Never log secrets, passkeys, message bodies or full request payloads.

## Unsafe code

An OS re-authentication shell (the only place unsafe code is allowed) exposes only an `OsAuthenticator`, and the mapping of the OS's answer lives in a safe sibling module tested on every platform.

## Dependencies

Add a dependency only when it replaces non-trivial code; check its license, maintenance and transitive cost, and turn off default features that pull in runtimes, TLS or OS support you do not use.

## Tests

- Test at the boundary being protected: unit tests beside private logic, `tests/` for public API, subprocess tests through `common::client_bin()` for the CLI contract (exit codes, stdout/stderr split, environment), golden tests for parsers, migrations, importers and exporters.
- Deterministic and isolated: temporary directories, `wiremock` for HTTP, no network.
- Name a test after the behavior it proves.

## Documentation

Rustdoc goes on anything whose behavior the signature does not show, and always on fallible functions (their errors) and functions that can panic on caller input. Prose that a change invalidates is corrected in the same change.
