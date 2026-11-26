# The desktop app is built on GPUI at exact pins

Supersedes ADR-0001 and ADR-0004.

The terminal UI is removed and replaced by a GPUI desktop app using gpui-component together with the `gpui-pre` snapshot it pins, both with exact `=` version requirements and upgraded only deliberately. The official `gpui` crate on crates.io (0.2.2, October 2025) predates the platform crate split and the tokio bridge, and zed's `main` still reports 0.2.2 while carrying a year of changes, so "latest gpui" means either a zed git revision or a snapshot. A bare zed git revision was rejected because the text area, virtualized list and markdown renderer the chat needs would then have to be built by hand. The risk accepted is a single third-party maintainer publishing the snapshot; because widgets sit behind the app's own views, moving to a pinned zed revision stays possible. The GUI holds no domain logic: every behaviour lives in the application crate.

## Decision: tokio integration

The GUI crate owns one multi-threaded tokio runtime, created at startup and stored as a GPUI global. Futures from the application crate are spawned onto it through a single helper, `tokio_bridge::spawn`, whose returned future is awaited from a `cx.spawn` task on the GPUI foreground. Tokio's `JoinHandle` is runtime-agnostic, so no channel plumbing is needed beyond what the application crate already uses; progress events still arrive over the application crate's own bounded mpsc channels, which the view drains on the foreground.

The alternative was a published GPUI tokio bridge, as Zed ships in its `gpui_tokio` crate. None is reachable at an exact pin: Zed's crate is not published, and the only crates.io bridge (`gpui-tokio-bridge` 0.1.0) depends on `gpui` ^0.2.2, which is the pre-split official crate and not the `gpui-pre` snapshot, so using it would compile a second, incompatible copy of GPUI. Forks that track the snapshot are single-maintainer crates with no history, which adds a third pinned third party for roughly forty lines of code. Owning the runtime is also what lets the headless view tests await application futures under the same integration the binary uses.

`gpui-pre` ships no windowing backend, so the GUI also pins `gpui-pre-platform` (`=0.3.14`), the same snapshot's platform crate that supplies `application()` and the Linux, macOS and Windows backends. It is upgraded together with the other two pins.
