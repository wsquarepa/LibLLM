//! The `adamantine` desktop app.

use std::cell::Cell;
use std::process::ExitCode;
use std::rc::Rc;

use adamantine_gui::startup;

fn main() -> ExitCode {
    let failed = Rc::new(Cell::new(false));
    let launch_failed = Rc::clone(&failed);
    gpui_platform::application().run(move |cx| {
        if let Err(error) = startup::init(cx) {
            eprintln!("adamantine: {error}");
            launch_failed.set(true);
            cx.quit();
            return;
        }
        if let Err(error) = startup::open_main_window(cx) {
            eprintln!("adamantine: failed to open the main window: {error:#}");
            launch_failed.set(true);
            cx.quit();
            return;
        }
        cx.activate(true);
    });
    if failed.get() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
