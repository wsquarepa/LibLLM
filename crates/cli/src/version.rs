//! Version string rendered by `--version` and the diagnostics banner.

pub const LONG: &str = concat!(
    "Adamantine Chat version ",
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("ADAMANTINE_VERSION_DESCRIPTOR"),
    ")"
);
