//! The `adamantine` desktop app.

use std::cell::Cell;
use std::error::Error;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::askpass;
use adamantine_app::remembered_device::OsCredentialStore;
use adamantine_app::settings::Environment;
use adamantine_app::update_check::UpdateCheck;
use adamantine_gui::assets::AppAssets;
use adamantine_gui::launch::{self, Args, Startup};
use adamantine_gui::startup::{self, ProcessInputs};
use clap::Parser as _;
use tracing_subscriber::EnvFilter;

const LOG_FILTER_ENV: &str = "ADAMANTINE_LOG";
const DEFAULT_LOG_FILTER: &str = "info";

fn error_chain(error: &dyn Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        message.push_str(": ");
        message.push_str(&error.to_string());
        source = error.source();
    }
    message
}

fn init_tracing() -> Result<(), String> {
    let directive = std::env::var(LOG_FILTER_ENV).unwrap_or_else(|_| DEFAULT_LOG_FILTER.to_owned());
    let filter = EnvFilter::try_new(&directive).map_err(|error| {
        format!(
            "invalid {LOG_FILTER_ENV} filter {directive:?}: {}",
            error_chain(&error)
        )
    })?;
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init()
        .map_err(|error| {
            format!(
                "failed to initialise logging: {}",
                error_chain(error.as_ref())
            )
        })
}

fn main() -> ExitCode {
    if let Err(error) = init_tracing() {
        eprintln!("adamantine: {error}");
        return ExitCode::FAILURE;
    }
    let launch = match launch::prepare_from_environment(&Args::parse()) {
        Ok(launch) => launch,
        Err(error) => {
            eprintln!("adamantine: {}", error_chain(&error));
            return ExitCode::FAILURE;
        }
    };
    if matches!(launch.startup, Startup::FocusedRunningInstance) {
        return ExitCode::SUCCESS;
    }
    let environment = Environment::from_process();
    let update_check = UpdateCheck::for_this_build(environment.github_token());
    let inputs = ProcessInputs {
        environment,
        askpass: askpass::program_from_env(),
        credential_store: Some(Arc::new(OsCredentialStore)),
    };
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
            let window = match startup::open_main_window(
                cx,
                launch.config,
                launch.startup,
                update_check,
                inputs,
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
            if let Err(error) = startup::watch_quit_signals(cx, window) {
                eprintln!(
                    "adamantine: failed to listen for SIGTERM and SIGINT: {}",
                    error_chain(&error)
                );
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

#[cfg(test)]
mod tests {
    use adamantine_gui::tokio_bridge::TokioBridgeError;

    use super::error_chain;

    #[test]
    fn typed_error_chain_includes_the_runtime_start_failure_cause() {
        let error = TokioBridgeError::Start(std::io::Error::other("thread creation failed"));
        assert_eq!(
            error_chain(&error),
            "failed to start the tokio runtime: thread creation failed"
        );
    }
}
