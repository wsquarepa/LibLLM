# The desktop app is built on GPUI at exact pins

Supersedes ADR-0001 and ADR-0004.

The desktop app is built on the official standalone `gpui` (crates.io, `github.com/zed-industries/gpui`) and its platform crate `gpui_platform`, which supplies `application()` and the Linux, macOS and Windows backends. The widgets come from gpui-component with `gpui-base` and `gpui-kit-assets`, because the text area, virtualized list and markdown renderer the chat needs would otherwise have to be built by hand. Every gpui-family crate the app names (`gpui`, `gpui_platform`, and `gpui_renderer_wgpu` for the Linux text-shaping test) carries the same exact `=` pin, and all are upgraded together and only deliberately. The graph holds exactly one `gpui`; a toolkit that pulled in another copy, or the `gpui-pre` snapshot, would not compile against the app's views.

The toolkit crates are pinned to one `rev` of `github.com/longbridge/gpui-kit` because no crates.io release of gpui-component is yet built on official gpui. Once one is, they move to an exact `=` version of that release. The cost of a git pin is a commit that no release vouches for, so a new rev is chosen from a commit on gpui-kit's `main` whose CI is green, and the app's own tests are what accept it. Widgets sit behind the app's own views, and the GUI holds no domain logic: every behaviour lives in the application crate.

The `gpui-pre` snapshot that gpui-component 0.11 to 0.13 build on was rejected now that official gpui is published again and gpui-kit's default runtime follows it: the snapshot has a single third-party publisher. A bare zed git revision was rejected for the widgets it lacks.

## Decision: tokio integration

The GUI crate owns one multi-threaded tokio runtime, created at startup and stored as a GPUI global. Futures from the application crate are spawned onto it through a single helper, `tokio_bridge::spawn`, whose returned future is awaited from a `cx.spawn` task on the GPUI foreground. Tokio's `JoinHandle` is runtime-agnostic, so no channel plumbing is needed beyond what the application crate already uses; progress events still arrive over the application crate's own bounded mpsc channels, which the view drains on the foreground.

The alternative was a published GPUI tokio bridge, as Zed ships in its `gpui_tokio` crate. None is reachable at an exact pin: official gpui publishes none, and the only crates.io bridge (`gpui-tokio-bridge` 0.1.0) depends on `gpui` ^0.2.2, so using it would compile a second, incompatible copy of GPUI. Forks of Zed's crate are single-maintainer crates tied to their own GPUI forks, which adds another pinned third party for roughly forty lines of code. Owning the runtime is also what lets the headless view tests await application futures under the same integration the binary uses.
