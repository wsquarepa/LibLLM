//! `admc edit` and `admc preset edit` share one editor session: what it runs, and what becomes
//! of the decrypted copy it edits.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use adamantine_app::data_dir::set_up_plaintext;
use adamantine_app::preset_store;
use adamantine_core::preset::ContextPreset;
use adamantine_storage::db::Database;
use rustix::process::{Pid, Signal, kill_process, kill_process_group};

use crate::common;

const TIMEOUT: Duration = Duration::from_secs(30);

const CHARACTER: &[&str] = &["edit", "character", "Ada"];
const WORLD_BOOK: &[&str] = &["edit", "worldbook", "Lore"];
const PRESET: &[&str] = &["preset", "edit", "--kind", "instruct", "ChatML"];
const NO_COPIES: [PathBuf; 0] = [];
const ITEMS: [&[&str]; 3] = [CHARACTER, WORLD_BOOK, PRESET];

/// A data directory, with a space in its path, that holds every one of [`ITEMS`] and a second
/// character named "Bob".
fn data_dir() -> (tempfile::TempDir, PathBuf) {
    let dir = common::temp_dir();
    let data = dir.path().join("my data");
    std::fs::create_dir(&data).unwrap();
    let db = set_up_plaintext(&data).unwrap().database;
    for name in ["Ada", "Bob"] {
        db.insert_character(&common::simple_character(name, "A mathematician."))
            .unwrap();
    }
    db.insert_worldbook(&common::worldbook("Lore", Vec::new()))
        .unwrap();
    (dir, data)
}

/// `admc` editing `item` with an `$EDITOR` that runs `script` on the file, whose path is `$1`. The
/// script sees `data`'s parent, which is the test's own directory, as `$OUT`.
fn edit(data: &Path, item: &[&str], script: &str) -> Command {
    let out = data.parent().unwrap();
    let editor = common::executable_script(out, "editor", script);
    let mut command = Command::new(common::client_bin());
    command
        .arg("-d")
        .arg(data)
        .arg("--no-encrypt")
        .args(item)
        .env_remove("ADAMANTINE_PASSKEY")
        .env("EDITOR", editor)
        .env("OUT", out)
        .stdin(Stdio::null());
    command
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_saved(output: &Output) {
    assert!(output.status.success(), "{}", stderr(output));
}

/// The JSON the editor is handed for `item`, which an edit that changes nothing saves back.
fn stored(data: &Path, item: &[&str]) -> String {
    let output = edit(data, item, r#"cp "$1" "$OUT/seen""#).output().unwrap();
    assert_saved(&output);
    std::fs::read_to_string(data.with_file_name("seen")).unwrap()
}

/// The decrypted copies in `data`, each a file or the directory that holds one.
fn copies(data: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(data)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".edit-")
        })
        .collect()
}

/// Starts `command` as the leader of its own process group, as a shell starts a foreground job,
/// and returns once the editor has created `$OUT/ready`.
fn start(data: &Path, mut command: Command) -> Child {
    let ready = data.with_file_name("ready");
    let mut child = command
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while !ready.exists() {
        assert_eq!(child.try_wait().unwrap(), None, "the editor did not start");
        assert!(Instant::now() < deadline, "the editor did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    child
}

/// Waits for `admc` itself to exit, then kills what is left of its group and returns its output.
fn finish(mut admc: Child) -> Output {
    let group = Pid::from_child(&admc);
    let deadline = Instant::now() + TIMEOUT;
    while admc.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let exited = admc.try_wait().unwrap().is_some();
    match kill_process_group(group, Signal::KILL) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => {}
        Err(error) => panic!("could not kill the editor: {error}"),
    }
    let output = admc.wait_with_output().unwrap();
    assert!(exited, "admc was still running: {}", stderr(&output));
    output
}

#[test]
fn text_that_cannot_be_saved_is_kept_privately_and_its_path_printed() {
    let (_dir, data) = data_dir();
    let unfinished: &[u8] = br#"{"name": "half a"#;
    let taken_name: &[u8] = br#"{"name": "Bob", "description": "typed for an hour"}"#;
    let not_utf8: &[u8] = b"caf\xe9";

    for (item, typed) in [
        (CHARACTER, unfinished),
        (WORLD_BOOK, unfinished),
        (PRESET, unfinished),
        (CHARACTER, taken_name),
        (CHARACTER, not_utf8),
    ] {
        let before = stored(&data, item);
        let earlier = copies(&data);

        let output = edit(&data, item, r#"printf '%s' "$TYPED" > "$1""#)
            .env("TYPED", OsStr::from_bytes(typed))
            .output()
            .unwrap();

        let stderr = stderr(&output);
        assert_eq!(output.status.code(), Some(1), "{item:?}: {stderr}");
        let kept: Vec<_> = copies(&data)
            .into_iter()
            .filter(|copy| !earlier.contains(copy))
            .collect();
        let [kept] = kept.as_slice() else {
            panic!("{item:?} kept {kept:?}: {stderr}");
        };
        assert_eq!(kept.metadata().unwrap().permissions().mode() & 0o077, 0);
        let [file] = std::fs::read_dir(kept)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        assert!(
            stderr.contains(file.to_str().unwrap()),
            "{item:?}: {stderr}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), typed);
        assert_eq!(stored(&data, item), before);
    }
}

#[test]
fn the_editor_may_be_a_command_with_arguments() {
    let (_dir, data) = data_dir();

    for item in ITEMS {
        let mut command = edit(&data, item, r#"printf '%s\n' "$#" "$@" > "$OUT/arguments""#);
        let editor = data.with_file_name("editor");
        command.env("EDITOR", format!("'{}' --wait", editor.display()));

        assert_saved(&command.output().unwrap());

        let arguments = std::fs::read_to_string(data.with_file_name("arguments")).unwrap();
        let [count, flag, file] = arguments.lines().collect::<Vec<_>>().try_into().unwrap();
        assert_eq!((count, flag), ("2", "--wait"));
        assert!(Path::new(file).starts_with(&data), "{file}");
    }
}

#[test]
fn a_blank_editor_is_vi() {
    let (_dir, data) = data_dir();
    let mut command = edit(
        &data,
        CHARACTER,
        r#"sed -i s/mathematician/programmer/ "$1""#,
    );
    let programs = data.parent().unwrap();
    std::fs::rename(programs.join("editor"), programs.join("vi")).unwrap();
    let mut path = programs.as_os_str().to_owned();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap());

    assert_saved(
        &command
            .env("EDITOR", " ")
            .env("PATH", path)
            .output()
            .unwrap(),
    );

    assert!(stored(&data, CHARACTER).contains("A programmer."));
}

#[test]
fn the_decrypted_copy_is_private_and_goes_with_what_the_editor_left_beside_it() {
    let (_dir, data) = data_dir();

    for item in ITEMS {
        for (outcome, script) in [
            ("unchanged", ":"),
            ("changed", r#"echo >> "$1""#),
            ("failed editor", r#"echo typed >> "$1"; exit 1"#),
        ] {
            let script =
                format!(r#"ls -l "$1" | cut -c1-10 > "$OUT/mode"; cp "$1" "$1~"; {script}"#);

            let output = edit(&data, item, &script).output().unwrap();

            assert_eq!(
                output.status.success(),
                outcome != "failed editor",
                "{item:?}, {outcome}: {}",
                stderr(&output)
            );
            let mode = std::fs::read_to_string(data.with_file_name("mode")).unwrap();
            assert_eq!(mode, "-rw-------\n");
            assert_eq!(copies(&data), NO_COPIES, "{item:?}, {outcome}");
        }
    }
}

/// An import stores a preset the editor's save refuses, so closing it unchanged is refused too.
#[test]
fn an_unchanged_edit_that_is_refused_leaves_no_copy() {
    let (_dir, data) = data_dir();
    let db = Database::open(&data.join("data.db"), None).unwrap();
    let unclosed = ContextPreset {
        name: "Unclosed".to_owned(),
        story_string: "{{#if persona}}{{persona}}".to_owned(),
    };
    preset_store::create(&db, &unclosed).unwrap();
    drop(db);
    let item = ["preset", "edit", "--kind", "context", "Unclosed"];

    let output = edit(&data, &item, ":").output().unwrap();

    let stderr = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("cannot be saved"), "{stderr}");
    assert_eq!(copies(&data), NO_COPIES);
}

#[test]
fn a_copy_left_by_a_killed_run_is_never_reused() {
    let (_dir, data) = data_dir();
    let admc = start(
        &data,
        edit(&data, CHARACTER, r#": > "$OUT/ready"; exec sleep 30"#),
    );
    kill_process(Pid::from_child(&admc), Signal::KILL).unwrap();
    finish(admc);
    let left = copies(&data);
    assert_eq!(left.len(), 1);
    std::fs::set_permissions(&left[0], std::fs::Permissions::from_mode(0o755)).unwrap();

    let output = edit(&data, CHARACTER, r#"printf '%s' "$1" > "$OUT/path""#)
        .output()
        .unwrap();

    assert_saved(&output);
    let path = std::fs::read_to_string(data.with_file_name("path")).unwrap();
    assert!(!Path::new(&path).starts_with(&left[0]), "{path}");
}

#[test]
fn stopping_admc_removes_the_decrypted_copy_and_saves_nothing() {
    for (item, signal, send) in [
        (
            CHARACTER,
            Signal::TERM,
            kill_process as fn(Pid, Signal) -> _,
        ),
        (WORLD_BOOK, Signal::HUP, kill_process),
        // Ctrl+C reaches the whole foreground group.
        (PRESET, Signal::INT, kill_process_group),
    ] {
        let (_dir, data) = data_dir();
        let before = stored(&data, item);
        let script = r#"echo typed >> "$1"; : > "$OUT/ready"; exec sleep 30"#;
        let admc = start(&data, edit(&data, item, script));

        send(Pid::from_child(&admc), signal).unwrap();

        let output = finish(admc);
        assert!(!output.status.success(), "{signal:?}");
        assert_eq!(copies(&data), NO_COPIES, "{signal:?}: {}", stderr(&output));
        assert_eq!(stored(&data, item), before, "{signal:?}");
    }
}

/// An editor such as Vim survives Ctrl+C, which only stops the command it runs.
#[test]
fn ctrl_c_that_the_editor_survives_does_not_end_the_edit() {
    let (_dir, data) = data_dir();
    let script = r#"trap 'sed "s/mathematician/programmer/" "$OUT/copy" > "$1"; exit 0' INT
cp "$1" "$OUT/copy"; : > "$OUT/ready"; while :; do sleep 0.05; done"#;
    let admc = start(&data, edit(&data, CHARACTER, script));

    kill_process_group(Pid::from_child(&admc), Signal::INT).unwrap();

    assert_saved(&finish(admc));
    assert!(stored(&data, CHARACTER).contains("A programmer."));
    assert_eq!(copies(&data), NO_COPIES);
}
