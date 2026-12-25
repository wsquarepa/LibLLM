#![cfg(target_os = "linux")]

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use adamantine_app::data_dir;
use adamantine_app::settings::{API_URL_ENV, UPDATE_API_BASE_ENV};
use adamantine_app::writer_lock::{WriterLock, WriterLockError};
use rustix::process::{Pid, Signal, kill_process};

/// Ends a hang. Starting the debug build takes about a second, and over 15 on a machine that is busy
/// with other builds.
const TIMEOUT: Duration = Duration::from_secs(90);
/// Nothing listens on this port, so an update check made by a build with a release channel, or a
/// probe of the model server, is refused on this machine instead of reaching a real one.
const CLOSED_API_BASE: &str = "http://127.0.0.1:1";

struct AppProcess(Child);

impl AppProcess {
    fn stop(&mut self) -> io::Result<()> {
        if self.0.try_wait()?.is_none() {
            self.0.kill()?;
            self.0.wait()?;
        }
        Ok(())
    }
}

impl Drop for AppProcess {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("could not stop test process {}: {error}", self.0.id());
        }
    }
}

/// The desktop app on `data`, with no display server to open a window on. GPUI starts headless when
/// the environment names none.
fn headless_app(data: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_adamantine"));
    command
        .arg("--data")
        .arg(data)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY");
    command
}

fn launch(data: &Path, log: &Path) -> io::Result<AppProcess> {
    let stderr = fs::File::create(log)?;
    headless_app(data)
        .env("ADAMANTINE_LOG", "adamantine=debug")
        .env(UPDATE_API_BASE_ENV, CLOSED_API_BASE)
        .env(API_URL_ENV, CLOSED_API_BASE)
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .map(AppProcess)
}

fn wait_for_window(app: &mut Child, log: &Path) -> io::Result<()> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let stderr = fs::read_to_string(log)?;
        let status = app.try_wait()?;
        assert!(
            status.is_none(),
            "app exited during startup: {status:?}\n{stderr}"
        );
        if stderr.contains("launch.main_window_open") {
            return Ok(());
        }
        assert!(Instant::now() < deadline, "window did not open\n{stderr}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn send_signal(app: &Child, signal: Signal) -> io::Result<()> {
    Ok(kill_process(Pid::from_child(app), signal)?)
}

fn wait_for_exit(app: &mut Child, signal: Signal, log: &Path) -> io::Result<()> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = app.try_wait()? {
            assert!(
                status.success(),
                "{signal:?} did not quit cleanly: {status}\n{}",
                fs::read_to_string(log)?
            );
            return Ok(());
        }
        assert!(
            Instant::now() < deadline,
            "app stayed open after {signal:?}\n{}",
            fs::read_to_string(log)?
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn termination_signals_quit_cleanly_and_save_window_geometry() {
    for (signal, backup_fails) in [(Signal::TERM, false), (Signal::INT, true)] {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        fs::create_dir(&data).unwrap();
        drop(data_dir::set_up_plaintext(&data).unwrap());
        let log = dir.path().join("stderr.log");
        let config = data.join("config.toml");
        let mut app = launch(&data, &log).expect("launch the headless desktop app");
        wait_for_window(&mut app.0, &log).expect("read the app's startup status");

        assert!(matches!(
            WriterLock::acquire(&data),
            Err(WriterLockError::Held { .. })
        ));
        let before = adamantine_config::load_at(&config).unwrap().window;
        assert_eq!((before.x, before.y), (None, None));
        let backups = data.join("backups");
        if backup_fails {
            fs::write(&backups, "").unwrap();
        }

        send_signal(&app.0, signal).expect("signal the app");
        wait_for_exit(&mut app.0, signal, &log).expect("read the app's exit status");

        let saved = adamantine_config::load_at(&config).unwrap().window;
        assert_eq!((saved.width, saved.height), (1200.0, 800.0));
        assert!(
            saved.x.is_some() && saved.y.is_some(),
            "{signal:?}: {saved:?}"
        );
        if backup_fails {
            let stderr = fs::read_to_string(&log).unwrap();
            assert!(
                stderr
                    .lines()
                    .any(|line| line.contains("app_view.close_backup") && line.contains("error=")),
                "{stderr}"
            );
        } else {
            assert!(backups.join("index.json").is_file());
        }
    }
}

#[test]
fn a_second_signal_quits_while_the_close_backup_is_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir(&data).unwrap();
    drop(data_dir::set_up_plaintext(&data).unwrap());
    let log = dir.path().join("stderr.log");
    let mut app = launch(&data, &log).unwrap();
    wait_for_window(&mut app.0, &log).unwrap();

    // Keep the backup blocked on its index read until after the process exits.
    let backups = data.join("backups");
    fs::create_dir(&backups).unwrap();
    let index = backups.join("index.json");
    let output = Command::new("mkfifo").arg(&index).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let _pipe = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&index)
        .unwrap();
    send_signal(&app.0, Signal::TERM).unwrap();

    let fds = format!("/proc/{}/fd", app.0.id());
    let deadline = Instant::now() + TIMEOUT;
    while !fs::read_dir(&fds)
        .unwrap()
        .any(|entry| fs::read_link(entry.unwrap().path()).is_ok_and(|target| target == index))
    {
        assert!(
            app.0.try_wait().unwrap().is_none(),
            "app exited during backup"
        );
        assert!(Instant::now() < deadline, "backup never opened its index");
        thread::sleep(Duration::from_millis(20));
    }

    send_signal(&app.0, Signal::INT).unwrap();
    wait_for_exit(&mut app.0, Signal::INT, &log).unwrap();
}

#[test]
fn a_log_filter_that_is_not_unicode_refuses_to_start_and_names_the_variable() {
    use std::os::unix::ffi::OsStrExt as _;

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir(&data).unwrap();
    drop(data_dir::set_up_plaintext(&data).unwrap());
    let log = dir.path().join("stderr.log");
    let mut app = AppProcess(
        headless_app(&data)
            .env("ADAMANTINE_LOG", std::ffi::OsStr::from_bytes(b"de\xffbug"))
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );

    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        if let Some(status) = app.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "the app started\n{}",
            fs::read_to_string(&log).unwrap()
        );
        thread::sleep(Duration::from_millis(20));
    };

    let stderr = fs::read_to_string(&log).unwrap();
    assert!(!status.success(), "{stderr}");
    assert!(
        stderr.contains("ADAMANTINE_LOG is not valid Unicode"),
        "{stderr}"
    );
}
