//! The way back to the chats when the database is gone or damaged: a person who does only what the
//! last message of `admc` says gets there. A POSIX shell runs the commands the messages name.

use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::process::{Command, Output};

use adamantine_app::data_dir::cli_command;
use adamantine_backup::index::{BackupIndex, load_index, save_index};
use adamantine_backup::rekey::settle_rekey;
use adamantine_backup::snapshot::create_snapshot;
use adamantine_core::config::BackupConfig;
use adamantine_storage::db::Database;

use crate::common::{self, client_bin};
use crate::recover_subcommand::{self, CHAT, PAGE, directory_with_a_pending_passkey_change};

/// What can have happened to the database of a directory.
#[derive(Clone, Copy, Debug)]
enum Damage {
    Missing,
    Emptied,
    CutShort,
    FirstPage,
}

impl Damage {
    #[expect(
        clippy::unwrap_used,
        reason = "the fixture's database must be writable"
    )]
    fn inflict(self, data_dir: &Path) {
        let database = data_dir.join("data.db");
        match self {
            Self::Missing => std::fs::remove_file(database).unwrap(),
            Self::Emptied => std::fs::write(database, "").unwrap(),
            Self::CutShort => recover_subcommand::cut_database_short(data_dir),
            Self::FirstPage => {
                let mut bytes = std::fs::read(&database).unwrap();
                bytes[..PAGE].fill(1);
                std::fs::write(database, bytes).unwrap();
            }
        }
    }
}

/// A POSIX shell that runs `step`, a command as a message names it, and answers its question with
/// yes.
#[expect(clippy::unwrap_used, reason = "the test binary is in a folder")]
fn shell(home: &Path, step: &str) -> Command {
    let client = client_bin();
    let binaries = client.parent().unwrap();
    let mut command = Command::new("sh");
    command
        .args(["-c", &format!("echo y | {step}")])
        .env("PATH", format!("{}:/usr/bin:/bin", binaries.display()))
        .env("HOME", home)
        .env("ADAMANTINE_DEV_DEFAULT_DATA_DIR", "1")
        .env_remove("ADAMANTINE_ASKPASS")
        .env_remove("ADAMANTINE_PASSKEY");
    command
}

/// Searches for the chat in `data_dir` and then does what the last message says, command by
/// command, until the search finds it. Returns every message on the way.
#[expect(
    clippy::unwrap_used,
    reason = "a command that cannot run or names no id fails the test"
)]
fn follow_the_messages(search: &str, data_dir: &Path, passkey: &str) -> String {
    const MOST_STEPS: usize = 12;
    let home = common::temp_dir();
    let askpass = common::askpass_script(home.path(), &format!("printf '%s' '{passkey}'"));
    let mut steps = vec![search.to_owned()];
    let mut transcript = String::new();
    let mut newest_point = String::new();
    for _ in 0..MOST_STEPS {
        let Some(step) = steps.pop() else {
            return transcript;
        };
        let output = shell(home.path(), &step.replace("<id>", &newest_point))
            .env("XDG_DATA_HOME", data_dir.parent().unwrap())
            .env("ADAMANTINE_ASKPASS", &askpass)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        transcript.push_str(&format!("$ {step}\n{stdout}{stderr}"));
        if output.status.success() {
            if step.ends_with("recover list") {
                let first_row = stdout.lines().nth(2).unwrap();
                newest_point = first_row.split_whitespace().next().unwrap().to_owned();
            }
            if step == search {
                assert!(stdout.contains("lighthouse"), "{transcript}");
            }
            continue;
        }
        steps.push(step);
        if stderr.contains("move it and its -wal file out of the data directory") {
            std::fs::remove_file(data_dir.join("data.db")).unwrap();
            continue;
        }
        let named: Vec<&str> = stderr.split('`').skip(1).step_by(2).collect();
        assert!(!named.is_empty(), "no way on is named:\n{transcript}");
        steps.extend(named.into_iter().rev().map(str::to_owned));
    }
    panic!("the messages go round in circles:\n{transcript}");
}

fn assert_the_messages_lead_back_to_the_chat(damage: Damage) {
    for (pending, rekeyed, passkey) in [
        (false, false, "old"),
        (true, false, "old"),
        (true, true, "new"),
    ] {
        let dir = directory_with_a_pending_passkey_change(rekeyed);
        if !pending {
            finish_the_passkey_change(dir.path(), passkey);
        }
        damage.inflict(dir.path());
        let search = format!("admc --data '{}' search lighthouse", dir.path().display());

        let transcript = follow_the_messages(&search, dir.path(), passkey);

        assert!(!transcript.contains("remove"), "{transcript}");
    }
}

#[expect(clippy::unwrap_used, reason = "the fixture's passkey is right")]
fn finish_the_passkey_change(data_dir: &Path, passkey: &str) {
    let salt = adamantine_core::crypto::load_or_create_salt(&data_dir.join(".salt")).unwrap();
    let keys =
        adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new(passkey.into()), &salt)
            .unwrap();
    settle_rekey(data_dir, Some(&keys)).unwrap();
}

#[test]
fn the_messages_lead_back_from_a_missing_database() {
    assert_the_messages_lead_back_to_the_chat(Damage::Missing);
}

#[test]
fn the_messages_lead_back_from_an_emptied_database() {
    assert_the_messages_lead_back_to_the_chat(Damage::Emptied);
}

#[test]
fn the_messages_lead_back_from_a_database_cut_short() {
    assert_the_messages_lead_back_to_the_chat(Damage::CutShort);
}

#[test]
fn the_messages_lead_back_from_a_damaged_first_page() {
    assert_the_messages_lead_back_to_the_chat(Damage::FirstPage);
}

#[test]
fn the_messages_lead_back_from_a_damaged_plaintext_database() {
    for damage in [Damage::CutShort, Damage::FirstPage] {
        let dir = common::temp_dir();
        Database::open(&dir.path().join("data.db"), None)
            .unwrap()
            .insert_session(
                "chat",
                &common::linear_session(vec![common::user_msg(CHAT)]),
                None,
            )
            .unwrap();
        create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
        damage.inflict(dir.path());
        let directory = dir.path().display();

        follow_the_messages(
            &format!("admc --data '{directory}' --no-encrypt search lighthouse"),
            dir.path(),
            "",
        );
    }
}

/// What can have happened to the index of a directory whose backup files are all there.
#[derive(Clone, Copy, Debug)]
enum IndexDamage {
    Missing,
    CutShort,
    Emptied,
}

impl IndexDamage {
    const ALL: [Self; 3] = [Self::Missing, Self::CutShort, Self::Emptied];

    #[expect(clippy::unwrap_used, reason = "the fixture's index must be writable")]
    fn inflict(self, data_dir: &Path) {
        let index = data_dir.join("backups/index.json");
        match self {
            Self::Missing => std::fs::remove_file(index).unwrap(),
            Self::CutShort => std::fs::write(index, "{").unwrap(),
            Self::Emptied => save_index(&index, &BackupIndex::new()).unwrap(),
        }
    }
}

#[test]
fn the_messages_lead_back_when_the_index_is_lost_too() {
    for index_damage in IndexDamage::ALL {
        for (damage, pending) in [
            (Damage::Missing, false),
            (Damage::Missing, true),
            (Damage::FirstPage, false),
            (Damage::FirstPage, true),
        ] {
            let dir = directory_with_a_pending_passkey_change(true);
            if !pending {
                finish_the_passkey_change(dir.path(), "new");
            }
            damage.inflict(dir.path());
            index_damage.inflict(dir.path());
            let search = format!("admc --data '{}' search lighthouse", dir.path().display());

            follow_the_messages(&search, dir.path(), "new");
        }
    }
}

#[expect(clippy::unwrap_used, reason = "the test binary's own program runs")]
fn admc(data_dir: &Path, passkey: Option<&str>, arguments: &[&str]) -> Output {
    let mut command = Command::new(client_bin());
    command
        .arg("--data")
        .arg(data_dir)
        .args(arguments)
        .env_remove("ADAMANTINE_ASKPASS")
        .env_remove("ADAMANTINE_PASSKEY");
    if let Some(passkey) = passkey {
        command.env("ADAMANTINE_PASSKEY", passkey);
    }
    command.output().unwrap()
}

/// Checks that `output` is a refusal that names `admc <subcommand>` on `data_dir`.
fn assert_names(output: &Output, data_dir: &Path, subcommand: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let named = format!("`{} {subcommand}", cli_command(data_dir));
    assert!(
        !output.status.success() && stderr.contains(&named),
        "{output:?}"
    );
}

#[test]
fn every_command_that_reads_a_lost_index_names_the_rebuild() {
    for index_damage in IndexDamage::ALL {
        let dir = directory_with_a_pending_passkey_change(false);
        finish_the_passkey_change(dir.path(), "old");
        index_damage.inflict(dir.path());
        for arguments in [&["list"][..], &["verify"], &["restore", "an-id", "--yes"]] {
            let output = admc(dir.path(), Some("old"), &[&["recover"], arguments].concat());

            assert_names(&output, dir.path(), "recover rebuild-index`");
        }
    }
}

#[test]
fn a_command_that_would_start_an_empty_database_over_a_lost_one_names_the_restore() {
    let dir = directory_with_a_pending_passkey_change(false);
    Damage::Missing.inflict(dir.path());
    for passkey in [None, Some("old")] {
        for arguments in [
            &["-m", "hi"][..],
            &["edit", "character", "alice"],
            &["import", "card.json"],
            &["db", "sql", "--write", "SELECT 1;"],
        ] {
            let output = admc(dir.path(), passkey, arguments);

            assert_names(&output, dir.path(), "recover list`");
            assert!(!dir.path().join("data.db").exists(), "{arguments:?}");
        }
    }
}

#[test]
fn a_database_import_that_cannot_back_up_a_damaged_database_names_the_restore() {
    let dir = directory_with_a_pending_passkey_change(false);
    finish_the_passkey_change(dir.path(), "old");
    let copy = common::temp_dir();
    let copy = copy.path().join("copy.db");
    drop(Database::open(&copy, None).unwrap());
    for damage in [Damage::CutShort, Damage::FirstPage] {
        damage.inflict(dir.path());

        let output = admc(
            dir.path(),
            Some("old"),
            &["db", "import", "--yes", copy.to_str().unwrap()],
        );

        assert_names(&output, dir.path(), "recover list`");
    }
}

/// A new database under a mistyped passkey would lock out the right one, which could then not even
/// repeat the import.
#[test]
fn a_database_import_over_a_lost_one_takes_only_a_passkey_that_opens_a_backup() {
    let copy = common::temp_dir();
    let copy = copy.path().join("copy.db");
    drop(Database::open(&copy, None).unwrap());
    let import = ["db", "import", "--yes", copy.to_str().unwrap()];
    // A rebuild with a mistyped passkey leaves an index that does not know which one is right.
    for rebuilt_with_a_typo in [false, true] {
        let dir = directory_with_a_pending_passkey_change(false);
        finish_the_passkey_change(dir.path(), "old");
        Damage::Missing.inflict(dir.path());
        if rebuilt_with_a_typo {
            let rebuilt = admc(dir.path(), Some("typo"), &["recover", "rebuild-index"]);
            assert!(rebuilt.status.success(), "{rebuilt:?}");
        }

        let mistyped = admc(dir.path(), Some("typo"), &import);

        assert_eq!(mistyped.status.code(), Some(1), "{mistyped:?}");
        let stderr = String::from_utf8_lossy(&mistyped.stderr);
        assert!(
            stderr.contains(
                "wrong passkey: it opens no backup of this directory. If you no longer have the \
                 passkey, import the copy into an empty directory instead"
            ),
            "{stderr}"
        );
        assert!(!dir.path().join("data.db").exists());

        let right = admc(dir.path(), Some("old"), &import);

        assert!(right.status.success(), "{right:?}");
        let read = admc(dir.path(), Some("old"), &["db", "sql", "SELECT 1;"]);
        assert!(read.status.success(), "{read:?}");
    }
}

#[test]
fn a_database_import_over_a_lost_one_with_only_unencrypted_backups_goes_on() {
    let dir = common::temp_dir();
    drop(Database::open(&dir.path().join("data.db"), None).unwrap());
    create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
    Damage::Missing.inflict(dir.path());
    std::fs::write(dir.path().join(".salt"), [0; 16]).unwrap();
    let copy = common::temp_dir();
    let copy = copy.path().join("copy.db");
    drop(Database::open(&copy, None).unwrap());

    let output = admc(
        dir.path(),
        Some("a-passkey"),
        &["db", "import", "--yes", copy.to_str().unwrap()],
    );

    assert!(output.status.success(), "{output:?}");
}

/// An index of an older format is updated as it is opened, which stops at a wrong passkey and at a
/// backup file that is gone.
#[test]
fn a_backup_index_that_cannot_be_updated_names_the_rebuild() {
    let copy = common::temp_dir();
    let copy = copy.path().join("copy.db");
    drop(Database::open(&copy, None).unwrap());
    for (passkey, file_is_gone) in [("typo", false), ("old", true)] {
        let dir = directory_with_a_pending_passkey_change(false);
        finish_the_passkey_change(dir.path(), "old");
        Damage::Missing.inflict(dir.path());
        let backups = dir.path().join("backups");
        let mut index = load_index(&backups.join("index.json")).unwrap();
        index.version = 1;
        save_index(&backups.join("index.json"), &index).unwrap();
        if file_is_gone {
            let lost = &index.entries[0].filename;
            // Another backup file has to stay, or the directory counts as one without backups.
            std::fs::rename(
                backups.join(lost),
                backups.join("20200101T000000Z-base.bak"),
            )
            .unwrap();
        }

        for arguments in [
            &["db", "import", "--yes", copy.to_str().unwrap()][..],
            &["recover", "restore", "--yes", &index.entries[0].id],
        ] {
            let output = admc(dir.path(), Some(passkey), arguments);

            assert_names(&output, dir.path(), "recover rebuild-index`");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("check the passkey"), "{stderr}");
            assert!(!dir.path().join("data.db").exists());
        }
    }
}

#[test]
fn a_database_import_after_a_damaged_full_backup_names_the_check() {
    let dir = common::temp_dir();
    drop(Database::open(&dir.path().join("data.db"), None).unwrap());
    create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
    let backups = dir.path().join("backups");
    let index = load_index(&backups.join("index.json")).unwrap();
    std::fs::write(backups.join(&index.entries[0].filename), "damaged").unwrap();
    let copy = common::temp_dir();
    let copy = copy.path().join("copy.db");
    drop(Database::open(&copy, None).unwrap());
    let import = [
        "--no-encrypt",
        "db",
        "import",
        "--yes",
        copy.to_str().unwrap(),
    ];

    let output = admc(dir.path(), None, &import);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains(&unreadable_warning(dir.path())), "{stderr}");
    let next = admc(dir.path(), None, &import);
    assert!(!String::from_utf8_lossy(&next.stderr).contains("Warning"));
}

/// What `admc` says after it took a new full backup because the last one cannot be read.
fn unreadable_warning(data_dir: &Path) -> String {
    format!(
        "Warning: a new full backup was taken, because the last one cannot be read; run `{} \
         recover verify` to see which backups are lost\n",
        cli_command(data_dir)
    )
}

/// Runs `admc` on the default directory below `base`, with `passkey` from an askpass program.
#[cfg(target_os = "linux")]
#[expect(clippy::unwrap_used, reason = "the test binary's own program runs")]
fn admc_in_the_default_directory(base: &Path, passkey: &str, arguments: &[&str]) -> Output {
    Command::new(client_bin())
        .args(arguments)
        .env("HOME", base)
        .env("XDG_DATA_HOME", base)
        .env("ADAMANTINE_DEV_DEFAULT_DATA_DIR", "1")
        .env(
            "ADAMANTINE_ASKPASS",
            common::askpass_script(base, &format!("printf '%s' '{passkey}'")),
        )
        .env_remove("ADAMANTINE_PASSKEY")
        .output()
        .unwrap()
}

/// Sets up the default directory below `base` with encrypted backups and neither the database nor
/// the `.salt` they were made with.
#[cfg(target_os = "linux")]
#[expect(clippy::unwrap_used, reason = "the fixture's files must be writable")]
fn default_directory_that_lost_its_salt(base: &Path) -> PathBuf {
    let data_dir = base.join(adamantine_config::DATA_DIR_NAME);
    std::fs::create_dir(&data_dir).unwrap();
    recover_subcommand::set_up_interrupted_passkey_change(&data_dir, false);
    finish_the_passkey_change(&data_dir, "old");
    Damage::Missing.inflict(&data_dir);
    std::fs::remove_file(data_dir.join(".salt")).unwrap();
    data_dir
}

#[cfg(target_os = "linux")]
#[expect(clippy::unwrap_used, reason = "the fixture's directory reads")]
fn names_in(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// A new `.salt` would hide that the old one is lost, and no passkey would fit it.
#[cfg(target_os = "linux")]
#[test]
fn a_command_that_would_start_fresh_beside_encrypted_backups_names_the_lost_salt() {
    let base = common::temp_dir();
    let data_dir = default_directory_that_lost_its_salt(base.path());
    let before = names_in(&data_dir);
    let persona = base.path().join("persona.txt");
    std::fs::write(&persona, "a keeper").unwrap();
    let said = format!(
        "Error: {} is missing, and no encrypted backup opens without it",
        data_dir.join(".salt").display()
    );
    let in_default =
        |arguments: &[&str]| admc_in_the_default_directory(base.path(), "old", arguments);

    for arguments in [
        &["import", "--type", "persona", persona.to_str().unwrap()][..],
        &["edit", "persona", "keeper"],
        &["db", "sql", "--write", "SELECT 1;"],
        &["db", "sql", "SELECT 1;"],
        &["search", "lighthouse"],
    ] {
        for output in [
            in_default(arguments),
            admc(&data_dir, Some("old"), arguments),
        ] {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(1), "{arguments:?}: {stderr}");
            assert!(stderr.contains(&said), "{arguments:?}: {stderr}");
            assert_eq!(names_in(&data_dir), before, "{arguments:?}");
        }
    }
    let listed = in_default(&["recover", "list"]);
    assert!(listed.status.success(), "{listed:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_database_import_without_the_salt_of_encrypted_backups_names_the_salt_and_creates_none() {
    let base = common::temp_dir();
    let data_dir = default_directory_that_lost_its_salt(base.path());
    let before = names_in(&data_dir);
    let salt = data_dir.join(".salt");
    let copy = base.path().join("copy.db");
    drop(Database::open(&copy, None).unwrap());
    let import = ["db", "import", "--yes", copy.to_str().unwrap()];
    let said = format!(
        "{} is missing, and no encrypted backup opens without it, whatever the passkey; put it \
         back from a copy of the data directory, then try again. If you have no copy of the .salt \
         file, import into an empty directory instead",
        salt.display()
    );

    for output in [
        admc_in_the_default_directory(base.path(), "old", &import),
        admc(&data_dir, Some("old"), &import),
    ] {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains(&said), "{stderr}");
        assert_eq!(names_in(&data_dir), before);
    }
}

/// Backs up a new database in `data_dir`, encrypted with a new `.salt` or not, then loses both
/// files. The backups that are there stay.
#[expect(clippy::unwrap_used, reason = "the fixture's files must be writable")]
fn back_up_and_lose_a_database(data_dir: &Path, encrypted: bool) {
    let salt = data_dir.join(".salt");
    let keys = encrypted.then(|| {
        let salt = adamantine_core::crypto::load_or_create_salt(&salt).unwrap();
        adamantine_core::crypto::derive_key_set(zeroize::Zeroizing::new("old".into()), &salt)
            .unwrap()
    });
    let database = data_dir.join("data.db");
    Database::open(&database, keys.as_ref().map(|keys| keys.db_key()))
        .unwrap()
        .insert_session(
            "chat",
            &common::linear_session(vec![common::user_msg(CHAT)]),
            None,
        )
        .unwrap();
    create_snapshot(data_dir, keys.as_ref(), &BackupConfig::default()).unwrap();
    std::fs::remove_file(database).unwrap();
    if encrypted {
        std::fs::remove_file(salt).unwrap();
    }
}

#[test]
fn a_lost_salt_names_commands_that_bring_back_a_backup_that_is_not_encrypted() {
    for newest_is_encrypted in [false, true] {
        let dir = common::temp_dir();
        for encrypted in [!newest_is_encrypted, newest_is_encrypted] {
            back_up_and_lose_a_database(dir.path(), encrypted);
        }
        let copy = common::temp_dir();
        let copy = copy.path().join("copy.db");
        drop(Database::open(&copy, None).unwrap());
        let search = ["--no-encrypt", "search", "lighthouse"];
        let import = ["db", "import", "--yes", copy.to_str().unwrap()];

        let refused = admc(dir.path(), None, &search);
        let refused_import = admc(dir.path(), None, &import);

        let stderr = String::from_utf8_lossy(&refused.stderr);
        let named: Vec<&str> = stderr.split('`').skip(1).step_by(2).collect();
        let [list, restore] = named[..] else {
            panic!("no way back is named: {stderr}");
        };
        let import_stderr = String::from_utf8_lossy(&refused_import.stderr);
        let own_advice = import_stderr.find("import into an empty directory");
        assert!(own_advice.is_some(), "{import_stderr}");
        for command in [list, restore] {
            let position = import_stderr.find(command);
            assert!(
                position.is_some() && position < own_advice,
                "{import_stderr}"
            );
        }

        let home = common::temp_dir();
        let listed = shell(home.path(), list).output().unwrap();
        let listed = String::from_utf8_lossy(&listed.stdout);
        let id = listed
            .lines()
            .find(|row| row.split_whitespace().any(|cell| cell == "no"))
            .and_then(|row| row.split_whitespace().next())
            .expect("a point that is not encrypted is listed");
        let restored = shell(home.path(), &restore.replace("<id>", id))
            .output()
            .unwrap();
        assert!(restored.status.success(), "{restored:?}");
        let found = admc(dir.path(), None, &search);
        let stdout = String::from_utf8_lossy(&found.stdout);
        assert!(stdout.contains("lighthouse"), "{found:?}");
        let listed = shell(home.path(), list).output().unwrap();
        assert!(listed.status.success(), "the same command goes on working");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_default_directory_with_no_backup_files_takes_an_import() {
    let base = common::temp_dir();
    let data_dir = base.path().join(adamantine_config::DATA_DIR_NAME);
    std::fs::create_dir_all(data_dir.join("backups")).unwrap();
    std::fs::write(data_dir.join(".salt"), [0; 16]).unwrap();
    std::fs::write(data_dir.join("backups/notes.txt"), "").unwrap();
    save_index(&data_dir.join("backups/index.json"), &BackupIndex::new()).unwrap();
    let persona = base.path().join("persona.txt");
    std::fs::write(&persona, "a keeper").unwrap();

    let output = admc_in_the_default_directory(
        base.path(),
        "a-passkey",
        &["import", "--type", "persona", persona.to_str().unwrap()],
    );

    assert!(output.status.success(), "{output:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn the_messages_lead_back_in_the_default_directory() {
    let base = common::temp_dir();
    let data_dir = base.path().join(adamantine_config::DATA_DIR_NAME);
    for damage in [Damage::Missing, Damage::FirstPage] {
        std::fs::create_dir(&data_dir).unwrap();
        recover_subcommand::set_up_interrupted_passkey_change(&data_dir, true);
        damage.inflict(&data_dir);

        let transcript = follow_the_messages("admc search lighthouse", &data_dir, "new");

        assert!(!transcript.contains("--data"), "{transcript}");
        std::fs::remove_dir_all(&data_dir).unwrap();
    }
}

/// Runs `admc` on a message whose reply comes from a mock server, and returns its stderr.
#[expect(clippy::unwrap_used, reason = "a run that fails fails the test")]
async fn send_a_message(data_dir: &Path) -> String {
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/completions"))
        .respond_with(
            wiremock::ResponseTemplate::new(200)
                .set_body_string("data: {\"choices\":[{\"text\":\"Hi.\"}]}\n\ndata: [DONE]\n\n"),
        )
        .mount(&server)
        .await;
    let (data_dir, api_url) = (data_dir.to_owned(), server.uri());
    let output = tokio::task::spawn_blocking(move || {
        let arguments = ["--no-encrypt", "--api-url", &api_url, "-m", "hello"];
        admc(&data_dir, None, &arguments)
    })
    .await
    .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[tokio::test]
async fn a_session_after_a_damaged_full_backup_takes_a_new_one_and_names_the_check() {
    let dir = common::temp_dir();
    let backups = dir.path().join("backups");
    send_a_message(dir.path()).await;
    let index = load_index(&backups.join("index.json")).unwrap();
    let damaged = &index.entries[0].filename;
    std::fs::write(backups.join(damaged), "damaged").unwrap();

    let stderr = send_a_message(dir.path()).await;

    assert!(stderr.contains(&unreadable_warning(dir.path())), "{stderr}");
    let verified = admc(dir.path(), None, &["--no-encrypt", "recover", "verify"]);
    let named = String::from_utf8_lossy(&verified.stderr).into_owned()
        + &String::from_utf8_lossy(&verified.stdout);
    assert!(named.contains(&index.entries[0].id), "{named}");
    let next = send_a_message(dir.path()).await;
    assert!(!next.contains("Warning"), "{next}");
}

#[test]
fn a_restore_that_cannot_make_its_safety_copy_says_so_in_plain_words() {
    let dir = common::temp_dir();
    drop(Database::open(&dir.path().join("data.db"), None).unwrap());
    create_snapshot(dir.path(), None, &BackupConfig::default()).unwrap();
    let index = load_index(&dir.path().join("backups/index.json")).unwrap();
    let safety_copies = dir.path().join("pre_restore");
    std::fs::write(&safety_copies, "").unwrap();

    let output = admc(
        dir.path(),
        None,
        &[
            "--no-encrypt",
            "recover",
            "restore",
            "--yes",
            &index.entries[0].id,
        ],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = format!(
        "the folder for the safety copy could not be created: {}\n",
        safety_copies.display()
    );
    assert!(
        !output.status.success() && stderr.contains(&said),
        "{stderr}"
    );
}
