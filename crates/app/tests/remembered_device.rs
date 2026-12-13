//! The remembered device against the in-memory credential store.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use adamantine_app::data_dir::{DataDirError, UnlockError, read_salt, set_up_passkey};
use adamantine_app::os_reauth::{OsAuthenticator, OsReauthError, ScriptedAuthenticator};
use adamantine_app::passkey_sources::{AutomaticUnlockError, key_sources, unlock_automatically};
use adamantine_app::remembered_device::{
    CredentialStore, CredentialStoreError, Gate, GateChangeError, InMemoryCredentialStore,
    RememberedDeviceError, account, forget, recall, remember, remember_directory,
    remember_directory_keeping_gate, remembered_gate, set_enabled, set_gate, unlock,
};
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};
use zeroize::Zeroizing;

const PASSKEY: &str = "correct horse battery staple";

struct Directory {
    dir: TempDir,
    keys: KeySet,
}

impl Directory {
    fn path(&self) -> &Path {
        self.dir.path()
    }
}

fn encrypted_dir(passkey: &str) -> Directory {
    let dir = tempfile::tempdir().unwrap();
    let (_database, keys) = set_up_passkey(dir.path(), Zeroizing::new(passkey.to_owned())).unwrap();
    Directory { dir, keys }
}

fn remembered(store: &InMemoryCredentialStore, directory: &Directory) {
    remembered_with(store, directory, Gate::Ungated);
}

fn remembered_with(store: &InMemoryCredentialStore, directory: &Directory, gate: Gate) {
    let salt = read_salt(directory.path()).unwrap();
    remember(store, directory.path(), &salt, &directory.keys, gate).unwrap();
}

fn stored_entry(store: &InMemoryCredentialStore, directory: &Directory) -> Vec<u8> {
    store
        .get(&account(directory.path()).unwrap())
        .unwrap()
        .unwrap()
        .to_vec()
}

fn passing_authenticator() -> Arc<dyn OsAuthenticator> {
    Arc::new(ScriptedAuthenticator::passing())
}

fn stale_reason(error: RememberedDeviceError) -> String {
    match error {
        RememberedDeviceError::Stale { reason } => reason,
        other => panic!("expected a stale entry, got {other:?}"),
    }
}

fn unlock_error(store: &InMemoryCredentialStore, directory: &Directory) -> RememberedDeviceError {
    gated_unlock_error(store, &ScriptedAuthenticator::passing(), directory)
}

fn gated_unlock_error(
    store: &InMemoryCredentialStore,
    authenticator: &ScriptedAuthenticator,
    directory: &Directory,
) -> RememberedDeviceError {
    match unlock(store, authenticator, directory.path()) {
        Err(error) => error,
        Ok(_) => panic!("the entry was accepted"),
    }
}

#[test]
fn a_remembered_entry_unlocks_the_directory_without_a_passkey() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered(&store, &directory);

    let (_database, keys) =
        unlock(&store, &ScriptedAuthenticator::passing(), directory.path()).unwrap();

    assert_eq!(
        keys.to_bytes().as_slice(),
        directory.keys.to_bytes().as_slice()
    );
}

#[test]
fn opening_a_remembered_directory_reports_the_preset_files_it_could_not_import() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered(&store, &directory);
    // An empty database file is one that no migration has run on.
    fs::write(directory.path().join("data.db"), b"").unwrap();
    let broken = directory.path().join("presets/instruct/Broken.json");
    fs::create_dir_all(broken.parent().unwrap()).unwrap();
    fs::write(&broken, "{ not json").unwrap();

    let (opened, _keys) =
        unlock(&store, &ScriptedAuthenticator::passing(), directory.path()).unwrap();

    let rejected: Vec<_> = opened
        .report
        .rejected_presets
        .iter()
        .map(|file| &file.path)
        .collect();
    assert_eq!(rejected, [&broken]);
    assert!(broken.is_file());
}

#[test]
fn an_enabled_device_with_no_entry_is_stale() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();

    assert_eq!(
        stale_reason(unlock_error(&store, &directory)),
        "no remembered entry found"
    );
    let store: Arc<dyn CredentialStore> = Arc::new(store);
    let Some(Err(failure)) = unlock_automatically(
        directory.path(),
        &key_sources(Some((store, passing_authenticator())), true, None),
    ) else {
        panic!("a missing entry unlocked the directory");
    };
    assert_eq!(
        failure.to_string(),
        "Remembered device not used: no remembered entry found"
    );
}

/// Fails the test on any use, and counts the uses a caller would make.
#[derive(Debug, Default)]
struct UntouchableStore {
    calls: AtomicUsize,
}

impl CredentialStore for UntouchableStore {
    fn get(&self, _: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CredentialStoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("the credential store was read although remembering is disabled");
    }

    fn set(&self, _: &str, _: &[u8]) -> Result<(), CredentialStoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("the credential store was written although remembering is disabled");
    }

    fn delete(&self, _: &str) -> Result<(), CredentialStoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        panic!("the credential store was modified although remembering is disabled");
    }
}

#[test]
fn a_disabled_remembered_device_never_touches_the_store() {
    let directory = encrypted_dir(PASSKEY);
    let store = Arc::new(UntouchableStore::default());
    let shared: Arc<dyn CredentialStore> = store.clone();

    let sources = key_sources(Some((shared, passing_authenticator())), false, None);

    assert!(sources.is_empty());
    assert!(unlock_automatically(directory.path(), &sources).is_none());
    assert_eq!(store.calls.load(Ordering::SeqCst), 0);
}

fn isolated_config_dir() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    adamantine_config::set_data_dir(dir.path().to_path_buf()).unwrap();
    dir
}

#[test]
fn enabling_records_the_opt_in_and_keeps_the_rest_of_the_file() {
    let dir = isolated_config_dir();
    fs::write(
        dir.path().join("config.toml"),
        "api_url = \"http://hand-edited.test/v1\"\n",
    )
    .unwrap();
    assert!(!adamantine_config::load().unwrap().unlock.remember_device);

    set_enabled(&adamantine_config::config_path(), true).unwrap();
    let config = adamantine_config::load().unwrap();
    assert!(config.unlock.remember_device);
    assert_eq!(config.api_url(), "http://hand-edited.test/v1");

    set_enabled(&adamantine_config::config_path(), false).unwrap();
    assert!(!adamantine_config::load().unwrap().unlock.remember_device);
}

#[test]
fn enabling_does_not_overwrite_a_config_file_that_cannot_be_read() {
    let dir = isolated_config_dir();
    let path = dir.path().join("config.toml");
    fs::write(&path, "api_url = [broken").unwrap();

    assert!(set_enabled(&path, true).is_err());

    assert_eq!(fs::read_to_string(&path).unwrap(), "api_url = [broken");
}

#[test]
fn the_entry_holds_the_keys_and_never_the_passkey() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered(&store, &directory);

    let stored = store
        .get(&account(directory.path()).unwrap())
        .unwrap()
        .unwrap();

    assert!(
        !stored
            .windows(PASSKEY.len())
            .any(|window| window == PASSKEY.as_bytes())
    );
    let keys = directory.keys.to_bytes();
    assert!(
        stored
            .windows(keys.len())
            .any(|window| window == keys.as_slice())
    );
}

#[test]
fn the_account_is_the_hex_sha256_of_the_canonical_path() {
    let directory = encrypted_dir(PASSKEY);
    let canonical = directory
        .path()
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    let expected: String = Sha256::digest(canonical.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    assert_eq!(account(directory.path()).unwrap(), expected);
    assert_eq!(expected.len(), 64);
}

#[test]
fn an_entry_for_another_path_is_stale_and_says_so() {
    let first = encrypted_dir(PASSKEY);
    let second = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered(&store, &first);
    let copied = store.get(&account(first.path()).unwrap()).unwrap().unwrap();
    store
        .set(&account(second.path()).unwrap(), &copied)
        .unwrap();

    let reason = stale_reason(unlock_error(&store, &second));

    assert!(
        reason.contains(&first.path().canonicalize().unwrap().display().to_string()),
        "{reason}"
    );
}

#[test]
fn an_entry_whose_salt_changed_is_stale() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered(&store, &directory);
    fs::write(directory.path().join(".salt"), [9u8; 16]).unwrap();

    let reason = stale_reason(unlock_error(&store, &directory));

    assert!(reason.contains("salt"), "{reason}");
}

#[test]
fn an_entry_of_an_unknown_version_is_stale() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered(&store, &directory);
    let account = account(directory.path()).unwrap();
    let mut entry = store.get(&account).unwrap().unwrap().to_vec();
    entry[0] = 3;
    store.set(&account, &entry).unwrap();

    let reason = stale_reason(unlock_error(&store, &directory));

    assert!(reason.contains("version (3)"), "{reason}");
}

#[test]
fn an_entry_that_does_not_decode_is_stale() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    let account = account(directory.path()).unwrap();
    remembered(&store, &directory);
    let whole = store.get(&account).unwrap().unwrap().to_vec();
    let garbage: [&[u8]; 7] = [
        &[],
        &[1],
        &[1, 0, 0],
        &[1, 0, 0, 0, 200, 1, 2, 3],
        &[2],
        &[2, 0, 0, 0],
        &whole[..whole.len() - 1],
    ];

    for entry in garbage {
        store.set(&account, entry).unwrap();
        let error = unlock_error(&store, &directory);
        assert!(
            matches!(error, RememberedDeviceError::Stale { .. }),
            "{entry:?}: {error:?}"
        );
    }
    let mut extended = whole;
    extended.push(0);
    store.set(&account, &extended).unwrap();
    assert!(matches!(
        unlock_error(&store, &directory),
        RememberedDeviceError::Stale { .. }
    ));
}

#[test]
fn keys_that_decode_but_do_not_open_the_database_are_stale() {
    let directory = encrypted_dir(PASSKEY);
    let other = encrypted_dir("another passkey");
    let store = InMemoryCredentialStore::new();
    let salt = read_salt(directory.path()).unwrap();
    remember(&store, directory.path(), &salt, &other.keys, Gate::Ungated).unwrap();

    let reason = stale_reason(unlock_error(&store, &directory));

    assert!(reason.contains("do not open"), "{reason}");
}

#[test]
fn a_directory_that_cannot_be_opened_is_reported_as_the_remembered_devices_failure() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered(&store, &directory);
    // A database no migration has run on makes opening read config.toml, which does not parse.
    fs::write(directory.path().join("data.db"), b"").unwrap();
    fs::write(directory.path().join("config.toml"), "api_url = [broken").unwrap();

    let error = unlock_error(&store, &directory);

    assert!(
        matches!(
            error,
            RememberedDeviceError::Unlock(UnlockError::Directory(DataDirError::Config(_)))
        ),
        "{error:?}"
    );
    let message = error_chain(&error);
    assert!(
        message.starts_with("Remembered device not used: "),
        "{message}"
    );
    assert_eq!(message.matches("config.toml").count(), 1, "{message}");
}

#[test]
fn forgetting_removes_the_entry_and_is_harmless_twice() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered(&store, &directory);

    forget(&store, directory.path()).unwrap();
    forget(&store, directory.path()).unwrap();

    let salt = read_salt(directory.path()).unwrap();
    assert!(
        recall(
            &store,
            &ScriptedAuthenticator::passing(),
            directory.path(),
            &salt
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn remembering_again_replaces_a_stale_entry() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    let account = account(directory.path()).unwrap();
    store.set(&account, b"junk").unwrap();
    assert!(matches!(
        unlock_error(&store, &directory),
        RememberedDeviceError::Stale { .. }
    ));

    remembered(&store, &directory);

    assert!(unlock(&store, &ScriptedAuthenticator::passing(), directory.path()).is_ok());
}

#[test]
fn an_unreachable_store_is_reported_as_unavailable_with_its_message() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::unavailable("no Secret Service");

    let error = unlock_error(&store, &directory);

    let RememberedDeviceError::Unavailable { message } = &error else {
        panic!("expected Unavailable, got {error:?}");
    };
    assert_eq!(message, "no Secret Service");
    assert!(error.to_string().contains("no Secret Service"));
    let salt = read_salt(directory.path()).unwrap();
    assert!(matches!(
        remember(
            &store,
            directory.path(),
            &salt,
            &directory.keys,
            Gate::Ungated
        ),
        Err(RememberedDeviceError::Unavailable { .. })
    ));
    assert!(matches!(
        forget(&store, directory.path()),
        Err(RememberedDeviceError::Unavailable { .. })
    ));
}

#[test]
fn a_failing_remembered_device_is_reported_by_the_automatic_unlock() {
    let directory = encrypted_dir(PASSKEY);
    let store: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::unavailable("locked"));

    let Some(Err(failure)) = unlock_automatically(
        directory.path(),
        &key_sources(Some((store, passing_authenticator())), true, None),
    ) else {
        panic!("an unavailable store unlocked the directory");
    };

    assert!(matches!(
        failure.errors(),
        [AutomaticUnlockError::Remembered(
            RememberedDeviceError::Unavailable { .. }
        )]
    ));
    assert!(failure.to_string().contains("locked"));
}

const FORMAT_VERSION_2: u8 = 2;
const GATED_FLAG: u8 = 0b1;

#[test]
fn a_gated_entry_is_written_as_version_2_and_unlocks_after_the_os_check_passes() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Gated);
    let authenticator = ScriptedAuthenticator::passing();

    let (_database, keys) = unlock(&store, &authenticator, directory.path()).unwrap();

    assert_eq!(
        stored_entry(&store, &directory)[..2],
        [FORMAT_VERSION_2, GATED_FLAG]
    );
    assert_eq!(authenticator.checks(), 1);
    assert_eq!(
        keys.to_bytes().as_slice(),
        directory.keys.to_bytes().as_slice()
    );
}

#[test]
fn an_ungated_entry_is_written_as_version_2_and_never_runs_the_os_check() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Ungated);
    let authenticator = ScriptedAuthenticator::failing(OsReauthError::Denied);

    let (_database, keys) = unlock(&store, &authenticator, directory.path()).unwrap();

    assert_eq!(stored_entry(&store, &directory)[..2], [FORMAT_VERSION_2, 0]);
    assert_eq!(authenticator.checks(), 0);
    assert_eq!(
        keys.to_bytes().as_slice(),
        directory.keys.to_bytes().as_slice()
    );
}

#[test]
fn each_failed_os_check_is_reported_as_its_own_error() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Gated);

    let cancelled = ScriptedAuthenticator::failing(OsReauthError::Cancelled);
    let error = gated_unlock_error(&store, &cancelled, &directory);
    assert!(
        matches!(error, RememberedDeviceError::ReauthCancelled),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "Remembered device not used: OS re-authentication was cancelled"
    );

    let denied = ScriptedAuthenticator::failing(OsReauthError::Denied);
    let error = gated_unlock_error(&store, &denied, &directory);
    assert!(
        matches!(error, RememberedDeviceError::ReauthDenied),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "Remembered device not used: OS re-authentication was denied"
    );

    let unavailable = ScriptedAuthenticator::failing(OsReauthError::Unavailable {
        reason: "no polkit agent".to_owned(),
    });
    let error = gated_unlock_error(&store, &unavailable, &directory);
    assert!(
        matches!(&error, RememberedDeviceError::ReauthUnavailable { reason } if reason == "no polkit agent"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "Remembered device not used: OS re-authentication is unavailable: no polkit agent"
    );

    for authenticator in [cancelled, denied, unavailable] {
        assert_eq!(authenticator.checks(), 1);
    }
}

#[test]
fn the_os_check_runs_before_the_database_is_opened() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Gated);
    // A database no migration has run on makes opening read config.toml, which does not parse.
    fs::write(directory.path().join("data.db"), b"").unwrap();
    fs::write(directory.path().join("config.toml"), "api_url = [broken").unwrap();

    let denied = ScriptedAuthenticator::failing(OsReauthError::Denied);
    let refused = gated_unlock_error(&store, &denied, &directory);
    let passing = ScriptedAuthenticator::passing();
    let opened = gated_unlock_error(&store, &passing, &directory);

    assert!(
        matches!(refused, RememberedDeviceError::ReauthDenied),
        "{refused:?}"
    );
    assert!(
        matches!(opened, RememberedDeviceError::Unlock(_)),
        "{opened:?}"
    );
    assert_eq!(passing.checks(), 1);
}

#[test]
fn an_entry_with_an_unknown_flag_is_stale_without_running_the_os_check() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    let account = account(directory.path()).unwrap();
    remembered_with(&store, &directory, Gate::Gated);
    let gated = stored_entry(&store, &directory);

    for flags in [0b10, 0b11, 0b1000_0000] {
        let mut entry = gated.clone();
        entry[1] = flags;
        store.set(&account, &entry).unwrap();
        let authenticator = ScriptedAuthenticator::passing();

        let reason = stale_reason(gated_unlock_error(&store, &authenticator, &directory));

        assert!(
            reason.contains(&format!("unknown flags ({flags:#04x})")),
            "{reason}"
        );
        assert_eq!(authenticator.checks(), 0);
    }
}

#[test]
fn a_version_1_entry_reads_as_ungated() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    let account = account(directory.path()).unwrap();
    remembered_with(&store, &directory, Gate::Gated);
    // Version 1 is version 2 without the flags byte.
    let mut version_1 = stored_entry(&store, &directory);
    version_1.remove(1);
    version_1[0] = 1;
    store.set(&account, &version_1).unwrap();
    let authenticator = ScriptedAuthenticator::failing(OsReauthError::Denied);

    let (_database, keys) = unlock(&store, &authenticator, directory.path()).unwrap();

    assert_eq!(authenticator.checks(), 0);
    assert_eq!(
        keys.to_bytes().as_slice(),
        directory.keys.to_bytes().as_slice()
    );
}

#[test]
fn a_stale_gated_entry_is_reported_without_running_the_os_check() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Gated);
    fs::write(directory.path().join(".salt"), [9u8; 16]).unwrap();
    let authenticator = ScriptedAuthenticator::passing();

    let reason = stale_reason(gated_unlock_error(&store, &authenticator, &directory));

    assert!(reason.contains("salt"), "{reason}");
    assert_eq!(authenticator.checks(), 0);
}

#[test]
fn toggling_the_gate_rewrites_the_entry_from_the_keys_in_memory_and_keeps_them() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Ungated);
    let (_database, keys) =
        unlock(&store, &ScriptedAuthenticator::passing(), directory.path()).unwrap();

    remember_directory(&store, directory.path(), &keys, Gate::Gated).unwrap();
    let passing = ScriptedAuthenticator::passing();
    let (_database, gated_keys) = unlock(&store, &passing, directory.path()).unwrap();
    assert_eq!(stored_entry(&store, &directory)[1], GATED_FLAG);
    assert_eq!(passing.checks(), 1);

    remember_directory(&store, directory.path(), &gated_keys, Gate::Ungated).unwrap();
    let denied = ScriptedAuthenticator::failing(OsReauthError::Denied);
    let (_database, ungated_keys) = unlock(&store, &denied, directory.path()).unwrap();
    assert_eq!(stored_entry(&store, &directory)[1], 0);
    assert_eq!(denied.checks(), 0);

    assert_eq!(
        ungated_keys.to_bytes().as_slice(),
        directory.keys.to_bytes().as_slice()
    );
}

/// Writes an executable `/bin/sh` askpass program printing [`PASSKEY`] into `dir`. A child
/// process does the writing: were this process to hold a writable descriptor to the script, a
/// test forking on another thread would inherit it, and running the script would fail with
/// "Text file busy".
#[cfg(unix)]
fn askpass_printing_the_passkey(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("askpass");
    let output = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            r#"printf '#!/bin/sh\nprintf "%%s\\n" "%s"\n' "$2" > "$1" && chmod 755 "$1""#,
            "sh",
        ])
        .arg(&path)
        .arg(PASSKEY)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "could not write {}: {output:?}",
        path.display()
    );
    path
}

#[cfg(unix)]
#[test]
fn a_cancelled_denied_or_unavailable_os_check_falls_through_to_askpass() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Gated);
    let store: Arc<dyn CredentialStore> = Arc::new(store);
    let tools = tempfile::tempdir().unwrap();
    let program = askpass_printing_the_passkey(tools.path());
    let outcomes = [
        OsReauthError::Cancelled,
        OsReauthError::Denied,
        OsReauthError::Unavailable {
            reason: "no polkit agent".to_owned(),
        },
    ];

    for outcome in outcomes {
        let authenticator = Arc::new(ScriptedAuthenticator::failing(outcome.clone()));
        let shared: Arc<dyn OsAuthenticator> = authenticator.clone();
        let sources = key_sources(Some((Arc::clone(&store), shared)), true, Some(&program));

        let Some(Ok(unlocked)) = unlock_automatically(directory.path(), &sources) else {
            panic!("askpass did not unlock the directory after {outcome:?}");
        };

        let skipped = unlocked.skipped.as_slice();
        let reported = match &outcome {
            OsReauthError::Cancelled => matches!(
                skipped,
                [AutomaticUnlockError::Remembered(
                    RememberedDeviceError::ReauthCancelled
                )]
            ),
            OsReauthError::Denied => matches!(
                skipped,
                [AutomaticUnlockError::Remembered(
                    RememberedDeviceError::ReauthDenied
                )]
            ),
            OsReauthError::Unavailable { .. } => matches!(
                skipped,
                [AutomaticUnlockError::Remembered(
                    RememberedDeviceError::ReauthUnavailable { .. }
                )]
            ),
        };
        assert!(reported, "{outcome:?}: {skipped:?}");
        assert_eq!(authenticator.checks(), 1);
        assert_eq!(
            unlocked.keys.to_bytes().as_slice(),
            directory.keys.to_bytes().as_slice()
        );
    }
}

#[test]
fn recalling_a_gated_entry_runs_the_os_check_and_an_ungated_one_does_not() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    let salt = read_salt(directory.path()).unwrap();
    remembered_with(&store, &directory, Gate::Gated);
    let denied = ScriptedAuthenticator::failing(OsReauthError::Denied);

    let refused = recall(&store, &denied, directory.path(), &salt).err();

    assert!(
        matches!(refused, Some(RememberedDeviceError::ReauthDenied)),
        "{refused:?}"
    );
    assert_eq!(denied.checks(), 1);

    remembered_with(&store, &directory, Gate::Ungated);
    let untouched = ScriptedAuthenticator::failing(OsReauthError::Denied);
    let keys = recall(&store, &untouched, directory.path(), &salt)
        .unwrap()
        .unwrap();
    assert_eq!(untouched.checks(), 0);
    assert_eq!(
        keys.to_bytes().as_slice(),
        directory.keys.to_bytes().as_slice()
    );
}

#[test]
fn the_gate_of_a_remembered_entry_reads_without_the_os_check() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    assert_eq!(remembered_gate(&store, directory.path()).unwrap(), None);

    remembered_with(&store, &directory, Gate::Gated);
    assert_eq!(
        remembered_gate(&store, directory.path()).unwrap(),
        Some(Gate::Gated)
    );

    remembered_with(&store, &directory, Gate::Ungated);
    assert_eq!(
        remembered_gate(&store, directory.path()).unwrap(),
        Some(Gate::Ungated)
    );
}

#[test]
fn turning_the_gate_on_runs_the_os_check_once_and_a_failed_check_leaves_it_off() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Ungated);
    let cancelled = ScriptedAuthenticator::failing(OsReauthError::Cancelled);

    let refused = set_gate(
        &store,
        &cancelled,
        directory.path(),
        &directory.keys,
        Gate::Gated,
    );

    assert!(
        matches!(
            refused,
            Err(GateChangeError::Reauth(OsReauthError::Cancelled))
        ),
        "{refused:?}"
    );
    assert_eq!(cancelled.checks(), 1);
    assert_eq!(stored_entry(&store, &directory)[1], 0);

    let passing = ScriptedAuthenticator::passing();
    set_gate(
        &store,
        &passing,
        directory.path(),
        &directory.keys,
        Gate::Gated,
    )
    .unwrap();
    assert_eq!(passing.checks(), 1);
    assert_eq!(stored_entry(&store, &directory)[1], GATED_FLAG);
}

#[test]
fn turning_the_gate_off_rewrites_the_entry_without_the_os_check() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Gated);
    let denied = ScriptedAuthenticator::failing(OsReauthError::Denied);

    set_gate(
        &store,
        &denied,
        directory.path(),
        &directory.keys,
        Gate::Ungated,
    )
    .unwrap();

    assert_eq!(denied.checks(), 0);
    assert_eq!(stored_entry(&store, &directory)[1], 0);
}

#[test]
fn a_gate_change_the_store_refuses_is_reported_as_a_store_failure() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::unavailable("keychain locked");
    let passing = ScriptedAuthenticator::passing();

    let refused = set_gate(
        &store,
        &passing,
        directory.path(),
        &directory.keys,
        Gate::Gated,
    );

    assert!(
        matches!(
            &refused,
            Err(GateChangeError::Remember(RememberedDeviceError::Unavailable { message }))
                if message == "keychain locked"
        ),
        "{refused:?}"
    );
}

#[test]
fn remembering_again_keeps_a_gated_entry_gated() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Gated);

    remember_directory_keeping_gate(&store, directory.path(), &directory.keys).unwrap();

    assert_eq!(stored_entry(&store, &directory)[1], GATED_FLAG);
}

#[test]
fn remembering_a_directory_for_the_first_time_leaves_it_ungated() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();

    remember_directory_keeping_gate(&store, directory.path(), &directory.keys).unwrap();

    assert_eq!(stored_entry(&store, &directory)[1], 0);
}

/// The fields of every event the remembered-device module logs, as `name=value` text.
#[derive(Clone, Default)]
struct RecordedFields(Arc<Mutex<Vec<String>>>);

impl RecordedFields {
    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl tracing::field::Visit for RecordedFields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .lock()
            .unwrap()
            .push(format!("{}={value:?}", field.name()));
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0
            .lock()
            .unwrap()
            .push(format!("{}={value}", field.name()));
    }
}

impl<S: tracing::Subscriber> Layer<S> for RecordedFields {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() == "adamantine_app::remembered_device" {
            event.record(&mut self.clone());
        }
    }
}

#[test]
fn each_os_check_is_logged_with_its_mechanism_outcome_and_reason_and_no_key() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered_with(&store, &directory, Gate::Gated);
    let salt = read_salt(directory.path()).unwrap();
    let recorded = RecordedFields::default();
    let subscriber = tracing_subscriber::registry().with(recorded.clone());
    let unavailable = ScriptedAuthenticator::failing(OsReauthError::Unavailable {
        reason: "no polkit agent".to_owned(),
    });

    tracing::subscriber::with_default(subscriber, || {
        assert!(recall(&store, &unavailable, directory.path(), &salt).is_err());
    });

    let fields = recorded.all();
    assert!(
        fields.contains(&"mechanism=scripted".to_owned()),
        "{fields:?}"
    );
    assert!(
        fields.contains(&"outcome=unavailable".to_owned()),
        "{fields:?}"
    );
    assert!(
        fields.contains(&"reason=no polkit agent".to_owned()),
        "{fields:?}"
    );
    let key = hex(directory.keys.to_bytes().as_slice());
    assert!(
        fields.iter().all(|field| !field.contains(&key)),
        "{fields:?}"
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
