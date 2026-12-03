# Rust Codebase Standards

This document defines how this repository is organized and maintained. It
describes the actual conventions of this codebase and its target state. Where
`.agents/RULES.md` documents operational detail (build commands, test layout),
RULES.md is authoritative and this document defers to it. Domain vocabulary is
in `CONTEXT.md` and durable decisions are recorded in `docs/adr/`.

## Source Basis

Informed by public Rust guidance:

- [Cargo package layout](https://doc.rust-lang.org/cargo/guide/project-layout.html)
- [Cargo workspaces](https://doc.rust-lang.org/cargo/reference/workspaces.html)
- [Cargo targets and tests](https://doc.rust-lang.org/cargo/reference/cargo-targets.html)
- [The Rust Book: packages and crates](https://doc.rust-lang.org/book/ch07-01-packages-and-crates.html)
- [The Rust Reference: crates and source files](https://doc.rust-lang.org/reference/crates-and-source-files.html)
- [The Rust Style Guide](https://doc.rust-lang.org/style-guide/)
- [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/)
- [Clippy documentation](https://doc.rust-lang.org/clippy/)
- [The Rust Reference: unsafety](https://doc.rust-lang.org/reference/unsafety.html)

Project exemplars with comparable structure:

- [rust-analyzer](https://github.com/rust-lang/rust-analyzer): large workspace, explicit API-boundary crates, `xtask`, architecture invariants.
- [Cargo](https://github.com/rust-lang/cargo): workspace dependencies, workspace lints, domain crates, thin binary target.
- [ripgrep](https://github.com/BurntSushi/ripgrep): command-line binary backed by focused reusable crates.

## Organizing Principles

The codebase optimizes for discoverability, local reasoning, and stable
boundaries. A contributor should be able to answer these questions quickly:

- What crate owns this behavior?
- What module owns this type or function?
- Is this API public, crate-internal, or private implementation detail?
- Which tests prove the behavior?
- Which command verifies the change? (Answer: `cargo xtask ci`.)

Code is organized around stable concepts, not incidental technical tasks.
The crates are a domain crate, a storage crate, a protocol crate, a config
crate, a diagnostics crate, a headless application crate, a CLI
crate, a GUI crate, and a backup crate. A broad `utils`, `common`,
`helpers`, or `misc` crate or module is not acceptable.

Default to private implementation details. Expose only the smallest API needed
by the next layer. Use `pub(crate)` (or `pub(super)`) for
cross-module internals and `pub` only when another workspace crate uses the
item. No crate is published: `pub` means "used by another workspace crate",
nothing more, and there is no semver or API-stability obligation to preserve.

## Workspace Layout

This is a Cargo workspace. The root `Cargo.toml` holds shared metadata,
dependency versions, lint policy, and membership.

Actual layout:

```text
.
├── Cargo.toml
├── Cargo.lock
├── README.md
├── CONTEXT.md          # domain glossary
├── rustfmt.toml
├── clippy.toml         # test-code exemption for unwrap_used / expect_used
├── install.sh
├── packaging/          # desktop packaging: linux, macos, aur, appimage, icons
├── AGENTS.md -> .agents/RULES.md
├── CLAUDE.md -> .agents/RULES.md
├── .agents/
│   ├── RULES.md        # agent operational guide (authoritative for build/test)
│   └── STANDARDS.md    # this document
├── docs/               # user docs (cli, configuration, install, troubleshooting, usage), releasing, adr/, agents/
├── crates/
│   ├── core/           # adamantine-core
│   ├── config/         # adamantine-config
│   ├── storage/        # adamantine-storage
│   ├── protocol/       # adamantine-protocol
│   ├── diagnostics/    # adamantine-diagnostics
│   ├── app/            # adamantine-app
│   ├── cli/            # adamantine-cli (produces the `admc` binary)
│   ├── gui/            # adamantine-gui (produces the `adamantine` binary)
│   └── backup/         # adamantine-backup
└── xtask/              # repository automation: ci, release
```

Workspace members live under `crates/<name>/`. `xtask/` owns repository
automation that would otherwise become shell scripts: the CI suite, release
version bumps.

The root `Cargo.toml` is authoritative for:

- `[workspace]` membership and resolver.
- `[workspace.package]` shared version and edition.
- `[workspace.dependencies]` shared dependency versions.
- `[workspace.lints]` shared lint policy (`unsafe_code = "deny"`,
  `unsafe_op_in_unsafe_fn = "deny"`, `clippy::allow_attributes = "deny"`,
  `clippy::unwrap_used = "warn"`, `clippy::expect_used = "warn"`).

Member crates inherit workspace metadata and dependency versions. They declare
only crate-specific features, targets, and dependencies.

There is no `test-support` crate. Test support is a cargo *feature*
(`test-support`) on `adamantine-core`, `adamantine-config`,
`adamantine-storage` and `adamantine-backup`. Storage's carries
`db::migrations::rewind::rewind_schema`, the one place a test turns a current
database back into an older schema; a new migration adds its undo step there. There is no proc-macro crate.

## Crate Boundaries

Crate boundaries reflect architecture boundaries.

Crate roles:

- `adamantine-core` (`crates/core`): pure domain: session tree, character,
  persona, world-info, presets, file-ingestion pipeline, crypto, config
  *types*. No database access, no network I/O, no async runtime, and no
  process-global state. Loading user data (character cards, presets, salts)
  from explicit `&Path` arguments is permitted; this crate is the data-model
  layer, not a no-filesystem layer. Logging/diagnostics *infrastructure*
  (subscriber setup, global state, sysinfo collection) does not belong here.
- `adamantine-storage` (`crates/storage`): SQLCipher database access, migrations,
  repositories, FTS search.
- `adamantine-protocol` (`crates/protocol`): llama.cpp HTTP API client, tokenizer,
  summarization orchestration.
- `adamantine-config` (`crates/config`): process-boundary config: data-directory
  resolution, `config.toml` load/save. Config types live in core; the
  functions that touch the process environment live here.
- `adamantine-diagnostics` (`crates/diagnostics`): diagnostics infrastructure:
  tracing-subscriber setup for both binaries (`admc`'s debug-log file and the
  desktop app's stderr log), the sanctioned diagnostics global state, log-file
  management, the `--timings` report, and the startup banner's sysinfo
  collection. The `timed_result!` macro stays in `adamantine-core` because core
  itself uses it.
- `adamantine-app` (`crates/app`): headless application layer called by the CLI
  and the desktop app. Owns prompt assembly, runtime configuration, backend probes,
  session operations, and `FileSummarizer` orchestration. No UI or terminal
  dependencies, with one recorded exception: `os_reauth::PromptOwner::Terminal`
  has the Windows Hello shell look up `admc`'s console or foreground window to
  own its prompt. That lookup is an `unsafe fn`, and unsafe code is confined to
  the OS re-authentication shells (see Unsafe Code), so it cannot move to the
  CLI; the app crate learns only that its caller runs in a terminal. Depends on
  core, config, storage, protocol, and backup.
- `adamantine-cli` (`crates/cli`): argument parsing, command dispatch, subcommands,
  startup orchestration, exit-code mapping. Produces the `admc` binary via an
  explicit `[[bin]]` target (the binary name differs from the package name).
- `adamantine-gui` (`crates/gui`): the GPUI desktop app, producing the `adamantine` binary via
  an explicit `[[bin]]` target. Views only: it renders state from `adamantine-app` and turns
  input into application calls, with no business logic. Depends on `gpui-component` and the
  `gpui-pre` snapshot at exact `=` pins (see ADR-0006), and on `gpui-base`, `syntect` and
  `two-face` at the exact versions `gpui-component` resolves, because the app owns the
  incremental code-block highlighter built on them (see ADR-0017). Owns the tokio runtime that
  application futures run on (`tokio_bridge`).
- `adamantine-backup` (`crates/backup`): backup and recovery library: snapshots,
  diff chains, retention, rekey, its own index-format migrations (distinct
  from storage's SQL migrations).

Dependencies flow inward, with no umbrella or facade crate:

```text
cli -> app -> storage / protocol / config / backup -> core
gui -> app -> storage / protocol / config / backup -> core
cli -> diagnostics -> core
gui -> diagnostics -> core
```

Core never depends on an outer crate. Outer crates depend on the concrete
library crates directly.

All workspace library crates use the `adamantine-` package-name prefix.

Create a new crate when a component has a distinct dependency set, needs an
independent public API boundary, compiles or tests better in isolation, or maps
to a stable domain concept. Do not create a crate only to move files around.

## Package and Target Placement

Follow Cargo target conventions:

- `src/lib.rs`: library crate root.
- `src/main.rs`: binary crate root. In this repo the binaries are
  `crates/cli/src/main.rs` (`admc`), a thin shim over `adamantine_cli::app::run()`, and
  `crates/gui/src/main.rs` (`adamantine`), which opens the main window through
  `adamantine_gui::startup`.
- `tests/*.rs`: integration test crates, per member crate.
- `examples/*.rs`: compileable examples.

Real behavior lives in library code. The binary parses process inputs,
initializes infrastructure, calls library code, and translates success or
failure into process output and exit status.

## Module Layout

Every source file is a module, and the crate root defines the module tree. Keep
module structure deliberate and shallow.

Module rules:

- `lib.rs` contains crate-level docs and module declarations, not substantial
  implementation logic. Bare `pub mod` lists are the convention: an item's
  full path (`adamantine_core::group_chat::GroupChat`) names the module that owns
  it, which is exactly the discoverability this document optimizes for. Do not
  add re-exports to shorten paths. A re-export earns its place only when it
  hides a module that is an implementation detail of its parent.
- Judge a module by the width of its interface, not by its line count or by
  counting "responsibilities". A large module behind a small, well-named
  interface is a deep module and is fine. A module whose interface exposes
  many unrelated entry points must be split, even when it is short.
- A module with one principal type lives in `name.rs`. A module with several
  collaborators lives as a `name/` directory with a `name/mod.rs` root. This
  repo uses the `mod.rs` convention throughout (`db/mod.rs`, `cli/mod.rs`,
  `files/mod.rs`); follow it for new directories. It is a
  consistency choice, not a design principle.
- Keep child modules private by default.

Central mutable state is grouped by borrow pattern. Rust borrows whole fields,
so a method that mutates one concern of a flat state struct holds `&mut` over
everything, and helpers end up taking a dozen loose parameters to get around
it. Group fields into a substruct when a change needs to borrow one concern
mutably while reading another; the borrow that fails tells you where the seam
goes.

## Naming

Use Rust naming conventions consistently:

- Package names: `kebab-case` with the `adamantine-` prefix for workspace
  libraries.
- Rust crate identifiers, modules, functions, methods, and variables:
  `snake_case`.
- Types, traits, and enum variants: `UpperCamelCase`.
- Constants and statics: `SCREAMING_SNAKE_CASE`.
- Macros: `snake_case!`.
- Lifetimes: short lowercase names such as `'a`, or a descriptive name when
  the lifetime has domain meaning.

Use standard method names: `new`, `with_<detail>`, `from_<source>`, and
`as_*`/`to_*`/`into_*` per Rust conversion conventions.

Error types are named `<Domain>Error` after the subsystem that produces them —
`DbError`, `ApiError`, `BackupError`, `FileError`, `CryptoError`,
`CharacterError` — not verb-object phrases. Keep error names stable and
specific.

Avoid all-caps acronyms in type names. Prefer `HttpClient` and `SqlStore` over
`HTTPClient` and `SQLStore`.

## Public API Design

Public APIs should be small, typed, documented, and hard to misuse.

Rules:

- Make invalid states unrepresentable with enums, newtypes, and validated
  constructors.
- Prefer explicit domain types over strings, booleans, tuples, or loose maps.
- Avoid boolean flag parameters that switch behavior. Split the function or use
  an enum with named variants.
- Mutation through `&mut` is the idiomatic default for state-carrying types
  such as `App`; the signature makes the side effect visible. Hidden mutation
  is what to avoid: interior mutability, globals, or a `&self` method that
  changes observable state.
- Prefer concrete types in internal APIs. Use generics, trait objects, or
  `impl Trait` only when they buy real API flexibility or caller ergonomics.
- Keep trait definitions at real abstraction boundaries. Many implementations
  behind one dispatch point (e.g. dialogs behind a handler trait) is a real
  boundary, and so is one production implementation plus a test double when
  the real thing cannot run in a unit test. A trait with one implementation
  and no test double is not.
- If a trait may be used as a trait object, design it for object safety from
  the start.

## Error Handling

Use explicit, typed, contextual errors.

Rules:

- Return `Result<T, E>` for recoverable failures.
- Use `Option<T>` only for expected absence, not for failure with lost context.
- Library crates expose specific `thiserror` enums with `#[source]` chaining
  and a `pub type Result<T>` alias. The binary crates (`adamantine-cli` for
  `admc`, `adamantine-gui` for `adamantine`) may use `anyhow::Result` at the
  process boundary.
- Include enough context to debug failures: operation, path or identifier,
  external request parameters where safe, status codes, and response bodies
  when relevant.
- Do not silently ignore errors. Either handle them deliberately or return
  them.
- Do not catch broad errors and replace them with generic messages.
- `clippy::unwrap_used` and `clippy::expect_used` are enabled workspace-wide
  and CI runs with `-D warnings`. A production `unwrap` or `expect` needs an
  `#[expect(clippy::expect_used, reason = "...")]` whose reason states the
  structurally guaranteed invariant; prefer `expect` with a message over a
  bare `unwrap` so the panic names the invariant too. `#[test]` functions and
  `#[cfg(test)]` modules are exempt via `clippy.toml` (`allow-unwrap-in-tests`,
  `allow-expect-in-tests`); a plain helper function inside an integration-test
  binary is not, and carries the same attribute (file-level `#![expect]` when
  the whole file is helpers).
- Panics are for bugs, violated invariants, and unrecoverable programmer
  errors, not normal user or environment failures.
- Destructors must not be the only place where fallible cleanup happens.
  Provide an explicit `close`, `finish`, `flush`, or `commit` method that
  returns a `Result`.

For external services, centralize retry policy. Retry only operations that are
safe to retry, log each retry with structured fields, and return the last error
with full context when retries are exhausted.

## Configuration and State

Configuration is parsed once, validated once, and passed explicitly.

Rules:

- Represent configuration as typed structs (`Config` and friends in
  `adamantine-core::config`).
- Keep raw environment variables, CLI strings, and config-file syntax at the
  process boundary (`adamantine-config` and `adamantine-cli`).
- Convert raw inputs into validated domain types before they reach core logic.
- Do not read environment variables deep inside library code.
- Avoid global mutable state. The sanctioned exceptions are: the
  `OnceLock`-based data-directory override in `adamantine-config`, which confines
  process-global path state to the process-boundary crate (see RULES.md for
  its per-process test constraints); the config write lock in
  `adamantine-config`, which every `config.toml` write takes from its read to
  its write, so a change to the file's settings goes through
  `adamantine_config::edit` (or `edit_at`) rather than `load` then `save`; and the `OnceLock`-based subscriber and
  init state in `adamantine-diagnostics`, which confines tracing initialization to
  the diagnostics crate. The desktop app's `main` also replaces the process
  panic hook once, through `adamantine_gui::panic_hook::install`, so that a
  markdown parser panic's message, which can quote a private message, never
  reaches stderr; that is std's own process state set at the process boundary,
  not a global of ours. Core must hold no process-global state.
- Keep pure domain functions free of I/O, time, randomness, logging, and
  process state. Data-loading functions in core take explicit `&Path` inputs.

## Async and Concurrency

Concurrency policy belongs at orchestration boundaries.

Rules:

- Each binary crate owns its runtime initialization (tokio): `adamantine-cli` for `admc`, and
  `adamantine-gui` for `adamantine`, where the runtime is a GPUI global
  created by `adamantine_gui::tokio_bridge::init`; application futures run on it through
  `tokio_bridge::spawn` (ADR-0006).
- `adamantine-core` has no async runtime dependency at all.
- Spawn tasks only in orchestration code (`adamantine-app`, `adamantine-cli`), in a
  component explicitly responsible for background work (e.g. the
  `FileSummarizer`), or, in the GUI, through `tokio_bridge::spawn` and
  `tokio_bridge::spawn_blocking`, whose futures a GPUI task awaits. Never block
  the GPUI foreground on application work.
- The GPUI background executor (`cx.background_executor().spawn`) is the place for
  blocking work that must not delay quitting, such as the close backup. Dropping
  the tokio runtime waits for its blocking tasks, while GPUI can quit with a
  background task still running. Such work owns the guard on whatever it writes
  (the close backup shares ownership of the writer lock), so the guard lasts as
  long as the work can write. Other blocking application calls go through
  `tokio_bridge::spawn_blocking`.
- `tokio_bridge` also carries the quit-signal stream. On Unix,
  `tokio_bridge::quit_signals` listens for SIGTERM and SIGINT on the runtime,
  because tokio's signal listeners need it, and returns a channel that a GPUI
  task drains.
- Pass cancellation, timeout, and shutdown signals explicitly.
- Do not block inside async code. Use the runtime's blocking facilities for
  unavoidable blocking work.
- Protect shared mutable state behind the narrowest synchronization primitive
  that matches the access pattern.
- Prefer message passing or ownership transfer when it makes state changes
  easier to reason about.

## Observability

Use structured diagnostics via `tracing`. Pick levels by this rubric:

- `TRACE`: per-frame or per-keystroke events (render, input, layout).
- `DEBUG`: state transitions, config reads, background task lifecycle, and
  individual repository operations (`db.session.list`,
  `db.dismissed_template.lookup`).
- `INFO`: one line per user-visible event: migrations, API request summaries,
  startup and shutdown. `admc`'s default filter is `info`, so anything emitted
  per row or per query belongs at `DEBUG`.
- `WARN`: retries, degraded fallbacks, recoverable problems.
- `ERROR`: unrecoverable failures.

`admc`'s default filter is `info` and the desktop app's is `warn`. Users override
it via `--log-filter <DIRECTIVE>` (requires `--debug`) or `ADAMANTINE_LOG`
(ignored by `admc` unless `--debug` is set; the desktop app always honours it,
logs to stderr, and refuses to start when the value is not valid Unicode or not
a valid filter), both taking `env_logger`-style directives such as
`info,adamantine_storage::db=debug`.

Rules:

- Libraries use `tracing`, not `println!`.
- The CLI writes intentional user output to stdout and diagnostics to stderr.
- Log dynamic values as fields, not by formatting them into the message string.
- For timed blocks, use `tracing::info_span!("name", field = value).entered()`
  or `adamantine_core::timed_result!` (which records `elapsed_ms` and
  `result=ok|error` automatically) so span close feeds the `--timings` report;
  do not write elapsed fields manually.
- The debug-log target column strips workspace-crate prefixes via
  `STRIP_PREFIXES` in `crates/diagnostics/src/format.rs`; update that list
  when adding or renaming a workspace crate.

Do not log secrets, passphrases, tokens, private message bodies, or full
request payloads unless the payload is explicitly non-sensitive and the
diagnostic mode requires it.

## Unsafe Code

Unsafe code is denied workspace-wide (`[workspace.lints.rust] unsafe_code =
"deny"`). Do not introduce it. The sanctioned exception is a platform OS
re-authentication shell under `crates/app/src/os_reauth/` whose binding exposes
only `unsafe fn`s (today `local_authentication.rs`, the macOS
LocalAuthentication shell over `objc2-local-authentication`, and
`windows_hello.rs`, the Windows Hello shell over the `windows` crate, whose
window-owned interop and window lookups are `unsafe fn`s): its cfg-gated
module declaration carries `#[expect(unsafe_code, reason = "...")]`, every
`unsafe` block states its invariant in a `// SAFETY:` comment, the module
exposes only an `OsAuthenticator` implementation, and the mapping of the OS's
answer lives in a safe sibling module tested on every platform. The lint is
`deny`, not `forbid`, so the restriction to those shells is enforced by review,
not by the compiler: review checks for any new
`#[expect(unsafe_code)]` outside `crates/app/src/os_reauth/`. Any other
unsafe code is a deliberate maintainer decision, never something to do in
passing.

## Formatting and Lints

Formatting is automated, not debated.

Rules:

- `rustfmt` with the minimal repo config (`rustfmt.toml`: edition 2024,
  `max_width = 100`).
- Keep imports at the top of the file and let `rustfmt` organize them.
- Workspace lint configuration in the root `Cargo.toml`; every crate inherits
  it via `[lints] workspace = true`. Settings that need a config file (the
  test exemption for `unwrap_used` and `expect_used`) live in `clippy.toml`.
- Every rule in this document is either enforced by a lint or labelled
  advisory. Unenforced "must" rules drift, and a stated contract the code does
  not honor is worse than none.
- Clippy warnings are defects: the CI gate is `-D warnings` across the
  workspace and all targets.
- Never suppress warnings with `#[allow(...)]`, because `clippy::allow_attributes`
  is denied workspace-wide. Instead, fix the code. The only sanctioned
  mechanism for a documented structural false-positive is
  `#[expect(lint, reason = "...")]`, which self-verifies: if the warning stops
  firing, `expect` itself warns. Dead code is deleted, unused imports and
  variables removed, unreachable branches restructured; `RUSTFLAGS=-Awarnings`
  and `#![allow(...)]` are equally forbidden.

Verification is one command:

```sh
cargo xtask ci
```

It runs, stopping at the first failure: `cargo fmt --all --check`, `cargo
clippy --workspace --all-targets -- -D warnings`, `cargo nextest run
--workspace --no-fail-fast`, `cargo test --workspace --doc`, and `cargo doc
--workspace --no-deps`. Output is teed to a timestamped
log; read the log rather than re-running (see RULES.md "Build and Test").

## Dependencies

Dependencies are centralized, intentional, and visible.

Rules:

- Define shared versions in `[workspace.dependencies]`.
- Use `dependency.workspace = true` in member crates.
- Disable default features when a dependency's defaults pull in unnecessary
  runtime, TLS, OS, or serialization support (as done for `reqwest`,
  `minijinja`, `rustls`, `tracing-subscriber`).
- A crate's dependency list is part of its architecture contract: `adamantine-core`
  must not grow dependencies that imply infrastructure concerns (runtimes,
  HTTP, database drivers, system introspection).
- Prefer established crates with active maintenance, clear licensing, and small
  transitive dependency cost.
- Keep dev-only tools and fixtures in `dev-dependencies`; optional test
  machinery behind the `test-support` feature.
- Avoid adding dependencies for trivial code.
- Audit new dependencies for license, maintenance, security posture, feature
  flags, and public API leakage before adoption.

## Tests

Testing matches the boundary being protected. The authoritative test-suite
layout (file list, subprocess pattern, `OnceLock` constraint) is in RULES.md;
keep that list in sync when adding test binaries.

Use:

- Unit tests beside private logic (`#[cfg(test)]` modules) for edge cases and
  invariants.
- Integration tests under each crate's `tests/` for public API and process
  contracts.
- Subprocess tests (spawning the compiled `admc` binary via
  `common::client_bin()`) for CLI behavior: exit codes, stdout/stderr
  separation, environment handling, multi-process safety.
- Data-driven or golden tests for parsers, formatters, migrations, importers,
  and exporters (e.g. the cross-version migration tests in
  `crates/storage/src/db/migrations/mod.rs`).

Rules:

- Test names describe the behavior being proved.
- Tests are deterministic and isolated; use temporary directories for
  filesystem tests and `wiremock` for HTTP.
- No network access in normal test runs (the `update` subcommand is
  deliberately untested at the subprocess level for this reason).
- Shared integration-test helpers live in `tests/common/mod.rs`, with
  `#[expect(dead_code, reason = "...")]` on the per-binary `mod common;`
  declaration.
- Prefer testing public behavior over internal implementation details.

## Documentation

Documentation lives as close as possible to the API it explains.

Rules:

- `lib.rs` explains the crate's purpose and its architectural contract.
- Rustdoc on public items is advisory: `missing_docs` is not enabled, and
  `adamantine-core` alone has several hundred undocumented public items. Write
  rustdoc for anything whose behavior is not obvious from its signature, and
  always for fallible functions (the error conditions) and for functions that
  can panic on caller input.
- Examples explain why an API is useful, not merely restate its syntax.
- Separate architecture documents (RULES.md, this file) describe durable
  boundaries, invariants, and workflows that cannot be expressed clearly in
  code, so they must be corrected in the same change that invalidates them.
  A stated contract the code does not honor is worse than no contract.
- Do not duplicate detail across README, rustdoc, RULES.md, and this file;
  cross-reference instead.

## Review Checklist

Use this checklist when reviewing a Rust change:

- The file is in the crate and module that own the concept.
- `main.rs` only wires process concerns.
- Domain logic in core is independent of databases, the network, async
  runtimes, and process state.
- New `pub` items are used by another workspace crate; everything else is
  `pub(crate)` or private.
- Private implementation details remain private.
- Error types are specific and preserve debugging context.
- Dependencies are declared in the right manifest table and centralized when
  shared.
- New tests sit at the correct boundary and are deterministic; RULES.md's
  test-file list is updated if a binary was added.
- New configuration is typed, validated, and passed explicitly.
- `cargo xtask ci` passes.
