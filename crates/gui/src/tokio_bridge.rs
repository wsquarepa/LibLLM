//! Runs tokio-based application futures from GPUI views.
//!
//! GPUI's executors are not tokio, and the application crate (reqwest, `tokio::spawn`, mpsc
//! timers) needs a tokio reactor. The GUI owns one multi-threaded runtime as a GPUI global and
//! forwards futures onto it; the returned future is runtime-agnostic and is awaited from a
//! `cx.spawn` task on the GPUI foreground.
//!
//! Run synchronous application calls that invoke `tokio::spawn` through [`spawn_blocking`]
//! or [`spawn`]. Either GPUI executor lacks a tokio runtime context, so `tokio::spawn`
//! panics there.

use std::future::Future;
use std::io;

use gpui::{App, Global};
use tokio::runtime::{Builder, Runtime};
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};
#[cfg(unix)]
use tokio::sync::mpsc;
use tokio::task::JoinError;
#[cfg(unix)]
use tokio::task::JoinHandle;

#[derive(Debug, thiserror::Error)]
pub enum TokioBridgeError {
    #[error("failed to start the tokio runtime")]
    Start(#[source] io::Error),
    #[error("a future spawned on the tokio runtime did not complete")]
    Task(#[source] JoinError),
}

struct TokioRuntime(Runtime);

impl Global for TokioRuntime {}

/// Starts the runtime and registers it as a GPUI global. Call once at startup, before [`spawn`].
pub fn init(cx: &mut App) -> Result<(), TokioBridgeError> {
    let runtime = Builder::new_multi_thread()
        .enable_all()
        .thread_name("adamantine-tokio")
        .build()
        .map_err(TokioBridgeError::Start)?;
    cx.set_global(TokioRuntime(runtime));
    Ok(())
}

/// Registers SIGTERM and SIGINT and returns a receiver for subsequent quit requests and the
/// task serving it. Returns an I/O error if either listener cannot be registered.
#[cfg(unix)]
pub fn quit_signals(cx: &App) -> io::Result<(mpsc::Receiver<()>, JoinHandle<()>)> {
    let runtime = &cx.global::<TokioRuntime>().0;
    let _guard = runtime.enter();
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let (sender, receiver) = mpsc::channel(1);
    let waiter = runtime.spawn(async move {
        loop {
            tokio::select! {
                _ = terminate.recv() => {},
                _ = interrupt.recv() => {},
                _ = sender.closed() => break,
            }
            if sender.send(()).await.is_err() {
                break;
            }
        }
    });
    Ok((receiver, waiter))
}

/// Runs the blocking `work` on the GUI's tokio runtime and returns a future for its output. For
/// CPU-heavy or blocking application calls, such as passkey derivation, that must stay off the
/// GPUI foreground. Same detach and panic behaviour as [`spawn`].
pub fn spawn_blocking<F, T>(
    cx: &App,
    work: F,
) -> impl Future<Output = Result<T, TokioBridgeError>> + use<F, T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let handle = cx.global::<TokioRuntime>().0.handle().spawn_blocking(work);
    async move { handle.await.map_err(TokioBridgeError::Task) }
}

/// Spawns `future` on the GUI's tokio runtime and returns a future for its output.
///
/// The returned future does not borrow `cx`. Dropping it detaches the spawned work rather than
/// cancelling it. Panics if [`init`] has not run, which is a startup-order bug.
pub fn spawn<F>(
    cx: &App,
    future: F,
) -> impl Future<Output = Result<F::Output, TokioBridgeError>> + use<F>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let handle = cx.global::<TokioRuntime>().0.handle().spawn(future);
    async move { handle.await.map_err(TokioBridgeError::Task) }
}
