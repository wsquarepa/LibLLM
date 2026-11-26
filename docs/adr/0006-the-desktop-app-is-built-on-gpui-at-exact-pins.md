# The desktop app is built on GPUI at exact pins

Supersedes ADR-0001 and ADR-0004.

The terminal UI is removed and replaced by a GPUI desktop app using gpui-component together with the `gpui-pre` snapshot it pins, both with exact `=` version requirements and upgraded only deliberately. The official `gpui` crate on crates.io (0.2.2, October 2025) predates the platform crate split and the tokio bridge, and zed's `main` still reports 0.2.2 while carrying a year of changes, so "latest gpui" means either a zed git revision or a snapshot. A bare zed git revision was rejected because the text area, virtualized list and markdown renderer the chat needs would then have to be built by hand. The risk accepted is a single third-party maintainer publishing the snapshot; because widgets sit behind the app's own views, moving to a pinned zed revision stays possible. The GUI holds no domain logic: every behaviour lives in the application crate.
