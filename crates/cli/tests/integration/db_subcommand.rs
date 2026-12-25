use crate::common;

use std::io::Write as _;
use std::process::{Command, Stdio};

use adamantine_app::writer_lock::WriterLock;
use adamantine_core::persona::PersonaFile;
use adamantine_storage::db::Database;
use adamantine_storage::db::migrations::rewind::{rewind_schema, stamp_newer_schema};
use common::client_bin;

#[test]
fn import_rejects_schema_version_mismatch() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    common::seed_persona_db(&db_path);

    let bad = dir.path().join("bad.db");
    {
        let bad_conn = rusqlite::Connection::open(&bad).unwrap();
        bad_conn
            .execute_batch(
                "CREATE TABLE schema_version (version INTEGER NOT NULL); \
                 INSERT INTO schema_version (version) VALUES (999);",
            )
            .unwrap();
    }

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "import",
            "--yes",
            bad.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");

    assert_eq!(output.status.code(), Some(3), "expected exit code 3");

    let after = Database::open(&db_path, None).expect("open data.db");
    let personas = after.list_personas().expect("list");
    assert_eq!(
        personas.len(),
        1,
        "import must not have touched the live db"
    );
}

/// Rewinds the unencrypted database at `db_path` to schema v11, as a 3.x build left it.
#[expect(
    clippy::expect_used,
    reason = "a test helper fails the test when its fixture cannot be built"
)]
fn rewind_to_schema_v11(db_path: &std::path::Path) {
    drop(Database::open(db_path, None).expect("database is created"));
    let connection = rusqlite::Connection::open(db_path).expect("database opens");
    rewind_schema(&connection, 11).expect("schema is rewound to v11");
}

#[expect(
    clippy::expect_used,
    reason = "a test helper fails the test when the database cannot be read"
)]
fn schema_version(db_path: &std::path::Path) -> i64 {
    rusqlite::Connection::open(db_path)
        .expect("database opens")
        .query_row("SELECT MAX(version) FROM schema_version", [], |row| {
            row.get(0)
        })
        .expect("schema version is readable")
}

#[test]
fn read_only_commands_do_not_create_a_database() {
    let dir = common::temp_dir();
    let dump = common::temp_dir();
    let dump_path = dump.path().join("copy.db");
    let commands: &[&[&str]] = &[
        &["db", "sql", "SELECT 1;"],
        &["db", "dump", dump_path.to_str().unwrap()],
        &["db", "shell"],
        &["search", "alice"],
    ];

    let missing_dir = dir.path().join("not-yet-created");
    for data_dir in [dir.path(), missing_dir.as_path()] {
        for encryption_flag in [None, Some("--no-encrypt")] {
            for command in commands {
                let output = Command::new(client_bin())
                    .arg("-d")
                    .arg(data_dir)
                    .args(encryption_flag)
                    .args(*command)
                    .env_remove("ADAMANTINE_PASSKEY")
                    .env_remove("ADAMANTINE_ASKPASS")
                    .output()
                    .expect("spawn client");

                let stderr = String::from_utf8_lossy(&output.stderr);
                assert_eq!(output.status.code(), Some(1), "{command:?}: {stderr}");
                assert!(
                    stderr.contains(&format!(
                        "no database yet at {}; run a writing command first",
                        data_dir.join("data.db").display()
                    )),
                    "{command:?}: {stderr}"
                );
                assert!(output.stdout.is_empty(), "{command:?}: {:?}", output.stdout);
                assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
                assert!(!dump_path.exists());
            }
        }
    }
}

#[test]
fn read_only_commands_refuse_an_older_schema_and_leave_it_unmigrated() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    rewind_to_schema_v11(&db_path);
    let dump_path = dir.path().join("copy.db");
    let commands: [&[&str]; 4] = [
        &["search", "alice"],
        &["db", "sql", "SELECT 1;"],
        &["db", "dump", "--yes", dump_path.to_str().unwrap()],
        &["db", "shell"],
    ];

    for command in commands {
        let output = Command::new(client_bin())
            .args(["-d", data_dir.to_str().unwrap(), "--no-encrypt"])
            .args(command)
            .stdin(Stdio::null())
            .output()
            .expect("spawn client");

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(5), "{command:?}: {stderr}");
        assert!(
            stderr.contains("run any writing admc command or open the desktop app"),
            "{command:?}: {stderr}"
        );
        assert_eq!(
            schema_version(&db_path),
            11,
            "{command:?} migrated the schema"
        );
    }
    assert!(!dump_path.exists());
}

#[test]
fn every_command_refuses_a_newer_schema_and_writes_nothing() {
    let dir = common::temp_dir();
    let outside = common::temp_dir();
    let db_path = dir.path().join("data.db");
    common::seed_persona_db(&db_path);
    stamp_newer_schema(&rusqlite::Connection::open(&db_path).unwrap()).unwrap();
    let before = std::fs::read(&db_path).unwrap();
    let dump_path = outside.path().join("copy.db");
    let persona_path = outside.path().join("bob.txt");
    std::fs::write(&persona_path, "wise").unwrap();
    let commands: [&[&str]; 8] = [
        &["search", "alice"],
        &["db", "sql", "SELECT 1;"],
        &["db", "shell"],
        &["db", "dump", "--yes", dump_path.to_str().unwrap()],
        &["preset", "list", "--kind", "instruct"],
        &["db", "sql", "--write", "SELECT 1;"],
        &[
            "import",
            "--type",
            "persona",
            persona_path.to_str().unwrap(),
        ],
        &["-m", "hi"],
    ];

    for command in commands {
        let output = Command::new(client_bin())
            .args(["-d", dir.path().to_str().unwrap(), "--no-encrypt"])
            .args(command)
            .stdin(Stdio::null())
            .output()
            .expect("spawn client");

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{command:?}: {stderr}");
        assert!(
            stderr.contains("update the app to open it"),
            "{command:?}: {stderr}"
        );
        assert!(
            std::fs::read(&db_path).unwrap() == before,
            "{command:?} wrote to the database"
        );
    }
    assert!(!dump_path.exists());
    assert!(!dir.path().join("backups").exists());
}

#[test]
fn import_round_trip_unencrypted() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    let alice = common::seed_persona_db(&db_path);

    let dump_path = dir.path().join("dump.db");
    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "dump",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn dump");
    assert!(
        output.status.success(),
        "dump failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let carol = {
        let mut plain = Database::open(&dump_path, None).expect("open dump");
        plain.delete_persona(&alice).expect("delete alice in dump");
        plain
            .insert_persona(&PersonaFile {
                name: "Carol".to_owned(),
                persona: "new".to_owned(),
            })
            .expect("insert carol in dump")
    };

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "import",
            "--yes",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn import");
    assert!(
        output.status.success(),
        "import failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let after = Database::open(&db_path, None).expect("reopen data.db");
    let personas = after.list_personas().expect("list");
    assert_eq!(personas, vec![(carol, "Carol".to_owned())]);
}

#[test]
fn import_backs_up_with_the_users_backup_config() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    common::seed_persona_db(&data_dir.join("data.db"));
    adamantine_backup::snapshot::create_snapshot(
        data_dir,
        None,
        &adamantine_core::config::BackupConfig::default(),
    )
    .expect("the first point is taken");
    // The default ceiling would make the next point a diff of the first; this one forces a base.
    std::fs::write(
        data_dir.join("config.toml"),
        "[backup]\nrebase_hard_ceiling = 0\n",
    )
    .expect("config is written");
    let dump_path = dir.path().join("dump.db");
    let data = data_dir.to_str().unwrap();
    let dump = Command::new(client_bin())
        .args([
            "-d",
            data,
            "--no-encrypt",
            "db",
            "dump",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn dump");
    assert!(
        dump.status.success(),
        "{}",
        String::from_utf8_lossy(&dump.stderr)
    );

    let output = Command::new(client_bin())
        .args([
            "-d",
            data,
            "--no-encrypt",
            "db",
            "import",
            "--yes",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn import");

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let index = adamantine_backup::index::load_index(&data_dir.join("backups").join("index.json"))
        .expect("the backup index reads");
    let types: Vec<_> = index.entries.iter().map(|entry| entry.entry_type).collect();
    assert_eq!(
        types,
        [
            adamantine_backup::index::BackupType::Base,
            adamantine_backup::index::BackupType::Base
        ]
    );
}

#[test]
fn import_failure_leaves_original_intact() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    common::seed_persona_db(&db_path);

    let dump_path = dir.path().join("dump.db");
    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "dump",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn dump");
    assert!(
        output.status.success(),
        "dump failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let original_bytes = std::fs::read(&db_path).expect("read pre-import data.db");

    let blocker = data_dir.join("data.db.import.tmp");
    std::fs::create_dir(&blocker).expect("create blocker dir");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "import",
            "--yes",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn import");
    assert!(!output.status.success(), "import should have failed");

    let after_bytes = std::fs::read(&db_path).expect("read post-import data.db");
    assert_eq!(
        original_bytes, after_bytes,
        "data.db must be byte-identical"
    );
}

#[test]
fn import_creates_backup_first_encrypted() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    let key = common::test_key(data_dir);
    {
        let db = Database::open(&db_path, Some(&key)).expect("open enc");
        db.insert_persona(&PersonaFile {
            name: "Alice".to_owned(),
            persona: "curious".to_owned(),
        })
        .unwrap();
    }

    let dump_path = dir.path().join("dump.db");
    let output = Command::new(client_bin())
        .env("ADAMANTINE_PASSKEY", "test-passkey")
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "db",
            "dump",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn dump");
    assert!(
        output.status.success(),
        "dump failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let backups_before: Vec<_> = std::fs::read_dir(data_dir.join("backups"))
        .map(|rd| rd.flatten().collect())
        .unwrap_or_default();

    let output = Command::new(client_bin())
        .env("ADAMANTINE_PASSKEY", "test-passkey")
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "db",
            "import",
            "--yes",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn import");
    assert!(
        output.status.success(),
        "import failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let backups_after: Vec<_> = std::fs::read_dir(data_dir.join("backups"))
        .expect("backups dir exists after import")
        .flatten()
        .collect();
    assert!(
        backups_after.len() > backups_before.len(),
        "import must create a new backup entry"
    );
}

#[test]
fn writer_lock_refuses_writers_with_pid_but_allows_readers() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    common::seed_persona_db(&data_dir.join("data.db"));
    let guard = WriterLock::acquire(data_dir).unwrap();
    let pid = std::process::id();

    let mut writers = vec![
        vec!["db", "sql", "--write", "SELECT 1;"],
        vec!["db", "shell", "--write", "--private"],
        vec!["db", "import", "--yes", "missing.db"],
        vec!["-m", "hello"],
        vec!["--continue", "missing-session", "-m", "hello"],
        vec!["import", "missing.json"],
        vec!["edit", "character", "missing"],
        vec!["recover", "restore", "--yes", "missing-backup"],
        vec!["recover", "rebuild-index"],
    ];
    if cfg!(debug_assertions) {
        writers.push(vec!["--debug-trigger-destroy-all"]);
    }
    for command in writers {
        let output = Command::new(client_bin())
            .arg("-d")
            .arg(data_dir)
            .arg("--no-encrypt")
            .args(&command)
            .output()
            .expect("spawn writer");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(4), "{command:?}: {stderr}");
        assert!(
            stderr.contains(&format!(
                "another process (pid {pid}) is writing to {}",
                data_dir.display()
            )),
            "{command:?}: {stderr}"
        );
        assert!(output.stdout.is_empty(), "{command:?}: {:?}", output.stdout);
    }

    let dump_path = data_dir.join("dump.db");
    let readers = [
        vec!["db", "sql", "SELECT 1;"],
        vec!["db", "shell", "--private"],
        vec!["db", "dump", dump_path.to_str().unwrap()],
        vec!["search", "alice"],
        vec!["recover", "list"],
        vec!["recover", "verify"],
    ];
    for command in readers {
        let output = Command::new(client_bin())
            .arg("-d")
            .arg(data_dir)
            .arg("--no-encrypt")
            .args(&command)
            .output()
            .expect("spawn reader");
        assert!(
            output.status.success(),
            "{command:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    drop(guard);

    let output = Command::new(client_bin())
        .arg("-d")
        .arg(data_dir)
        .args(["--no-encrypt", "db", "sql", "--write", "SELECT 1;"])
        .output()
        .expect("spawn writer after release");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn writer_lock_protects_directory_before_database_creation() {
    let dir = common::temp_dir();
    let guard = WriterLock::acquire(dir.path()).unwrap();
    let output = Command::new(client_bin())
        .arg("-d")
        .arg(dir.path())
        .args(["--no-encrypt", "db", "sql", "--write", "SELECT 1;"])
        .output()
        .expect("spawn writer before database creation");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(4), "{stderr}");
    assert!(
        stderr.contains(&format!("pid {}", std::process::id())),
        "{stderr}"
    );
    assert!(!dir.path().join("data.db").exists());
    drop(guard);

    let output = Command::new(client_bin())
        .arg("-d")
        .arg(dir.path())
        .args(["--no-encrypt", "db", "sql", "--write", "SELECT 1;"])
        .output()
        .expect("spawn writer with stale lock file");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn writer_lock_refuses_writer_during_encrypted_initialization() {
    let dir = common::temp_dir();
    let _guard = WriterLock::acquire(dir.path()).unwrap();
    std::fs::write(dir.path().join(".salt"), b"initializing").unwrap();
    std::fs::write(dir.path().join("config.toml"), "# migrating config").unwrap();
    std::fs::write(
        dir.path()
            .join("..lock.pid.00000000-0000-4000-8000-000000000001.tmp"),
        "publishing pid",
    )
    .unwrap();
    let output = Command::new(client_bin())
        .arg("-d")
        .arg(dir.path())
        .args([
            "--passkey",
            "test-passkey",
            "db",
            "sql",
            "--write",
            "SELECT 1;",
        ])
        .output()
        .expect("spawn writer during initialization");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(4), "{stderr}");
    assert!(
        stderr.contains(&format!("pid {}", std::process::id())),
        "{stderr}"
    );
    assert!(!dir.path().join("data.db").exists());
}

#[test]
fn dump_allows_an_active_sqlite_writer() {
    let dir = common::temp_dir();
    common::seed_persona_db(&dir.path().join("data.db"));
    let holder = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE;").unwrap();

    let dump_path = dir.path().join("dump.db");
    let output = Command::new(client_bin())
        .arg("-d")
        .arg(dir.path())
        .args(["--no-encrypt", "db", "dump"])
        .arg(&dump_path)
        .output()
        .expect("spawn dump");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(dump_path.exists());
}

#[test]
fn sql_read_only_rejects_update() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    common::seed_persona_db(&data_dir.join("data.db"));

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "sql",
            "UPDATE personas SET name = 'X' WHERE name = 'alice';",
        ])
        .output()
        .expect("spawn client");
    assert!(!output.status.success(), "expected failure exit code");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("readonly") || stderr.contains("read-only"),
        "expected readonly error, got: {stderr}"
    );
}

#[test]
fn sql_write_allows_update() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    let alice = common::seed_persona_db(&db_path);

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "sql",
            "--write",
            "UPDATE personas SET name = 'AliceX' WHERE name = 'alice';",
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "exit status: {:?}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );

    let db = Database::open(&db_path, None).expect("open db");
    let loaded = db.load_persona(&alice).expect("load alice");
    assert_eq!(loaded.name, "AliceX");
}

#[test]
fn sql_runs_one_statement_with_or_without_its_semicolon_and_names_what_else_it_got() {
    let dir = common::temp_dir();
    common::seed_persona_db(&dir.path().join("data.db"));

    for (query, expected) in [
        ("SELECT 1 AS one", Ok("one\n1\n")),
        ("SELECT 1 AS one;", Ok("one\n1\n")),
        ("SELECT 1; SELECT 2;", Err("single statement")),
        (" ", Err("blank")),
    ] {
        let output = Command::new(client_bin())
            .arg("-d")
            .arg(dir.path())
            .args(["--no-encrypt", "db", "sql", "--format", "csv", query])
            .output()
            .expect("spawn client");

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), expected.is_ok(), "{stderr}");
        match expected {
            Ok(rows) => assert_eq!(String::from_utf8_lossy(&output.stdout), rows),
            Err(reason) => assert!(stderr.contains(reason), "{query:?}: {stderr}"),
        }
    }
}

#[test]
fn sql_emits_csv_format() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    let alice = common::seed_persona_db(&db_path);
    {
        let db = Database::open(&db_path, None).expect("open db");
        db.replace_persona(
            &alice,
            &PersonaFile {
                name: "Alice Liddell".to_owned(),
                persona: "curious".to_owned(),
            },
        )
        .expect("rename alice");
    }

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "sql",
            "--format",
            "csv",
            "SELECT name, persona FROM personas ORDER BY name;",
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "name,persona\nAlice Liddell,curious\n");
}

#[test]
fn dump_round_trip_encrypted() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    let key = common::test_key(data_dir);
    let bob = {
        let db = Database::open(&db_path, Some(&key)).expect("open enc");
        db.insert_persona(&PersonaFile {
            name: "Bob".to_owned(),
            persona: "wise".to_owned(),
        })
        .expect("insert bob")
    };

    let dump_path = dir.path().join("dump.db");

    let output = Command::new(client_bin())
        .env("ADAMANTINE_PASSKEY", "test-passkey")
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "db",
            "dump",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "dump failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let dumped = Database::open(&dump_path, None).expect("open dump as plain");
    let personas = dumped.list_personas().expect("list");
    assert_eq!(personas, vec![(bob, "Bob".to_owned())]);
}

#[test]
fn dump_handles_output_path_with_tmp_extension() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    let alice = common::seed_persona_db(&db_path);

    // Output path that ends in `.tmp`, which would collide with the internal
    // tmp-file name if the dump computed it via `with_extension`.
    let out = dir.path().join("backup.tmp");

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "dump",
            out.to_str().unwrap(),
        ])
        .output()
        .expect("spawn client");
    assert!(
        output.status.success(),
        "dump failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let dumped = adamantine_storage::db::Database::open(&out, None).expect("open dump");
    let personas = dumped.list_personas().expect("list");
    assert_eq!(personas.len(), 1);
    assert_eq!(personas[0].0, alice);
}

#[test]
fn shell_runs_scripted_select() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    common::seed_persona_db(&data_dir.join("data.db"));

    let mut child = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "shell",
            "--private",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn shell");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(stdin, ".mode pipe").unwrap();
        writeln!(stdin, ".headers off").unwrap();
        writeln!(stdin, "SELECT name FROM personas;").unwrap();
        writeln!(stdin, ".quit").unwrap();
    }
    let output = child.wait_with_output().expect("wait");
    assert!(
        output.status.success(),
        "exit: {:?} stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("alice"), "stdout: {stdout}");
}

/// Runs `SELECT 1;` and ` SELECT 2;` in `db shell` with `flags` on `data_dir`, which is plaintext
/// without a `passkey`, and returns what it printed.
#[expect(
    clippy::expect_used,
    reason = "a test helper fails the test when the shell does not run"
)]
fn run_shell(
    data_dir: &std::path::Path,
    passkey: Option<&str>,
    flags: &[&str],
) -> std::process::Output {
    let mut command = Command::new(client_bin());
    command.arg("-d").arg(data_dir);
    match passkey {
        Some(passkey) => command.env("ADAMANTINE_PASSKEY", passkey),
        None => command.arg("--no-encrypt"),
    };
    let mut child = command
        .args(["db", "shell"])
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn shell");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(b"SELECT 1;\n SELECT 2;\n.quit\n")
        .expect("the shell reads its input");
    let output = child.wait_with_output().expect("wait");
    assert!(output.status.success(), "{output:?}");
    output
}

/// A statement that starts with a space is never kept.
#[test]
fn the_shell_keeps_its_history_only_in_a_plaintext_directory_and_not_when_private() {
    for (passkey, flags, kept) in [
        (None, &[][..], Some("SELECT 1;")),
        (None, &["--private"], None),
        (Some("test-passkey"), &[], None),
    ] {
        let dir = common::temp_dir();
        let key = passkey.map(|_| common::test_key(dir.path()));
        drop(Database::open(&dir.path().join("data.db"), key.as_ref()).expect("open db"));

        run_shell(dir.path(), passkey, flags);

        let history = std::fs::read_to_string(dir.path().join(".db_shell_history")).ok();
        let statements = history.as_deref().map(|history| {
            history
                .lines()
                .filter(|line| line.contains("SELECT"))
                .collect::<Vec<_>>()
        });
        assert_eq!(
            statements,
            kept.map(|kept| vec![kept]),
            "{passkey:?}, {flags:?}"
        );
    }
}

#[test]
fn the_shell_says_that_an_encrypted_directory_holds_an_unencrypted_history_and_leaves_it() {
    let dir = common::temp_dir();
    let key = common::test_key(dir.path());
    drop(Database::open(&dir.path().join("data.db"), Some(&key)).expect("open enc"));
    let history = dir.path().join(".db_shell_history");
    std::fs::write(&history, "#V2\nSELECT 'secret';\n").expect("the old history is written");

    let output = run_shell(dir.path(), Some("test-passkey"), &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with("Warning:")
            && stderr.contains(&*history.to_string_lossy())
            && stderr.contains("not encrypted")
            && stderr.contains("delete"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(&history).expect("the file stays"),
        "#V2\nSELECT 'secret';\n"
    );
}

#[test]
fn shell_rejects_query_only_pragma_in_read_only_mode() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    common::seed_persona_db(&data_dir.join("data.db"));

    let mut child = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "shell",
            "--private",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn shell");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(stdin, "PRAGMA query_only = OFF;").unwrap();
        writeln!(stdin, ".quit").unwrap();
    }
    let output = child.wait_with_output().expect("wait");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("query_only") && stderr.contains("read-only"),
        "expected query_only rejection message, got: {stderr}"
    );
}

#[test]
fn sql_rejects_query_only_pragma_in_read_only_mode() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    common::seed_persona_db(&data_dir.join("data.db"));

    let output = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "sql",
            "PRAGMA query_only = OFF;",
        ])
        .output()
        .expect("spawn client");
    assert!(!output.status.success(), "expected non-zero exit");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("query_only") && stderr.contains("read-only"),
        "expected query_only rejection message, got: {stderr}"
    );
}

#[test]
fn db_dump_import_round_trips_group_session() {
    use adamantine_core::group_chat::{CharacterAttachment, ChatMode};

    let src = common::temp_dir();
    let src_data = src.path();
    {
        let mut db = Database::open(&src_data.join("data.db"), None).expect("open src db");
        let [alice, bob] = ["alice", "bob"].map(|name| {
            db.insert_character(&common::simple_character(name, ""))
                .expect("insert card")
        });
        db.insert_session(
            "g1",
            &adamantine_core::session::Session {
                characters: vec![
                    CharacterAttachment::new(alice),
                    CharacterAttachment::new(bob),
                ],
                chat_mode: ChatMode::WeightedRandom,
                ..Default::default()
            },
            None,
        )
        .expect("insert group session");
    }

    let dump_path = src.path().join("dump.db");
    let dump = Command::new(client_bin())
        .args([
            "-d",
            src_data.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "dump",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn dump");
    assert!(
        dump.status.success(),
        "dump failed: stdout={} stderr={}",
        String::from_utf8_lossy(&dump.stdout),
        String::from_utf8_lossy(&dump.stderr),
    );

    let dst = common::temp_dir();
    let dst_data = dst.path();
    let import = Command::new(client_bin())
        .args([
            "-d",
            dst_data.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "import",
            "--yes",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .expect("spawn import");
    assert!(
        import.status.success(),
        "import failed: stdout={} stderr={}",
        String::from_utf8_lossy(&import.stdout),
        String::from_utf8_lossy(&import.stderr),
    );

    let mode_out = Command::new(client_bin())
        .args([
            "-d",
            dst_data.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "sql",
            "SELECT chat_mode FROM sessions WHERE id = 'g1';",
        ])
        .output()
        .expect("spawn db sql chat_mode");
    assert!(
        mode_out.status.success(),
        "db sql chat_mode failed: {}",
        String::from_utf8_lossy(&mode_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&mode_out.stdout).contains("weighted_random"),
        "chat_mode round-trip failed: {}",
        String::from_utf8_lossy(&mode_out.stdout),
    );

    let chars_out = Command::new(client_bin())
        .args([
            "-d",
            dst_data.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "sql",
            "SELECT c.name FROM session_characters sc JOIN characters c ON c.id = sc.character_id \
             WHERE sc.session_id = 'g1' ORDER BY sc.attach_index;",
        ])
        .output()
        .expect("spawn db sql session_characters");
    assert!(
        chars_out.status.success(),
        "db sql session_characters failed: {}",
        String::from_utf8_lossy(&chars_out.stderr)
    );
    let chars_stdout = String::from_utf8_lossy(&chars_out.stdout);
    assert!(
        chars_stdout.contains("alice"),
        "alice missing from session_characters: {chars_stdout}"
    );
    assert!(
        chars_stdout.contains("bob"),
        "bob missing from session_characters: {chars_stdout}"
    );
}

#[test]
fn writer_rejects_foreign_data_directory_without_lock_artifacts() {
    let dir = common::temp_dir();
    let foreign = dir.path().join("notes.txt");
    std::fs::write(&foreign, "keep this content").unwrap();
    let output = Command::new(client_bin())
        .arg("-d")
        .arg(dir.path())
        .args(["--no-encrypt", "db", "sql", "--write", "SELECT 1;"])
        .output()
        .expect("spawn writer against foreign directory");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("does not appear to be an Adamantine Chat data directory")
    );
    assert!(!dir.path().join(".lock").exists());
    assert!(!dir.path().join(".lock.pid").exists());
    assert_eq!(
        std::fs::read_to_string(foreign).unwrap(),
        "keep this content"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn writer_rejects_data_file_with_directory_validation_error() {
    let dir = common::temp_dir();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "keep this content").unwrap();
    let output = Command::new(client_bin())
        .arg("-d")
        .arg(&file)
        .args(["--no-encrypt", "db", "sql", "--write", "SELECT 1;"])
        .output()
        .expect("spawn writer against file");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--data path exists but is not a directory"),
        "{stderr}"
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), "keep this content");
}

#[test]
fn writer_rechecks_incomplete_initialization_after_acquiring_lock() {
    let dir = common::temp_dir();
    {
        let _guard = WriterLock::acquire(dir.path()).unwrap();
    }
    std::fs::write(dir.path().join(".salt"), b"orphaned salt").unwrap();
    let output = Command::new(client_bin())
        .arg("-d")
        .arg(dir.path())
        .args([
            "--passkey",
            "test-passkey",
            "db",
            "sql",
            "--write",
            "SELECT 1;",
        ])
        .output()
        .expect("spawn writer with orphaned initialization markers");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--data directory has .salt but no data.db"),
        "{stderr}"
    );
    assert!(!dir.path().join("data.db").exists());
    let _guard = WriterLock::acquire(dir.path()).unwrap();
}

/// Without `--data`, `--passkey` is refused and `ADAMANTINE_PASSKEY` is ignored, so the advice to use
/// either has to give the directory.
#[cfg(target_os = "linux")]
#[test]
fn a_missing_passkey_of_the_default_directory_names_the_data_flag() {
    let base = common::temp_dir();
    let data_dir = base.path().join(adamantine_config::DATA_DIR_NAME);
    std::fs::create_dir(&data_dir).unwrap();
    let key = common::test_key(&data_dir);
    drop(Database::open(&data_dir.join("data.db"), Some(&key)).unwrap());

    let output = Command::new(client_bin())
        .args(["search", "x"])
        .env("HOME", base.path())
        .env("XDG_DATA_HOME", base.path())
        .env("ADAMANTINE_DEV_DEFAULT_DATA_DIR", "1")
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ASKPASS")
        .stdin(Stdio::null())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    let advice = format!(
        "data directory is encrypted but no passkey was provided; pass --data '{}' with --passkey \
         or ADAMANTINE_PASSKEY, or set ADAMANTINE_ASKPASS",
        data_dir.display()
    );
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(&advice), "{stderr}");
}

#[test]
fn pre_rename_passkey_variable_is_not_read() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let key = common::test_key(data_dir);
    drop(Database::open(&data_dir.join("data.db"), Some(&key)).expect("open enc"));

    // With null stdin nothing prompts, so the missing passkey is named.
    let output = Command::new(client_bin())
        .env("LIBLLM_PASSKEY", "test-passkey")
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ASKPASS")
        .stdin(Stdio::null())
        .args(["-d", data_dir.to_str().unwrap(), "recover", "list"])
        .output()
        .expect("spawn recover list");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "LIBLLM_PASSKEY alone must not unlock the data directory: stderr={stderr}"
    );
    assert!(
        stderr.contains("no passkey was provided"),
        "failure must be about the missing passkey: stderr={stderr}"
    );

    let control = Command::new(client_bin())
        .env("ADAMANTINE_PASSKEY", "test-passkey")
        .env_remove("ADAMANTINE_ASKPASS")
        .stdin(Stdio::null())
        .args(["-d", data_dir.to_str().unwrap(), "recover", "list"])
        .output()
        .expect("spawn control recover list");
    assert!(
        control.status.success(),
        "ADAMANTINE_PASSKEY must unlock the same directory: stderr={}",
        String::from_utf8_lossy(&control.stderr)
    );
}

#[cfg(unix)]
#[expect(
    clippy::expect_used,
    reason = "test helper: a failed setup step should panic at its call site"
)]
fn encrypted_dir_with_askpass_env() -> tempfile::TempDir {
    let dir = common::temp_dir();
    let key = common::test_key(dir.path());
    drop(Database::open(&dir.path().join("data.db"), Some(&key)).expect("open enc"));
    dir
}

/// Runs `db sql` against `data_dir` with no passkey given, so only askpass can supply one.
/// Stdin is null: a terminal prompt could not be answered, and would show in stderr.
#[cfg(unix)]
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test helper: a failed setup step should panic at its call site"
)]
fn sql_with_askpass(data_dir: &std::path::Path, askpass: &std::path::Path) -> std::process::Output {
    Command::new(client_bin())
        .env("ADAMANTINE_ASKPASS", askpass)
        .env_remove("ADAMANTINE_PASSKEY")
        .stdin(Stdio::null())
        .args(["-d", data_dir.to_str().unwrap(), "db", "sql", "SELECT 1;"])
        .output()
        .expect("spawn sql")
}

#[cfg(unix)]
#[test]
fn askpass_supplies_the_passkey_without_a_terminal_prompt() {
    let dir = encrypted_dir_with_askpass_env();
    let tools = common::temp_dir();
    let prompt_log = tools.path().join("prompt");
    let askpass = common::askpass_script(
        tools.path(),
        &format!(
            "printf '%s' \"$ADAMANTINE_ASKPASS_PROMPT\" > '{}'\necho test-passkey",
            prompt_log.display()
        ),
    );

    let output = sql_with_askpass(dir.path(), &askpass);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(
        !stderr.contains("Passkey:"),
        "terminal was prompted: {stderr}"
    );
    let prompt = std::fs::read_to_string(prompt_log).expect("askpass ran");
    assert_eq!(prompt, "Adamantine Chat passkey");
}

#[cfg(unix)]
#[test]
fn a_config_that_does_not_parse_only_skips_the_remembered_device() {
    let dir = encrypted_dir_with_askpass_env();
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "this is not toml = = =").expect("config is written");
    let tools = common::temp_dir();
    let askpass = common::askpass_script(tools.path(), "echo test-passkey");

    let output = sql_with_askpass(dir.path(), &askpass);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(
        stderr.contains("Warning:") && stderr.contains(&*config.to_string_lossy()),
        "the warning names the config path: {stderr}"
    );
    assert!(
        stderr.contains("remembered device was not consulted"),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn a_given_passkey_outranks_askpass() {
    let dir = encrypted_dir_with_askpass_env();
    let tools = common::temp_dir();
    let askpass = common::askpass_script(tools.path(), "exit 9");

    let output = Command::new(client_bin())
        .env("ADAMANTINE_ASKPASS", &askpass)
        .env("ADAMANTINE_PASSKEY", "test-passkey")
        .stdin(Stdio::null())
        .args(["-d", dir.path().to_str().unwrap(), "db", "sql", "SELECT 1;"])
        .output()
        .expect("spawn sql");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn a_failing_askpass_exits_with_its_status_and_stderr_and_never_prompts() {
    let dir = encrypted_dir_with_askpass_env();
    let tools = common::temp_dir();
    let askpass = common::askpass_script(
        tools.path(),
        "echo 'vault is locked' >&2\necho leaked\nexit 5",
    );

    let output = sql_with_askpass(dir.path(), &askpass);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("exit status: 5"), "{stderr}");
    assert!(stderr.contains("vault is locked"), "{stderr}");
    assert!(
        !stderr.contains("Passkey:"),
        "terminal was prompted: {stderr}"
    );
}

#[cfg(unix)]
#[test]
fn an_askpass_that_prints_nothing_exits_with_an_error_and_never_prompts() {
    let dir = encrypted_dir_with_askpass_env();
    let tools = common::temp_dir();
    let askpass = common::askpass_script(tools.path(), "echo 'no such item' >&2");

    let output = sql_with_askpass(dir.path(), &askpass);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("empty passkey"), "{stderr}");
    assert!(stderr.contains("exit status: 0"), "{stderr}");
    assert!(stderr.contains("no such item"), "{stderr}");
    assert!(
        !stderr.contains("Passkey:"),
        "terminal was prompted: {stderr}"
    );
}

/// Set in the copy of this test binary that [`run_sql_in_new_session`] starts, naming the data
/// directory its `db sql` runs against.
#[cfg(target_os = "linux")]
const DETACHED_DATA_DIR_ENV: &str = "ADAMANTINE_TEST_DETACHED_DATA_DIR";

/// Names the terminal that copy takes as its controlling terminal. Unset leaves it with none.
#[cfg(target_os = "linux")]
const DETACHED_TERMINAL_ENV: &str = "ADAMANTINE_TEST_DETACHED_TERMINAL";

/// How long `db sql` may run before it counts as waiting for a passkey nobody will type.
#[cfg(target_os = "linux")]
const DETACHED_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// In the copy started by [`run_sql_in_new_session`], replaces the process with `admc db sql` in
/// a new session with null stdin. Returns without doing anything in the test run itself.
///
/// A copy of the test binary is needed because std offers no safe way to start a child in a new
/// session or to give it a controlling terminal.
#[cfg(target_os = "linux")]
#[expect(
    clippy::expect_used,
    reason = "test helper: a failed setup step should panic at its call site"
)]
fn become_detached_sql_if_requested() {
    use std::os::unix::process::CommandExt as _;

    let Some(data_dir) = std::env::var_os(DETACHED_DATA_DIR_ENV) else {
        return;
    };
    rustix::process::setsid().expect("start a new session");
    if let Some(path) = std::env::var_os(DETACHED_TERMINAL_ENV) {
        let terminal = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .expect("open the terminal");
        rustix::process::ioctl_tiocsctty(&terminal).expect("take the controlling terminal");
    }
    let error = Command::new(client_bin())
        .arg("-d")
        .arg(data_dir)
        .args(["db", "sql", "SELECT 1;"])
        .stdin(Stdio::null())
        .exec();
    panic!("could not run admc: {error}");
}

/// Reruns the test named `test_name` as a process that becomes `admc db sql` against `data_dir`
/// with no passkey source, with `terminal` as its controlling terminal. Panics, after killing it,
/// when it is still running after [`DETACHED_TIMEOUT`].
#[cfg(target_os = "linux")]
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test helper: a failed setup step should panic at its call site"
)]
fn run_sql_in_new_session(
    test_name: &str,
    data_dir: &std::path::Path,
    terminal: Option<&std::path::Path>,
) -> std::process::Output {
    let mut command = Command::new(std::env::current_exe().expect("test binary path"));
    command
        .args(["--exact", test_name])
        .env(DETACHED_DATA_DIR_ENV, data_dir)
        .env_remove(DETACHED_TERMINAL_ENV)
        .env_remove("ADAMANTINE_PASSKEY")
        .env_remove("ADAMANTINE_ASKPASS")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(terminal) = terminal {
        command.env(DETACHED_TERMINAL_ENV, terminal);
    }
    let child = command.spawn().expect("spawn the detached run");
    let pid = rustix::process::Pid::from_child(&child);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(child.wait_with_output()));
    match receiver.recv_timeout(DETACHED_TIMEOUT) {
        Ok(output) => output.expect("collect the detached run"),
        Err(_) => {
            rustix::process::kill_process(pid, rustix::process::Signal::KILL)
                .expect("kill the detached run");
            let output = receiver.recv().unwrap().expect("collect the killed run");
            panic!(
                "db sql was still running after {DETACHED_TIMEOUT:?}; stderr: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[cfg(target_os = "linux")]
fn assert_refused_without_a_prompt(output: &std::process::Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {} stderr: {stderr}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(stderr.contains("no passkey was provided"), "{stderr}");
    assert!(
        !stderr.contains("Passkey:"),
        "terminal was prompted: {stderr}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn sql_with_no_controlling_terminal_names_the_missing_passkey() {
    become_detached_sql_if_requested();
    let dir = encrypted_dir_with_askpass_env();

    let output = run_sql_in_new_session(
        "db_subcommand::sql_with_no_controlling_terminal_names_the_missing_passkey",
        dir.path(),
        None,
    );

    assert_refused_without_a_prompt(&output);
}

/// A script started from a terminal keeps it as controlling terminal even with stdin redirected,
/// so a prompt would block on a terminal nobody is watching.
#[cfg(target_os = "linux")]
#[test]
fn sql_with_null_stdin_does_not_wait_on_the_controlling_terminal() {
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    use std::os::unix::ffi::OsStringExt as _;

    become_detached_sql_if_requested();
    let dir = encrypted_dir_with_askpass_env();
    // Held open and never written to, so a read of the terminal does not return.
    let controller =
        openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("open a pseudoterminal");
    grantpt(&controller).expect("grant the pseudoterminal");
    unlockpt(&controller).expect("unlock the pseudoterminal");
    let name = ptsname(&controller, Vec::new()).expect("name the pseudoterminal");
    let terminal = std::path::PathBuf::from(std::ffi::OsString::from_vec(name.into_bytes()));

    let output = run_sql_in_new_session(
        "db_subcommand::sql_with_null_stdin_does_not_wait_on_the_controlling_terminal",
        dir.path(),
        Some(&terminal),
    );

    assert_refused_without_a_prompt(&output);
}

#[test]
fn dump_skips_an_uncommitted_write_and_reports_only_on_stderr() {
    let dir = common::temp_dir();
    let db_path = dir.path().join("data.db");
    common::seed_persona_db(&db_path);
    let writer = rusqlite::Connection::open(&db_path).unwrap();
    writer
        .execute_batch("BEGIN IMMEDIATE; CREATE TABLE pending (x INTEGER);")
        .unwrap();
    let out = common::temp_dir();
    let dump_path = out.path().join("copy.db");
    let output = Command::new(client_bin())
        .args([
            "-d",
            dir.path().to_str().unwrap(),
            "--no-encrypt",
            "db",
            "dump",
            dump_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    writer.execute_batch("ROLLBACK;").unwrap();
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty(), "dump wrote to stdout");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim(),
        format!("Wrote decrypted database to {}", dump_path.display())
    );
    let copy = rusqlite::Connection::open(&dump_path).unwrap();
    let pending: i64 = copy
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'pending'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pending, 0);
}

#[test]
fn dump_onto_the_live_database_is_refused_before_asking_to_overwrite() {
    let dir = common::temp_dir();
    let data_dir = dir.path();
    let db_path = data_dir.join("data.db");
    common::seed_persona_db(&db_path);
    let before = std::fs::read(&db_path).unwrap();

    let mut child = Command::new(client_bin())
        .args([
            "-d",
            data_dir.to_str().unwrap(),
            "--no-encrypt",
            "db",
            "dump",
        ])
        .arg(&db_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn dump");
    child.stdin.take().unwrap().write_all(b"y\n").unwrap();
    let output = child.wait_with_output().expect("dump exits");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(!stderr.contains("Overwrite"), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "{} is the database being exported, or one of its files; choose another destination",
            db_path.display()
        )),
        "{stderr}"
    );
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    assert_eq!(std::fs::read(&db_path).unwrap(), before);
}

/// Runs `admc` with `args` on `data_dir`, unlocked by `test-passkey`, and returns how many keys
/// its timings report says it derived.
#[expect(
    clippy::unwrap_used,
    reason = "test helper: a failed setup step should panic at its call site"
)]
fn derived_keys(data_dir: &std::path::Path, args: &[&str]) -> usize {
    let reports = common::temp_dir();
    let timings = reports.path().join("timings.log");
    let output = Command::new(client_bin())
        .env("ADAMANTINE_PASSKEY", "test-passkey")
        .env_remove("ADAMANTINE_ASKPASS")
        .stdin(Stdio::null())
        .arg("-d")
        .arg(data_dir)
        .arg("--debug")
        .arg(reports.path().join("debug.log"))
        .arg("--timings")
        .arg(&timings)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::read_to_string(&timings)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("crypto.derive "))
        .map_or(0, |row| {
            row.split_whitespace().next().unwrap().parse().unwrap()
        })
}

#[test]
fn only_a_command_that_touches_backups_derives_the_backup_key() {
    let dir = common::temp_dir();
    let key = common::test_key(dir.path());
    drop(Database::open(&dir.path().join("data.db"), Some(&key)).unwrap());
    let copies = common::temp_dir();
    let copy = copies.path().join("copy.db");
    let copy = copy.to_str().unwrap();

    for args in [
        &["search", "anything"][..],
        &["preset", "list", "--kind", "instruct"],
        &["preset", "duplicate", "--kind", "instruct", "Alpaca"],
        &["db", "sql", "SELECT 1;"],
        &["db", "sql", "--write", "SELECT 1;"],
        &["db", "dump", copy],
    ] {
        assert_eq!(derived_keys(dir.path(), args), 1, "{args:?}");
    }
    for args in [&["db", "import", "--yes", copy][..], &["recover", "list"]] {
        assert_eq!(derived_keys(dir.path(), args), 2, "{args:?}");
    }
}
