//! The `adamantine` desktop app.

use std::cell::Cell;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::askpass;
use adamantine_app::remembered_device::OsCredentialStore;
use adamantine_app::settings::Environment;
use adamantine_app::update_check::UpdateCheck;
use adamantine_gui::app_view;
use adamantine_gui::assets::AppAssets;
use adamantine_gui::launch::{self, Args, Startup};
use adamantine_gui::startup;
#[cfg(unix)]
use adamantine_gui::tokio_bridge;
use clap::Parser as _;
#[cfg(unix)]
use gpui::{App, WindowHandle};
#[cfg(unix)]
use gpui_component::Root;
use tracing_subscriber::EnvFilter;

const LOG_FILTER_ENV: &str = "ADAMANTINE_LOG";
const DEFAULT_LOG_FILTER: &str = "info";

fn init_tracing() -> Result<(), String> {
    let directive = std::env::var(LOG_FILTER_ENV).unwrap_or_else(|_| DEFAULT_LOG_FILTER.to_owned());
    let filter = EnvFilter::try_new(&directive)
        .map_err(|error| format!("invalid {LOG_FILTER_ENV} filter {directive:?}: {error}"))?;
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init()
        .map_err(|error| format!("failed to initialise logging: {error}"))
}

#[cfg(unix)]
fn watch_quit_signals(cx: &App, window: WindowHandle<Root>) -> std::io::Result<()> {
    let signal = tokio_bridge::wait_for_quit_signal(cx)?;
    cx.spawn(async move |cx| {
        if let Err(error) = signal.await {
            tracing::error!(%error, "launch.quit_signal");
        }
        let routed = window
            .update(cx, |root, window, cx| -> gpui::Result<()> {
                let view = root
                    .view()
                    .clone()
                    .downcast::<app_view::AppView>()
                    .map_err(|_| {
                        std::io::Error::other("the main window no longer hosts the app view")
                    })?;
                view.update(cx, |view, cx| view.quit_from_signal(window, cx));
                Ok(())
            })
            .and_then(std::convert::identity);
        if let Err(error) = routed {
            tracing::debug!(%error, "launch.signal_window_unavailable");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
    Ok(())
}

fn main() -> ExitCode {
    if let Err(error) = init_tracing() {
        eprintln!("adamantine: {error}");
        return ExitCode::FAILURE;
    }
    let launch = match launch::prepare_from_environment(&Args::parse()) {
        Ok(launch) => launch,
        Err(error) => {
            eprintln!("adamantine: {error}");
            return ExitCode::FAILURE;
        }
    };
    if matches!(launch.startup, Startup::FocusedRunningInstance) {
        return ExitCode::SUCCESS;
    }
    let askpass = askpass::program_from_env();
    let failed = Rc::new(Cell::new(false));
    let launch_failed = Rc::clone(&failed);
    gpui_platform::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            if let Err(error) = startup::init(cx) {
                eprintln!("adamantine: {error:#}");
                launch_failed.set(true);
                cx.quit();
                return;
            }
            app_view::set_askpass_program(cx, askpass);
            app_view::set_credential_store(cx, Arc::new(OsCredentialStore));
            let window = match startup::open_main_window(
                cx,
                launch.config,
                launch.startup,
                UpdateCheck::for_this_build(),
                Environment::from_process(),
            ) {
                Ok(window) => window,
                Err(error) => {
                    eprintln!("adamantine: failed to open the main window: {error:#}");
                    launch_failed.set(true);
                    cx.quit();
                    return;
                }
            };
            #[cfg(unix)]
            if let Err(error) = watch_quit_signals(cx, window) {
                eprintln!("adamantine: failed to listen for SIGTERM and SIGINT: {error}");
                launch_failed.set(true);
                cx.quit();
                return;
            }
            cx.activate(true);
            tracing::debug!(?window, "launch.main_window_open");
        });
    if failed.get() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
