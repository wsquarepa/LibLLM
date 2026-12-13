//! The `adamantine` desktop app.

use std::cell::Cell;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;

use adamantine_app::askpass;
use adamantine_app::chat::system_clock;
use adamantine_app::os_reauth::{self, AppWindowSlot, PromptOwner};
use adamantine_app::remembered_device::OsCredentialStore;
use adamantine_app::settings::Environment;
use adamantine_app::update_check::UpdateCheck;
use adamantine_core::text::error_chain;
use adamantine_gui::assets::AppAssets;
use adamantine_gui::launch::{self, Args, Startup};
use adamantine_gui::panic_hook;
use adamantine_gui::startup::{self, ProcessInputs};
use clap::Parser as _;
use gpui::{App, QuitMode, WindowHandle};
use gpui_component::Root;

fn main() -> ExitCode {
    let log_filter = std::env::var_os(adamantine_diagnostics::LOG_FILTER_ENV);
    if let Err(error) = adamantine_diagnostics::stderr::init(log_filter.as_deref()) {
        eprintln!("adamantine: {}", error_chain(&error));
        return ExitCode::FAILURE;
    }
    panic_hook::install();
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
    let update_check = UpdateCheck::for_this_build(&environment);
    let prompt_owner = AppWindowSlot::default();
    let inputs = ProcessInputs {
        environment,
        askpass: askpass::program_from_env(),
        credential_store: Some(Arc::new(OsCredentialStore)),
        authenticator: os_reauth::for_this_platform(PromptOwner::AppWindow(prompt_owner.clone())),
        prompt_owner,
        policy_installer: os_reauth::policy_install::for_this_platform(),
        clock: system_clock(),
    };
    let failed = Rc::new(Cell::new(false));
    let launch_failed = Rc::clone(&failed);
    gpui_platform::application()
        .with_assets(AppAssets)
        // GPUI's macOS default keeps a windowless app running, which would keep the writer lock.
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            if let Err(error) = startup::init(cx) {
                eprintln!("adamantine: {error:#}");
                launch_failed.set(true);
                cx.quit();
                return;
            }
            let opening =
                startup::open_main_window(cx, launch.config, launch.startup, update_check, inputs);
            cx.spawn(async move |cx| match opening.await {
                Ok(window) => cx.update(|cx| finish_launch(cx, window, &launch_failed)),
                Err(error) => {
                    eprintln!("adamantine: failed to open the main window: {error:#}");
                    launch_failed.set(true);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    if failed.get() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Sets up what needs the open main `window`: the app menu, the quit-signal listener and
/// activation. A listener that cannot be registered marks the launch `failed` and quits.
fn finish_launch(
    cx: &mut App,
    window: WindowHandle<Root>,
    #[cfg_attr(
        not(unix),
        expect(unused_variables, reason = "only the quit-signal listener can fail")
    )]
    failed: &Cell<bool>,
) {
    startup::set_app_menu(cx, window);
    #[cfg(unix)]
    if let Err(error) = startup::watch_quit_signals(cx, window) {
        eprintln!(
            "adamantine: failed to listen for SIGTERM and SIGINT: {}",
            error_chain(&error)
        );
        failed.set(true);
        cx.quit();
        return;
    }
    cx.activate(true);
    tracing::debug!(?window, "launch.main_window_open");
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
