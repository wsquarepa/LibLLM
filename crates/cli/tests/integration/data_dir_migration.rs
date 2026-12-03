//! Subprocess tests for the one-time move of the default data directory.
//! `XDG_DATA_HOME` points the platform default inside a temp dir.

#![cfg(target_os = "linux")]
#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use crate::common;
use adamantine_core::persona::PersonaId;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use adamantine_config::{DATA_DIR_NAME, LEGACY_DATA_DIR_NAME};
use adamantine_core::persona::PersonaFile;
use adamantine_storage::db::Database;
use common::client_bin;

const DEV_DEFAULT_ENV: &str = "ADAMANTINE_DEV_DEFAULT_DATA_DIR";
const CONFIG: &[u8] = b"api_url = \"http://localhost:5001/v1\"\n";
const MARKER: &[u8] = b"marker\x00bytes";

fn seed_legacy(root: &Path) {
    fs::create_dir_all(root.join("presets")).unwrap();
    fs::write(root.join("config.toml"), CONFIG).unwrap();
    fs::write(root.join("marker"), MARKER).unwrap();
    fs::write(root.join("presets/p.json"), "{}").unwrap();
}

fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            if path.is_dir() {
                out.insert(relative, None);
                walk(root, &path, out);
            } else {
                out.insert(relative, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn recover_list(xdg: &Path, allow_dev_default: bool) -> Output {
    let mut command = Command::new(client_bin());
    command.args(["recover", "list"]).env("XDG_DATA_HOME", xdg);
    if allow_dev_default {
        command.env(DEV_DEFAULT_ENV, "1");
    } else {
        command.env_remove(DEV_DEFAULT_ENV);
    }
    command.output().expect("spawn client")
}

#[test]
fn legacy_only_directory_is_moved_before_the_command_runs() {
    let xdg = common::temp_dir();
    let old = xdg.path().join(LEGACY_DATA_DIR_NAME);
    let new = xdg.path().join(DATA_DIR_NAME);
    seed_legacy(&old);
    let before = tree(&old);

    let output = recover_list(xdg.path(), true);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(
        stderr.contains(&format!(
            "Moved data directory from {} to {}",
            old.display(),
            new.display()
        )),
        "stderr: {stderr}"
    );
    assert!(!old.exists(), "legacy directory must be gone");
    assert_eq!(fs::read(new.join("config.toml")).unwrap(), CONFIG);
    assert_eq!(fs::read(new.join("marker")).unwrap(), MARKER);
    for (path, contents) in &before {
        assert_eq!(tree(&new).get(path), Some(contents), "{}", path.display());
    }
}

#[test]
fn an_encrypted_database_opens_with_its_passkey_after_the_move() {
    let xdg = common::temp_dir();
    let old = xdg.path().join(LEGACY_DATA_DIR_NAME);
    let new = xdg.path().join(DATA_DIR_NAME);
    fs::create_dir(&old).unwrap();
    let key = common::test_key(&old);
    Database::open(&old.join("data.db"), Some(&key))
        .unwrap()
        .insert_persona(
            &PersonaId::from_slug("alice"),
            &PersonaFile {
                name: "Alice".to_owned(),
                persona: "curious".to_owned(),
            },
        )
        .unwrap();
    // The default directory ignores ADAMANTINE_PASSKEY, so the passkey comes from askpass.
    let scripts = common::temp_dir();
    let askpass = common::askpass_script(scripts.path(), "echo test-passkey");

    let output = Command::new(client_bin())
        .args(["db", "sql", "SELECT name FROM personas;"])
        .env("XDG_DATA_HOME", xdg.path())
        .env(DEV_DEFAULT_ENV, "1")
        .env("ADAMANTINE_ASKPASS", askpass)
        .output()
        .expect("spawn client");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("Moved data directory"), "stderr: {stderr}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("Alice"));
    assert!(!old.exists(), "legacy directory must be gone");
    assert!(new.join("data.db").is_file());
}

#[test]
fn both_directories_present_fails_and_touches_neither() {
    let xdg = common::temp_dir();
    let old = xdg.path().join(LEGACY_DATA_DIR_NAME);
    let new = xdg.path().join(DATA_DIR_NAME);
    seed_legacy(&old);
    seed_legacy(&new);
    fs::write(new.join("only-in-new"), "n").unwrap();
    let (old_before, new_before) = (tree(&old), tree(&new));

    let output = recover_list(xdg.path(), true);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains(&format!(
            "both {} and {} exist; move or remove one of them",
            old.display(),
            new.display()
        )),
        "stderr: {stderr}"
    );
    assert_eq!(tree(&old), old_before);
    assert_eq!(tree(&new), new_before);
}

#[test]
fn explicit_data_path_named_like_the_legacy_directory_is_not_migrated() {
    let xdg = common::temp_dir();
    let data = xdg.path().join(LEGACY_DATA_DIR_NAME);
    fs::create_dir(&data).unwrap();

    let output = Command::new(client_bin())
        .args([
            "-d",
            data.to_str().unwrap(),
            "--no-encrypt",
            "recover",
            "list",
        ])
        .env("XDG_DATA_HOME", xdg.path())
        .env_remove(DEV_DEFAULT_ENV)
        .output()
        .expect("spawn client");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(data.is_dir(), "the --data directory must stay in place");
    assert!(!xdg.path().join(DATA_DIR_NAME).exists());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Moved data directory"));
}

#[test]
fn dev_build_refuses_the_default_directory_without_the_opt_in() {
    let xdg = common::temp_dir();
    let old = xdg.path().join(LEGACY_DATA_DIR_NAME);
    seed_legacy(&old);
    let before = tree(&old);

    let output = recover_list(xdg.path(), false);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("You are running a dev build."),
        "stderr: {stderr}"
    );
    assert_eq!(tree(&old), before);
    assert!(!xdg.path().join(DATA_DIR_NAME).exists());
}
