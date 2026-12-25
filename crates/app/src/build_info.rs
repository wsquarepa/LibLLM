//! What this build is: the release channel, commit and version descriptor stamped in by
//! `build.rs`. Shared by the CLI and the desktop app so both report and compare the same build.

/// Release channel (`stable`, `preview`, a branch name), or `unknown` for a developer build.
pub const CHANNEL: &str = env!("ADAMANTINE_CHANNEL");
/// The short commit hash, or `unknown` for a developer build.
pub const COMMIT: &str = env!("ADAMANTINE_COMMIT");
/// `+dirty` when the working tree had uncommitted changes when `build.rs` last ran (a clean
/// build or a commit move), otherwise empty. Always empty for a developer build.
pub const GIT_DIRTY: &str = env!("ADAMANTINE_GIT_DIRTY");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The string rendered by `--version`.
pub const VERSION_LONG: &str = concat!(
    "Adamantine Chat version ",
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("ADAMANTINE_VERSION_DESCRIPTOR"),
    ")"
);
