use crate::common;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output};

use adamantine_app::backup_rebuild::{Rebuild, rebuild_backup_index};
use adamantine_app::characters::deleted_cast;
use adamantine_app::data_dir::cli_command;
use adamantine_app::operation_progress::OperationProgress;
use adamantine_app::writer_lock::WriterLock;
use adamantine_backup::index::{BackupEntry, load_index, save_index};
use adamantine_backup::rekey::{journal_path, prepare_rekey, sidecar_path};
use adamantine_backup::snapshot::create_snapshot;
use adamantine_core::config::BackupConfig;
use adamantine_core::group_chat::ChatMode;
use adamantine_core::macros::Macro;
use adamantine_core::persona::PersonaFile;
use adamantine_core::preset::{InstructPreset, PresetFiles, ReasoningPreset};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::text::format_size;
use adamantine_storage::db::migrations::rewind::{OLDEST_REWINDABLE_VERSION, rewind_schema};
use adamantine_storage::db::{Database, MigrationInputs};
use common::client_bin;

#[test]
fn recover_list_without_backups() {
    let dir = common::temp_dir();
    let data_dir = dir.path();

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "recover",
            "list",
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("No backup points found"),
        "expected empty-list message, got: {stdout}"
    );
}

#[test]
fn recover_list_after_backup() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    common::seed_persona_db(&db_path);
    for _ in 0..2 {
        create_snapshot(data_dir, None, &BackupConfig::default()).expect("create snapshot");
    }
    let backups_dir = data_dir.join("backups");
    let index = load_index(&backups_dir.join("index.json")).expect("load backup index");
    let before = backup_files(&backups_dir);
    let _writer_lock = WriterLock::acquire(data_dir).expect("hold app writer lock");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "recover",
            "list",
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let row = |point: &BackupEntry, kind: &str| {
        format!(
            "{} {kind} {:<12} {:<12} no         {}    n/a\n",
            point.id,
            format_size(point.plaintext_size),
            format_size(point.stored_size),
            point.created_at.format("%Y-%m-%d %H:%M:%S UTC"),
        )
    };
    let [older, newer] = index.entries.as_slice() else {
        panic!("two points were taken: {index:?}");
    };
    let expected = format!(
        "ID                   Type   Plain Size   Stored Size  Encrypted  Created                    Status\n\
         {}\n{}{}",
        "-".repeat(100),
        row(newer, "diff"),
        row(older, "base"),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
    assert!(
        backup_files(&backups_dir) == before,
        "listing a clean index changed the backups directory"
    );
}

#[test]
fn recover_verify_passes_clean_chain() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    common::seed_persona_db(&db_path);

    let config = BackupConfig::default();
    create_snapshot(data_dir, None, &config).expect("first snapshot");
    create_snapshot(data_dir, None, &config).expect("second snapshot");
    let backups_dir = data_dir.join("backups");
    let before = backup_files(&backups_dir);
    let _writer_lock = WriterLock::acquire(data_dir).expect("hold app writer lock");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "recover",
            "verify",
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        backup_files(&backups_dir) == before,
        "verifying a clean index changed the backups directory"
    );
}

#[test]
fn read_only_recover_refuses_old_index_without_writing() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    common::seed_persona_db(&data_dir.join("data.db"));
    create_snapshot(data_dir, None, &BackupConfig::default()).expect("create snapshot");

    let index_path = data_dir.join("backups/index.json");
    let mut index = load_index(&index_path).expect("load backup index");
    index.version = 2;
    save_index(&index_path, &index).expect("save version 2 index");

    assert_refuses_maintenance(
        data_dir,
        &["--no-encrypt"],
        &[&["list"], &["verify"], &["verify", "--full"]],
    );
}

/// An encrypted directory with one chat and one backup point, whose passkey change from "old" to
/// "new" was killed before the database changed, or right after it when `rekeyed`.
pub(crate) fn directory_with_a_pending_passkey_change(rekeyed: bool) -> tempfile::TempDir {
    let dir = common::temp_dir();
    set_up_interrupted_passkey_change(dir.path(), rekeyed);
    dir
}

#[expect(
    clippy::expect_used,
    reason = "a test fixture that cannot be built fails the test"
)]
pub(crate) fn set_up_interrupted_passkey_change(data_dir: &Path, rekeyed: bool) {
    let salt =
        adamantine_core::crypto::load_or_create_salt(&data_dir.join(".salt")).expect("create salt");
    let old_keys =
        adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new("old".into()), &salt)
            .expect("derive old keys");
    let new_keys =
        adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new("new".into()), &salt)
            .expect("derive new keys");
    let db_path = data_dir.join("data.db");
    Database::open(&db_path, Some(old_keys.db_key()))
        .expect("create encrypted database")
        .insert_session(
            "chat",
            &common::linear_session(vec![common::user_msg(CHAT)]),
            None,
        )
        .expect("store the chat");
    create_snapshot(data_dir, Some(&old_keys), &BackupConfig::default())
        .expect("create encrypted snapshot");
    prepare_rekey(data_dir, &old_keys, &new_keys).expect("stage backup re-key");
    if rekeyed {
        Database::open(&db_path, Some(old_keys.db_key()))
            .expect("open database for re-key")
            .rekey(old_keys.db_key(), new_keys.db_key())
            .expect("re-key the database and leave backup journal pending");
    }
}

pub(crate) const PAGE: usize = 4096;
pub(crate) const CHAT: &str = "The lighthouse keeper waits for the boat.";

/// Cuts the database short after its second page, so that its first page still shows its passkey.
#[expect(
    clippy::unwrap_used,
    reason = "the fixture's database must be writable"
)]
pub(crate) fn cut_database_short(data_dir: &Path) {
    std::fs::File::options()
        .write(true)
        .open(data_dir.join("data.db"))
        .unwrap()
        .set_len(2 * PAGE as u64)
        .unwrap();
}

#[test]
fn verify_refuses_a_pending_passkey_change_without_writing() {
    let dir = directory_with_a_pending_passkey_change(true);

    assert_refuses_maintenance(
        dir.path(),
        &["--passkey", "new"],
        &[&["verify"], &["verify", "--full"]],
    );
}

#[test]
fn list_shows_the_points_of_a_pending_passkey_change_without_settling_it() {
    for (rekeyed, passkey) in [(false, "old"), (true, "new"), (true, "old")] {
        let dir = directory_with_a_pending_passkey_change(rekeyed);
        let backups_dir = dir.path().join("backups");
        let point = load_index(&backups_dir.join("index.json")).unwrap().entries[0]
            .id
            .clone();
        let before = backup_files(&backups_dir);
        let _writer_lock = WriterLock::acquire(dir.path()).unwrap();

        let output = Command::new(client_bin())
            .arg("-d")
            .arg(dir.path())
            .args(["--passkey", passkey, "recover", "list"])
            .output()
            .unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{passkey}: {stderr}");
        assert!(stdout.contains(&point), "{passkey}: {stdout}");
        assert!(
            stderr.starts_with("Warning: a passkey change has not finished"),
            "{passkey}: {stderr}"
        );
        assert!(backup_files(&backups_dir) == before, "{passkey}");
    }
}

#[test]
fn a_plaintext_directory_that_lost_its_database_lists_and_restores_its_backups() {
    let dir = common::temp_dir();
    let db_path = dir.path().join("data.db");
    let alice = common::seed_persona_db(&db_path);
    create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
    let point = load_index(&dir.path().join("backups/index.json"))
        .unwrap()
        .entries[0]
        .id
        .clone();
    std::fs::remove_file(&db_path).unwrap();

    for arguments in [&["list"][..], &["restore", &point, "--yes"]] {
        let output = Command::new(client_bin())
            .arg("-d")
            .arg(dir.path())
            .args(["--no-encrypt", "recover"])
            .args(arguments)
            .output()
            .unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains(&point),
            "{output:?}"
        );
    }
    assert_eq!(
        Database::open(&db_path, None)
            .unwrap()
            .list_personas()
            .unwrap(),
        [(alice, "alice".to_owned())]
    );
}

#[test]
fn a_rebuild_replaces_an_index_that_does_not_parse_after_copying_it_aside() {
    let dir = common::temp_dir();
    common::seed_persona_db(&dir.path().join("data.db"));
    create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
    let backups_dir = dir.path().join("backups");
    let index = backups_dir.join("index.json");
    std::fs::write(&index, "{").unwrap();

    let output = Command::new(client_bin())
        .arg("-d")
        .arg(dir.path())
        .args(["--no-encrypt", "recover", "rebuild-index"])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.starts_with("Warning: failed to parse index file"),
        "{stderr}"
    );
    assert_eq!(output.stdout, b"Rebuilt the index with 1 backup point.\n");
    assert_eq!(load_index(&index).unwrap().entries.len(), 1);
    let copies: Vec<_> = backup_files(&backups_dir)
        .into_iter()
        .filter(|(name, _)| name.to_string_lossy().starts_with("index.json."))
        .map(|(_, bytes)| bytes)
        .collect();
    assert_eq!(copies, [b"{"]);
}

#[test]
fn a_wrong_archived_passkey_is_named_and_the_one_it_names_restores() {
    let dir = directory_with_a_pending_passkey_change(false);
    let index = dir.path().join("backups/index.json");
    std::fs::remove_file(&index).unwrap();
    let recover = |arguments: &[&str]| {
        Command::new(client_bin())
            .arg("-d")
            .arg(dir.path())
            .args(["--passkey", "old", "recover"])
            .args(arguments)
            .output()
            .unwrap()
    };
    assert!(recover(&["rebuild-index"]).status.success());
    let point = load_index(&index).unwrap().entries[0].id.clone();
    let restore =
        |archived: &str| recover(&["restore", &point, "--yes", "--archived-passkey", archived]);

    let wrong = restore("old");

    let stderr = String::from_utf8_lossy(&wrong.stderr);
    assert_eq!(wrong.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!("the passkey given does not open backup {point}"))
            && stderr.contains("the new passkey of a change that was interrupted")
            && !stderr.contains("aead"),
        "{stderr}"
    );
    let checked = recover(&["verify", "--full", "--archived-passkey", "old"]);
    let stderr = String::from_utf8_lossy(&checked.stderr);
    assert_eq!(checked.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.starts_with(&format!(
            "error: the passkey given does not open backup {point}"
        )) && !stderr.contains("aead"),
        "{stderr}"
    );
    let right = restore("new");
    assert!(right.status.success(), "{right:?}");
}

#[expect(clippy::unwrap_used, reason = "the test binary's own program runs")]
fn recover(data_dir: &Path, options: &[&str], arguments: &[&str]) -> Output {
    Command::new(client_bin())
        .arg("-d")
        .arg(data_dir)
        .args(options)
        .arg("recover")
        .args(arguments)
        .env_remove("ADAMANTINE_ASKPASS")
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ARCHIVED_PASSKEY")
        .output()
        .unwrap()
}

#[test]
fn recover_rejects_a_foreign_directory_without_changing_it() {
    let dir = common::temp_dir();
    let backups_dir = dir.path().join("backups");
    std::fs::create_dir(&backups_dir).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "keep this content").unwrap();
    std::fs::write(backups_dir.join("mysql-base.bak"), "a dump").unwrap();
    std::fs::write(backups_dir.join("index.json"), "another program's").unwrap();
    let before = backup_files(&backups_dir);

    for arguments in [&["rebuild-index"][..], &["restore", "mysql", "--yes"]] {
        let output = recover(dir.path(), &["--no-encrypt"], arguments);

        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("does not appear to be an Adamantine Chat data directory"),
            "{output:?}"
        );
        assert!(backup_files(&backups_dir) == before, "{arguments:?}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}

#[test]
fn a_rebuild_that_can_use_no_file_names_the_way_on_when_nobody_can_be_asked() {
    for old_index in [None, Some("{")] {
        let dir = common::temp_dir();
        common::seed_persona_db(&dir.path().join("data.db"));
        create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        let backups_dir = dir.path().join("backups");
        let index = backups_dir.join("index.json");
        let name = load_index(&index).unwrap().entries[0].filename.clone();
        std::fs::write(backups_dir.join(&name), "damaged").unwrap();
        if let Some(old_index) = old_index {
            std::fs::write(&index, old_index).unwrap();
        }
        let before = backup_files(&backups_dir);

        let output = recover(dir.path(), &["--no-encrypt"], &["rebuild-index"]);

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        let way_on = format!(
            "to replace it anyway, run `{} recover rebuild-index` in a terminal",
            cli_command(dir.path())
        );
        assert!(way_on.contains(" --no-encrypt recover"), "{way_on}");
        assert!(
            stderr.contains(&format!("skipping {name}: ")) && stderr.contains(&way_on),
            "{stderr}"
        );
        let mut after = backup_files(&backups_dir);
        let copies: Vec<_> = after
            .extract_if(.., |name, _| !before.contains_key(name))
            .map(|(_, bytes)| bytes)
            .collect();
        assert_eq!(copies, [before[index.file_name().unwrap()].clone()]);
        assert!(after == before, "{old_index:?}");
    }
}

/// Saving the rebuilt index is what confirming it in a terminal does. A file that comes later can
/// still be one the index should list.
#[test]
fn an_empty_index_that_was_confirmed_is_not_to_be_rebuilt_again_until_another_file_comes() {
    let dir = common::temp_dir();
    common::seed_persona_db(&dir.path().join("data.db"));
    create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
    let backups_dir = dir.path().join("backups");
    let index = load_index(&backups_dir.join("index.json")).unwrap();
    let file = backups_dir.join(&index.entries[0].filename);
    let usable = std::fs::read(&file).unwrap();
    std::fs::write(&file, "damaged").unwrap();
    let Rebuild::Ready(rebuilt) =
        rebuild_backup_index(dir.path(), None, &OperationProgress::default()).unwrap()
    else {
        panic!("the rebuild was cancelled");
    };
    assert!(rebuilt.needs_confirming());
    rebuilt.save().unwrap();

    let listed = recover(dir.path(), &["--no-encrypt"], &["list"]);

    let stderr = String::from_utf8_lossy(&listed.stderr);
    assert!(listed.status.success(), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&listed.stdout),
        "No backup points found.\n"
    );
    assert!(
        stderr.contains("1 backup file") && !stderr.contains("rebuild-index"),
        "{stderr}"
    );

    std::fs::write(backups_dir.join("20260414T153000.123Z-base.bak"), usable).unwrap();
    let listed = recover(dir.path(), &["--no-encrypt"], &["list"]);
    let stderr = String::from_utf8_lossy(&listed.stderr);
    assert!(
        !listed.status.success() && stderr.contains("rebuild-index"),
        "{stderr}"
    );
}

#[test]
fn a_lost_salt_is_named_by_every_command_that_needs_a_key() {
    let dir = directory_with_a_pending_passkey_change(false);
    let rebuilt = recover(dir.path(), &["--passkey", "old"], &["rebuild-index"]);
    assert!(rebuilt.status.success(), "{rebuilt:?}");
    let index = load_index(&dir.path().join("backups/index.json")).unwrap();
    let point = index.entries[0].id.clone();
    for lost in [".salt", "data.db"] {
        std::fs::remove_file(dir.path().join(lost)).unwrap();
    }
    let before = backup_files(&dir.path().join("backups"));
    let restore = ["restore", point.as_str(), "--yes"];
    let archived = ["--archived-passkey", "old"];
    let passkey = ["--passkey", "old"];
    for (options, arguments) in [
        (&[][..], &["verify", "--full"][..]),
        (&[], &[&["verify", "--full"], &archived[..]].concat()),
        (&[], &restore),
        (&[], &[&restore[..], &archived].concat()),
        (&passkey, &["verify", "--full"]),
        (&passkey, &restore),
        (&passkey, &["rebuild-index"]),
        (&[], &["rebuild-index"]),
    ] {
        let output = recover(dir.path(), options, arguments);

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{options:?} {arguments:?}");
        assert!(
            stderr.contains(".salt is missing, and no encrypted backup opens without it")
                || stderr.contains(
                    "has no .salt file, so it is either not encrypted or has lost that file, \
                     without which no encrypted backup opens"
                ),
            "{options:?} {arguments:?}: {stderr}"
        );
        assert!(!dir.path().join(".salt").exists(), "{arguments:?}");
        assert!(
            backup_files(&dir.path().join("backups")) == before,
            "{options:?} {arguments:?}"
        );
        assert!(!stderr.contains("to replace it anyway"), "{stderr}");
    }
}

#[test]
fn a_damaged_passkey_change_journal_is_reported_with_steps_that_bring_the_backups_back() {
    for (rekeyed, passkey, database_lost) in [
        (false, "old", false),
        (true, "new", false),
        (true, "old", true),
        (true, "new", true),
    ] {
        let dir = directory_with_a_pending_passkey_change(rekeyed);
        if database_lost {
            std::fs::remove_file(dir.path().join("data.db")).unwrap();
        }
        let backups_dir = dir.path().join("backups");
        let journal = journal_path(&backups_dir);
        std::fs::write(&journal, "{").unwrap();
        let point = load_index(&backups_dir.join("index.json")).unwrap().entries[0]
            .id
            .clone();
        let before = backup_files(&backups_dir);
        let options = ["--passkey", passkey];
        let restore = ["restore", point.as_str(), "--yes"];
        let steps = format!(
            "(2) move {} out of it, (3) rebuild the backup index",
            journal.display()
        );

        let listed = recover(dir.path(), &options, &["list"]);
        let stderr = String::from_utf8_lossy(&listed.stderr);
        assert!(listed.status.success(), "{stderr}");
        assert!(String::from_utf8_lossy(&listed.stdout).contains(&point));
        assert!(
            stderr.starts_with("Warning: ") && stderr.contains(&steps),
            "{stderr}"
        );
        for arguments in [&restore[..], &["verify"], &["rebuild-index"]] {
            let output = recover(dir.path(), &options, arguments);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                !output.status.success() && stderr.contains(&steps),
                "{arguments:?}: {stderr}"
            );
        }
        assert!(backup_files(&backups_dir) == before);

        std::fs::rename(&journal, dir.path().join("journal")).unwrap();
        for arguments in [&["rebuild-index"][..], &restore] {
            let output = recover(dir.path(), &options, arguments);
            assert!(output.status.success(), "{passkey}: {output:?}");
        }
    }
}

#[test]
fn a_pending_passkey_change_refuses_the_passkey_that_does_not_open_the_database() {
    for (rekeyed, opening, other, cut_short) in [
        (false, "old", "new", false),
        (true, "new", "old", false),
        (false, "old", "new", true),
        (true, "new", "old", true),
    ] {
        let dir = directory_with_a_pending_passkey_change(rekeyed);
        if cut_short {
            cut_database_short(dir.path());
        }
        let backups_dir = dir.path().join("backups");
        let point = load_index(&backups_dir.join("index.json"))
            .expect("load backup index")
            .entries[0]
            .id
            .clone();
        let recover = |passkey: &str, args: &[&str]| {
            let output = Command::new(client_bin())
                .arg("-d")
                .arg(dir.path())
                .args(["--passkey", passkey, "recover"])
                .args(args)
                .output()
                .expect("spawn recovery command");
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            (output.status.success(), stderr)
        };
        let restore = ["restore", point.as_str(), "--yes"];
        let before = backup_files(&backups_dir);

        for args in [&restore[..], &["rebuild-index"]] {
            let (succeeded, stderr) = recover(other, args);
            assert!(!succeeded, "{other} {args:?}");
            assert!(
                stderr.starts_with("Error: a passkey change was interrupted, and this passkey"),
                "{other} {args:?}: {stderr}"
            );
            assert!(backup_files(&backups_dir) == before, "{other} {args:?}");
        }
        for args in [&["rebuild-index"][..], &restore] {
            let (succeeded, stderr) = recover(opening, args);
            assert!(succeeded, "{opening} {args:?}: {stderr}");
        }
    }
}

#[test]
fn an_older_builds_index_copy_does_not_block_a_restore_over_a_database_cut_short() {
    let dir = directory_with_a_pending_passkey_change(false);
    let backups_dir = dir.path().join("backups");
    std::fs::copy(backups_dir.join("index.json"), sidecar_path(&backups_dir)).unwrap();
    std::fs::remove_file(journal_path(&backups_dir)).unwrap();
    cut_database_short(dir.path());
    let point = load_index(&backups_dir.join("index.json")).unwrap().entries[0]
        .id
        .clone();

    let output = Command::new(client_bin())
        .arg("-d")
        .arg(dir.path())
        .args(["--passkey", "old", "recover", "restore", &point, "--yes"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
}

#[expect(
    clippy::expect_used,
    reason = "test fixtures contain readable backup files and subprocesses must run"
)]
fn assert_refuses_maintenance(data_dir: &Path, encryption_args: &[&str], commands: &[&[&str]]) {
    let message = format!(
        "The backup index needs maintenance; unlock this data directory in Adamantine Chat or, if \
         it does not open, run `{} recover rebuild-index`, then run this again",
        cli_command(data_dir)
    );
    let _writer_lock = WriterLock::acquire(data_dir).expect("hold app writer lock");
    let backups_dir = data_dir.join("backups");
    let before = backup_files(&backups_dir);
    let logs = common::temp_dir();
    for (number, &args) in commands.iter().enumerate() {
        let log = logs.path().join(number.to_string());
        let output = Command::new(client_bin())
            .arg("-d")
            .arg(data_dir)
            .arg("--debug")
            .arg(&log)
            .args(encryption_args)
            .arg("recover")
            .args(args)
            .output()
            .expect("spawn recovery command");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let unchanged = backup_files(&backups_dir) == before;
        let maintenance_message = stderr.trim_end().strip_prefix("Error: ") == Some(&message);
        assert!(
            !output.status.success() && unchanged && stdout.is_empty() && maintenance_message,
            "{args:?}: status={}, backups unchanged={unchanged}, stdout={stdout:?}, stderr={stderr:?}",
            output.status
        );
        let log = std::fs::read_to_string(log).expect("read debug log");
        assert!(
            log.contains("recover.maintenance_refused"),
            "{args:?}: {log}"
        );
    }
}

#[expect(
    clippy::expect_used,
    reason = "the fixture backups directory must be readable"
)]
fn backup_files(backups_dir: &Path) -> BTreeMap<OsString, Vec<u8>> {
    std::fs::read_dir(backups_dir)
        .expect("read backups directory")
        .map(|entry| {
            let entry = entry.expect("read backup directory entry");
            let bytes = std::fs::read(entry.path()).expect("read backup file");
            (entry.file_name(), bytes)
        })
        .collect()
}

#[test]
fn recover_restore_round_trip() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    let alice = common::seed_persona_db(&db_path);

    let config = BackupConfig::default();
    create_snapshot(data_dir, None, &config).expect("snapshot after seeding alice");

    let index_path = data_dir.join("backups").join("index.json");
    let index = load_index(&index_path).expect("load index");
    let snapshot_id = index.entries[0].id.clone();

    {
        let mut db = Database::open(&db_path, None).expect("open db for mutation");
        db.insert_persona(&PersonaFile {
            name: "bob".to_owned(),
            persona: "wise".to_owned(),
        })
        .expect("insert bob");
        db.delete_persona(&alice).expect("delete alice");
    }

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "recover",
            "restore",
            &snapshot_id,
            "--yes",
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&db_path, None).expect("reopen db after restore");
    let personas = db.list_personas().expect("list personas");
    assert_eq!(
        personas,
        vec![(alice, "alice".to_owned())],
        "restored db must match original state"
    );
}

#[test]
fn recover_rebuild_index_after_index_deletion() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    common::seed_persona_db(&db_path);

    let config = BackupConfig::default();
    create_snapshot(data_dir, None, &config).expect("first snapshot");
    create_snapshot(data_dir, None, &config).expect("second snapshot");

    let index_path = data_dir.join("backups").join("index.json");
    std::fs::remove_file(&index_path).expect("remove index.json");

    let rebuild_output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "recover",
            "rebuild-index",
        ])
        .output()
        .expect("spawn client");
    assert!(
        rebuild_output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&rebuild_output.stderr)
    );

    let list_output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "recover",
            "list",
        ])
        .output()
        .expect("spawn client");
    assert!(
        list_output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&list_output.stderr)
    );
    let stdout = String::from_utf8_lossy(&list_output.stdout);
    assert!(
        stdout.contains('T') && stdout.contains('Z'),
        "expected backup entries in list after rebuild, got: {stdout}"
    );
}

#[test]
fn recover_rebuild_index_preserves_diff_restore_points() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    let alice = common::seed_persona_db(&db_path);

    let config = BackupConfig::default();
    create_snapshot(data_dir, None, &config).expect("base snapshot");

    let bob_persona_id = {
        let db = Database::open(&db_path, None).expect("open db for diff mutation");
        db.insert_persona(&PersonaFile {
            name: "bob".to_owned(),
            persona: "wise".to_owned(),
        })
        .expect("insert bob")
    };

    std::thread::sleep(std::time::Duration::from_secs(1));
    create_snapshot(data_dir, None, &config).expect("diff snapshot");

    let index_path = data_dir.join("backups").join("index.json");
    let original_index = load_index(&index_path).expect("load original index");
    let diff_id = original_index
        .entries
        .iter()
        .find(|entry| entry.entry_type == adamantine_backup::index::BackupType::Diff)
        .expect("diff entry")
        .id
        .clone();

    std::fs::remove_file(&index_path).expect("remove index.json");

    let rebuild_output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "recover",
            "rebuild-index",
        ])
        .output()
        .expect("spawn client");
    assert!(
        rebuild_output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&rebuild_output.stderr)
    );

    {
        let db = Database::open(&db_path, None).expect("open db for post-diff mutation");
        db.insert_persona(&PersonaFile {
            name: "carol".to_owned(),
            persona: "calm".to_owned(),
        })
        .expect("insert carol");
    }

    let restore_output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "recover",
            "restore",
            &diff_id,
            "--yes",
        ])
        .output()
        .expect("spawn client");
    assert!(
        restore_output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&restore_output.stderr)
    );

    let db = Database::open(&db_path, None).expect("reopen db after restore");
    let personas = db.list_personas().expect("list personas");
    assert_eq!(
        personas,
        vec![
            (alice, "alice".to_owned()),
            (bob_persona_id, "bob".to_owned()),
        ],
        "restore after rebuild must preserve diff snapshot state"
    );
}

#[test]
fn recover_refuses_legacy_dir_with_data_db_and_no_salt() {
    let dir = common::temp_dir();
    let data_dir = dir.path();

    let sessions_dir = data_dir.join("sessions");
    std::fs::create_dir(&sessions_dir).unwrap();
    std::fs::write(sessions_dir.join("session.json"), "{}").unwrap();
    std::fs::write(data_dir.join("data.db"), b"pretend encrypted database").unwrap();

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "recover", "list"])
        .output()
        .expect("spawn client");
    assert!(
        !output.status.success(),
        "expected recover to refuse a legacy dir whose data.db is unpaired with .salt; \
         stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(".salt") && stderr.contains("data.db"),
        "expected error to mention missing .salt alongside data.db, got: {stderr}"
    );
}

/// A data directory under passkey `pw-b` whose backups hold a chain taken under another
/// directory's passkey, with the temporary directory of that other one.
#[expect(
    clippy::expect_used,
    reason = "the fixture directories, keys and backups must be creatable"
)]
fn foreign_chain_dir() -> (tempfile::TempDir, tempfile::TempDir) {
    let dir_a = common::temp_dir();
    let data_dir_a = dir_a.path();
    let salt_a = adamantine_core::crypto::load_or_create_salt(&data_dir_a.join(".salt"))
        .expect("create dir_a salt");
    let key_a =
        adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new("pw-a".into()), &salt_a)
            .expect("derive dir_a key");
    let db_path_a = data_dir_a.join("data.db");
    {
        let db = Database::open(&db_path_a, Some(key_a.db_key())).expect("open encrypted dir_a db");
        db.insert_persona(&adamantine_core::persona::PersonaFile {
            name: "alice".to_owned(),
            persona: "curious".to_owned(),
        })
        .expect("insert alice into dir_a db");
    }
    create_snapshot(data_dir_a, Some(&key_a), &BackupConfig::default()).expect("snapshot dir_a");

    let dir_b = common::temp_dir();
    let data_dir_b = dir_b.path();
    let salt_b = adamantine_core::crypto::load_or_create_salt(&data_dir_b.join(".salt"))
        .expect("create dir_b salt");
    let key_b = adamantine_core::crypto::derive_key("pw-b", &salt_b).expect("derive dir_b key");
    {
        let _db = Database::open(&data_dir_b.join("data.db"), Some(&key_b))
            .expect("create dir_b encrypted db");
    }

    let backups_b = data_dir_b.join("backups");
    std::fs::create_dir_all(&backups_b).expect("create dir_b backups");
    let backups_a = data_dir_a.join("backups");
    for entry in std::fs::read_dir(&backups_a).expect("read dir_a backups") {
        let src = entry.expect("read dir_a entry").path();
        let dst = backups_b.join(src.file_name().expect("src file name"));
        std::fs::copy(&src, &dst).expect("copy backup file");
    }

    (dir_a, dir_b)
}

#[test]
fn recover_list_labels_archived_chain() {
    let (_dir_a, dir_b) = foreign_chain_dir();
    let data_dir_b = dir_b.path();

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir_b.to_str().unwrap(),
            "--passkey",
            "pw-b",
            "recover",
            "list",
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let archived_pos = stdout
        .find("archived ")
        .unwrap_or_else(|| panic!("expected 'archived ' in stdout, got: {stdout}"));
    let after_archived = &stdout[archived_pos + "archived ".len()..];
    let hex_run: usize = after_archived
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .count();
    assert!(
        hex_run >= 8,
        "expected 8+ hex chars after 'archived ', got {hex_run} in: {stdout}"
    );
}

#[test]
fn recover_no_subcommand_non_tty_prints_help() {
    let dir = common::temp_dir();
    let data_dir = dir.path();

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt", "recover"])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("list")
            || combined.contains("verify")
            || combined.contains("restore")
            || combined.contains("Usage"),
        "expected help output, got: {combined}"
    );
}

#[test]
fn recover_rebuild_index_refuses_regression_and_backs_up() {
    let dir = common::temp_dir();
    let data_dir = dir.path();

    let salt =
        adamantine_core::crypto::load_or_create_salt(&data_dir.join(".salt")).expect("create salt");
    let key = adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new("pw".into()), &salt)
        .expect("derive key");
    {
        let db =
            Database::open(&data_dir.join("data.db"), Some(key.db_key())).expect("open enc db");
        db.insert_persona(&PersonaFile {
            name: "bob".to_owned(),
            persona: "calm".to_owned(),
        })
        .expect("insert bob");
    }
    for _ in 0..2 {
        create_snapshot(data_dir, Some(&key), &BackupConfig::default()).expect("snapshot");
    }

    let backups_dir = data_dir.join("backups");
    let index_before = load_index(&backups_dir.join("index.json")).expect("load index");
    let [_, newer] = index_before.entries.as_slice() else {
        panic!("two points were taken: {index_before:?}");
    };
    std::fs::write(backups_dir.join(&newer.filename), [0u8; 256]).unwrap();

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "recover", "rebuild-index"])
        .env("ADAMANTINE_PASSKEY", "pw")
        .output()
        .expect("run rebuild-index");

    assert!(
        !output.status.success(),
        "rebuild must refuse to replace the index with a smaller one; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("it lists 2 backup points, and the rebuild found 1"),
        "stderr should explain the refusal, got: {stderr}"
    );

    // The live index is untouched, and a timestamped backup copy was written.
    let index_after = load_index(&backups_dir.join("index.json")).expect("reload index");
    assert_eq!(index_after.entries.len(), 2, "live index must be preserved");
    let has_backup = std::fs::read_dir(&backups_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("index.json.") && name.ends_with(".bak")
        });
    assert!(has_backup, "an index.json.<ts>.bak copy must exist");
}

#[test]
fn recover_rebuild_index_recovers_encrypted_backup_end_to_end() {
    let dir = common::temp_dir();
    let data_dir = dir.path();

    let salt =
        adamantine_core::crypto::load_or_create_salt(&data_dir.join(".salt")).expect("create salt");
    let key = adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new("pw".into()), &salt)
        .expect("derive key");
    {
        let db =
            Database::open(&data_dir.join("data.db"), Some(key.db_key())).expect("open enc db");
        db.insert_persona(&PersonaFile {
            name: "carol".to_owned(),
            persona: "wise".to_owned(),
        })
        .expect("insert carol");
    }
    create_snapshot(data_dir, Some(&key), &BackupConfig::default()).expect("snapshot");

    let backups_dir = data_dir.join("backups");
    let before = load_index(&backups_dir.join("index.json")).expect("load index");
    assert_eq!(before.entries.len(), 1, "snapshot produced one entry");

    // Lose the index entirely, so the wrapped DEK now survives only in the base
    // file's self-describing header.
    std::fs::remove_file(backups_dir.join("index.json")).unwrap();

    let output = Command::new(client_bin())
        .args(["-d", data_dir.to_str().unwrap(), "recover", "rebuild-index"])
        .env("ADAMANTINE_PASSKEY", "pw")
        .output()
        .expect("run rebuild-index");

    assert!(
        output.status.success(),
        "rebuild should recover the encrypted base; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let after = load_index(&backups_dir.join("index.json")).expect("reload index");
    assert_eq!(
        after.entries.len(),
        1,
        "the type-3 base must be recovered from its header"
    );
}

#[test]
fn recover_restore_with_passkey_holds_writer_lock_and_removes_sidecars() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    let wal_path = data_dir.join("data.db-wal");
    let shm_path = data_dir.join("data.db-shm");
    let salt =
        adamantine_core::crypto::load_or_create_salt(&data_dir.join(".salt")).expect("create salt");
    let keys = adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new("pw".into()), &salt)
        .expect("derive key set");
    let alice_persona_id = {
        let db = Database::open(&db_path, Some(keys.db_key())).expect("open encrypted db");
        db.insert_persona(&PersonaFile {
            name: "alice".to_owned(),
            persona: "curious".to_owned(),
        })
        .expect("insert alice")
    };
    create_snapshot(data_dir, Some(&keys), &BackupConfig::default()).expect("snapshot");
    let snapshot_id = load_index(&data_dir.join("backups").join("index.json"))
        .expect("load index")
        .entries[0]
        .id
        .clone();

    let live = Database::open(&db_path, Some(keys.db_key())).expect("reopen encrypted db");
    let bob_persona_id = live
        .insert_persona(&PersonaFile {
            name: "bob".to_owned(),
            persona: "wise".to_owned(),
        })
        .expect("insert bob into the live wal");
    let db_bytes = std::fs::read(&db_path).expect("read live db");
    let wal_bytes = std::fs::read(&wal_path).expect("live wal exists");
    assert!(!wal_bytes.is_empty(), "bob must live only in the wal");
    assert!(shm_path.exists());

    let restore = || {
        Command::new(client_bin())
            .args([
                "-d",
                data_dir.to_str().unwrap(),
                "recover",
                "restore",
                &snapshot_id,
                "--yes",
            ])
            .env("ADAMANTINE_PASSKEY", "pw")
            .output()
            .expect("spawn restore")
    };

    let guard =
        adamantine_app::writer_lock::WriterLock::acquire(data_dir).expect("hold writer lock");
    let refused = restore();
    assert_eq!(
        refused.status.code(),
        Some(4),
        "stderr: {}",
        String::from_utf8_lossy(&refused.stderr)
    );
    assert_eq!(std::fs::read(&db_path).unwrap(), db_bytes);
    assert_eq!(std::fs::read(&wal_path).unwrap(), wal_bytes);
    assert!(shm_path.exists());
    assert!(!data_dir.join("pre_restore").exists());
    drop(guard);

    let restored = restore();
    assert!(
        restored.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&restored.stderr)
    );
    assert!(!wal_path.exists(), "stale wal must be removed");
    assert!(!shm_path.exists(), "stale shm must be removed");
    drop(live);

    let safety_files = std::fs::read_dir(data_dir.join("pre_restore"))
        .expect("pre_restore dir")
        .map(|entry| entry.expect("pre_restore entry").path())
        .collect::<Vec<_>>();
    let safety_db = safety_files
        .iter()
        .find(|path| path.extension().is_some_and(|ext| ext == "db"))
        .expect("safety db");
    let mut safety_wal = safety_db.as_os_str().to_owned();
    safety_wal.push("-wal");
    assert_eq!(std::fs::read(&safety_wal).unwrap(), wal_bytes);

    let db = Database::open(&db_path, Some(keys.db_key())).expect("open restored db with key");
    assert_eq!(
        db.list_personas().expect("list restored personas"),
        vec![(alice_persona_id.clone(), "alice".to_owned())]
    );
    let safety = Database::open(safety_db, Some(keys.db_key())).expect("open safety db");
    assert_eq!(
        safety.list_personas().expect("list safety personas"),
        vec![
            (alice_persona_id.clone(), "alice".to_owned()),
            (bob_persona_id.clone(), "bob".to_owned()),
        ]
    );
}

#[test]
fn an_encrypted_backup_and_restore_write_nothing_to_the_system_temporary_directory() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let salt =
        adamantine_core::crypto::load_or_create_salt(&data_dir.join(".salt")).expect("create salt");
    let keys = adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new("pw".into()), &salt)
        .expect("derive key set");
    drop(Database::open(&data_dir.join("data.db"), Some(keys.db_key())).expect("create the db"));
    create_snapshot(data_dir, Some(&keys), &BackupConfig::default()).expect("snapshot");
    let index = load_index(&data_dir.join("backups/index.json")).expect("load index");
    let copy = data_dir.join("copy.db");
    drop(Database::open(&copy, None).expect("create a plaintext copy to import"));
    let no_such_directory = data_dir.join("missing");

    // An import takes a backup first.
    for command in [
        ["db", "import", "--yes", copy.to_str().unwrap()],
        ["recover", "restore", "--yes", &index.entries[0].id],
    ] {
        let output = Command::new(client_bin())
            .arg("-d")
            .arg(data_dir)
            .args(command)
            .env("ADAMANTINE_PASSKEY", "pw")
            .env("TMPDIR", &no_such_directory)
            .env("TMP", &no_such_directory)
            .env("TEMP", &no_such_directory)
            .output()
            .expect("spawn admc");

        assert!(
            output.status.success(),
            "{command:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let index = load_index(&data_dir.join("backups/index.json")).expect("load index");
    assert_eq!(index.entries.len(), 2, "the import took a backup");
}

#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a test helper fails the test when its archived backup fixture cannot be built"
)]
fn recover_directory_with_archived_backup() -> tempfile::TempDir {
    let dir_b = common::temp_dir();
    let data_dir_b = dir_b.path();
    let salt = adamantine_core::crypto::load_or_create_salt(&data_dir_b.join(".salt"))
        .expect("create dir_b salt");
    let key_b = adamantine_core::crypto::derive_key("pw-b", &salt).expect("derive dir_b key");
    drop(Database::open(&data_dir_b.join("data.db"), Some(&key_b)).expect("open dir_b db"));

    // The archived chain was written under an earlier passkey; the salt does not change.
    let dir_a = common::temp_dir();
    let data_dir_a = dir_a.path();
    let key_a =
        adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new("pw-a".into()), &salt)
            .expect("derive dir_a key");
    drop(Database::open(&data_dir_a.join("data.db"), Some(key_a.db_key())).expect("open dir_a db"));
    create_snapshot(data_dir_a, Some(&key_a), &BackupConfig::default()).expect("snapshot dir_a");

    let backups_b = data_dir_b.join("backups");
    std::fs::create_dir_all(&backups_b).expect("create dir_b backups");
    for entry in std::fs::read_dir(data_dir_a.join("backups")).expect("read dir_a backups") {
        let src = entry.expect("read dir_a entry").path();
        std::fs::copy(&src, backups_b.join(src.file_name().unwrap())).expect("copy backup file");
    }

    dir_b
}

#[test]
fn recover_verify_rejects_an_empty_archived_passkey() {
    let dir = recover_directory_with_archived_backup();
    let output = Command::new(client_bin())
        .arg("-d")
        .arg(dir.path())
        .args([
            "--passkey",
            "pw-b",
            "recover",
            "verify",
            "--full",
            "--archived-passkey",
            "",
        ])
        .env_remove("ADAMANTINE_ASKPASS")
        .output()
        .expect("spawn verify");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("no passkey provided"), "{stderr}");
    assert!(output.stdout.is_empty());
}

#[cfg(unix)]
#[test]
fn recover_verify_asks_askpass_for_the_current_and_the_archived_passkey() {
    let dir_b = recover_directory_with_archived_backup();
    let data_dir_b = dir_b.path();
    let tools = common::temp_dir();
    let prompt_log = tools.path().join("prompts");
    let askpass = common::askpass_script(
        tools.path(),
        &format!(
            "echo \"$ADAMANTINE_ASKPASS_PROMPT\" >> '{}'\n\
             case \"$ADAMANTINE_ASKPASS_PROMPT\" in *archived*) echo pw-a;; *) echo pw-b;; esac",
            prompt_log.display()
        ),
    );

    let output = Command::new(client_bin())
        .env("ADAMANTINE_ASKPASS", &askpass)
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ARCHIVED_PASSKEY")
        .stdin(std::process::Stdio::null())
        .args([
            "-d",
            data_dir_b.to_str().unwrap(),
            "recover",
            "verify",
            "--full",
        ])
        .output()
        .expect("spawn verify");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(
        !stderr.contains("passkey: "),
        "terminal was prompted: {stderr}"
    );
    let prompts = std::fs::read_to_string(prompt_log).expect("askpass ran");
    assert_eq!(
        prompts.lines().collect::<Vec<_>>(),
        [
            "Adamantine Chat passkey",
            "Adamantine Chat archived passkey"
        ]
    );
}

/// Makes the one backup of `data_dir` a backup from before presets were in the database, then
/// upgrades the live database, importing two presets of the user's own.
#[expect(
    clippy::expect_used,
    reason = "a test helper fails the test when its fixture cannot be built"
)]
fn back_up_before_the_preset_import(data_dir: &Path) -> String {
    let db_path = data_dir.join("data.db");
    common::seed_persona_db(&db_path);
    let connection = rusqlite::Connection::open(&db_path).expect("database opens");
    rewind_schema(&connection, 15).expect("schema is rewound to before the preset import");
    create_snapshot(data_dir, None, &BackupConfig::default()).expect("snapshot");
    let inputs = MigrationInputs {
        preset_files: PresetFiles {
            instruct: vec![InstructPreset {
                name: "Mine".to_owned(),
                ..InstructPreset::default()
            }],
            reasoning: vec![ReasoningPreset {
                name: "DeepSeek".to_owned(),
                prefix: "<mine>".to_owned(),
                ..ReasoningPreset::default()
            }],
            ..PresetFiles::default()
        },
        ..MigrationInputs::default()
    };
    drop(Database::open_with_inputs(&db_path, None, &inputs).expect("the live database upgrades"));
    load_index(&data_dir.join("backups").join("index.json"))
        .expect("load index")
        .entries[0]
        .id
        .clone()
}

#[expect(
    clippy::expect_used,
    reason = "a test helper fails the test when the binary cannot be run"
)]
fn restore(data_dir: &Path, arguments: &[&str]) -> Output {
    Command::new(client_bin())
        .args(["-d", data_dir.to_str().expect("utf-8 path"), "--no-encrypt"])
        .args(["recover", "restore"])
        .args(arguments)
        .output()
        .expect("spawn client")
}

#[expect(
    clippy::expect_used,
    reason = "a test helper fails the test when the database cannot be read"
)]
fn schema_version(db_path: &Path) -> i64 {
    rusqlite::Connection::open(db_path)
        .expect("database opens")
        .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
            row.get(0)
        })
        .expect("the schema version is read")
}

/// The number of safety copies a restore left in `pre_restore`: its `.db` files, since a copy
/// keeps the live database's `-wal` and `-shm` sidecars beside it.
#[expect(
    clippy::expect_used,
    reason = "a test helper fails the test when the safety copies cannot be listed"
)]
fn safety_copy_count(data_dir: &Path) -> usize {
    std::fs::read_dir(data_dir.join("pre_restore"))
        .expect("the pre_restore directory is listed")
        .filter(|entry| {
            entry
                .as_ref()
                .expect("a pre_restore entry is read")
                .path()
                .extension()
                .is_some_and(|extension| extension == "db")
        })
        .count()
}

#[test]
fn restoring_a_backup_from_before_the_preset_import_is_refused() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let snapshot_id = back_up_before_the_preset_import(data_dir);
    let live = std::fs::read(data_dir.join("data.db")).unwrap();

    let output = restore(data_dir, &[&snapshot_id, "--yes"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(
        stderr.contains(
            "this backup predates data in the database that restoring it would discard \
             (instruct presets: 1, context presets: 0, reasoning presets: 1, regex rules: 0, \
             macros: 0)"
        ),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "{} recover restore {snapshot_id} --discard-newer-data",
            cli_command(data_dir)
        )),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read(data_dir.join("data.db")).unwrap(), live);
    assert!(!data_dir.join("pre_restore").exists());
}

#[test]
fn a_backup_from_before_sampling_presets_is_refused_for_the_sampling_presets_alone() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    common::seed_persona_db(&db_path);
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    rewind_schema(&connection, 13).unwrap();
    create_snapshot(data_dir, None, &BackupConfig::default()).unwrap();
    let snapshot_id = load_index(&data_dir.join("backups").join("index.json"))
        .unwrap()
        .entries[0]
        .id
        .clone();
    let live = Database::open(&db_path, None).unwrap();
    for name in ["One", "Two", "Three", "Four", "Five"] {
        live.insert_sampling_preset(uuid::Uuid::new_v4(), name, &SamplingParams::default())
            .unwrap();
    }
    drop(live);

    let output = restore(data_dir, &[&snapshot_id, "--yes"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(
        stderr.contains(
            "this backup predates data in the database that restoring it would discard \
             (sampling presets: 5, instruct presets: 0, context presets: 0, reasoning presets: 0, \
             regex rules: 0, macros: 0)"
        ),
        "stderr: {stderr}"
    );
    assert_eq!(
        Database::open(&db_path, None)
            .unwrap()
            .list_sampling_presets()
            .unwrap()
            .len(),
        6
    );
}

#[test]
fn discard_newer_data_and_its_old_name_restore_a_backup_from_before_the_preset_import() {
    for flag in ["--discard-newer-data", "--discard-presets"] {
        let dir = common::temp_dir();
        let data_dir = dir.path();
        let snapshot_id = back_up_before_the_preset_import(data_dir);

        let output = restore(data_dir, &[&snapshot_id, "--yes", flag]);

        assert!(
            output.status.success(),
            "{flag} stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(schema_version(&data_dir.join("data.db")), 15, "{flag}");
        assert_eq!(safety_copy_count(data_dir), 1, "{flag}");
    }
}

#[test]
fn a_restored_older_backup_opens_with_each_chats_characters() {
    let seed_3x =
        "INSERT INTO characters (slug, name, description, personality, scenario, first_mes,
             mes_example, system_prompt, post_history_instructions, alternate_greetings,
             created_at, updated_at)
         VALUES ('ada', 'Ada', '', '', '', '', '', '', '', '[]', 'then', 'then');
         INSERT INTO sessions (id, character, created_at, updated_at) VALUES
             ('solo', 'ada', 'then', 'then'), ('orphan', 'Gone', 'then', 'then'),
             ('last member', NULL, 'then', 'then'), ('blank', NULL, 'then', 'then');
         INSERT INTO session_characters (session_id, slug, attach_index) VALUES
             ('solo', 'ada', 0), ('last member', 'Gone', 0), ('last member', 'ada', 1);";
    let seed_v27 = "INSERT INTO characters (id, name, name_key, alternate_greetings, created_at,
             updated_at, deleted_at)
         VALUES
             ('6f1d0c56-3f0a-4c55-9d52-0d6c3f6e0a01', 'Ada', 'ada', '[]', 'then', 'then', NULL),
             ('6f1d0c56-3f0a-4c55-9d52-0d6c3f6e0a02', 'Gone', 'gone', '[]', 'then', 'then', 'then');
         INSERT INTO sessions (id, character_id, created_at, updated_at) VALUES
             ('solo', '6f1d0c56-3f0a-4c55-9d52-0d6c3f6e0a01', 'then', 'then'),
             ('orphan', '6f1d0c56-3f0a-4c55-9d52-0d6c3f6e0a02', 'then', 'then'),
             ('last member', NULL, 'then', 'then'), ('blank', NULL, 'then', 'then');
         INSERT INTO session_characters (session_id, character_id, attach_index)
         VALUES ('last member', '6f1d0c56-3f0a-4c55-9d52-0d6c3f6e0a01', 1);";
    for (version, seed) in [(OLDEST_REWINDABLE_VERSION, seed_3x), (27, seed_v27)] {
        let dir = common::temp_dir();
        let data_dir = dir.path();
        let db_path = data_dir.join("data.db");
        drop(Database::open(&db_path, None).unwrap());
        let connection = rusqlite::Connection::open(&db_path).unwrap();
        rewind_schema(&connection, version).unwrap();
        connection.execute_batch(seed).unwrap();
        drop(connection);
        create_snapshot(data_dir, None, &BackupConfig::default()).unwrap();
        let index = load_index(&data_dir.join("backups/index.json")).unwrap();
        let live = Database::open(&db_path, None).unwrap();
        live.execute_batch("DELETE FROM sessions").unwrap();
        drop(live);

        let output = restore(data_dir, &[&index.entries[0].id, "--yes"]);

        assert!(
            output.status.success(),
            "schema {version}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(schema_version(&db_path), version);
        let db = Database::open(&db_path, None).unwrap();
        for (id, character, refusal) in [
            ("solo", Some("Ada"), None),
            (
                "orphan",
                Some("Gone"),
                Some(
                    "this session's character \"Gone\" was deleted; choose another \
                     character to continue it",
                ),
            ),
            ("last member", Some("Ada"), None),
            ("blank", None, None),
        ] {
            let session = db.load_session(id).unwrap();
            let name = session
                .character()
                .map(|id| db.load_character_name(id).unwrap());
            assert_eq!(name.as_deref(), character, "schema {version}: {id}");
            assert_eq!(
                session.chat_mode,
                ChatMode::RoundRobin,
                "schema {version}: {id} stored no speaker mode"
            );
            let deleted = deleted_cast(&session, &db).unwrap();
            assert_eq!(
                deleted.map(|cast| cast.to_string()).as_deref(),
                refusal,
                "schema {version}: {id}"
            );
        }
    }
}

#[test]
fn restoring_a_backup_from_before_macros_requires_discard_newer_data() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    common::seed_persona_db(&db_path);
    let connection = rusqlite::Connection::open(&db_path).unwrap();
    rewind_schema(&connection, 24).unwrap();
    drop(connection);
    create_snapshot(data_dir, None, &BackupConfig::default()).unwrap();
    let index = load_index(&data_dir.join("backups/index.json")).unwrap();
    let snapshot_id = &index.entries[0].id;
    let live = Database::open(&db_path, None).unwrap();
    for name in ["greet", "summarize"] {
        live.insert_macro(&Macro {
            name: name.to_owned(),
            template: "{{}}".to_owned(),
        })
        .unwrap();
    }
    drop(live);
    let live_bytes = std::fs::read(&db_path).unwrap();

    let output = restore(data_dir, &[snapshot_id, "--yes"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "expected restore to refuse discarding two macros, stdout: {stdout}, stderr: {stderr}"
    );
    assert!(
        !stdout.contains("completed successfully"),
        "stdout: {stdout}"
    );
    assert!(
        stderr.contains(
            "this backup predates data in the database that restoring it would discard (macros: 2)"
        ),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "{} recover restore {snapshot_id} --discard-newer-data",
            cli_command(data_dir)
        )),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read(&db_path).unwrap(), live_bytes);
    assert!(!data_dir.join("pre_restore").exists());

    let output = restore(data_dir, &[snapshot_id, "--yes", "--discard-newer-data"]);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(schema_version(&db_path), 24);
    assert_eq!(safety_copy_count(data_dir), 1);
}

#[test]
fn restore_help_names_discard_newer_data_and_hides_its_old_name() {
    let output = Command::new(client_bin())
        .args(["recover", "restore", "--help"])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("--discard-newer-data"), "stdout: {stdout}");
    assert!(!stdout.contains("--discard-presets"), "stdout: {stdout}");
}

#[test]
fn recover_list_says_the_size_of_a_point_rebuild_index_could_not_read_is_unknown() {
    let (_dir_a, dir_b) = foreign_chain_dir();
    let data_dir_b = dir_b.path();
    std::fs::remove_file(data_dir_b.join("backups").join("index.json")).expect("remove index");
    let recover = |command: &str| {
        let output = Command::new(client_bin())
            .args([
                "-d",
                data_dir_b.to_str().unwrap(),
                "--passkey",
                "pw-b",
                "recover",
                command,
            ])
            .output()
            .expect("spawn client");
        assert!(
            output.status.success(),
            "recover {command} stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    recover("rebuild-index");

    let listed = recover("list");
    let row = listed
        .lines()
        .find(|line| line.contains("archived unknown"))
        .unwrap_or_else(|| panic!("expected a point of an unknown key, got: {listed}"));
    assert!(
        row.matches("unknown").count() == 2,
        "expected an unknown plain size beside the unknown key, got: {row}"
    );
}
