//! The remembered device against the in-memory credential store.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use adamantine_app::data_dir::{DataDirError, UnlockError, read_salt, set_up_passkey};
use adamantine_app::passkey_sources::{AutomaticUnlockError, key_sources, unlock_automatically};
use adamantine_app::remembered_device::{
    CredentialStore, CredentialStoreError, InMemoryCredentialStore, RememberedDeviceError, account,
    forget, recall, remember, set_enabled, unlock,
};
use adamantine_core::crypto::KeySet;
use adamantine_core::text::error_chain;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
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
    let salt = read_salt(directory.path()).unwrap();
    remember(store, directory.path(), &salt, &directory.keys).unwrap();
}

fn stale_reason(error: RememberedDeviceError) -> String {
    match error {
        RememberedDeviceError::Stale { reason } => reason,
        other => panic!("expected a stale entry, got {other:?}"),
    }
}

fn unlock_error(store: &InMemoryCredentialStore, directory: &Directory) -> RememberedDeviceError {
    match unlock(store, directory.path()) {
        Err(error) => error,
        Ok(_) => panic!("the entry was accepted"),
    }
}

#[test]
fn a_remembered_entry_unlocks_the_directory_without_a_passkey() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    remembered(&store, &directory);

    let (_database, keys) = unlock(&store, directory.path()).unwrap();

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

    let (opened, _keys) = unlock(&store, directory.path()).unwrap();

    let rejected: Vec<_> = opened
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
    let Some(Err(failure)) =
        unlock_automatically(directory.path(), &key_sources(Some(store), true, None))
    else {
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

    let sources = key_sources(Some(shared), false, None);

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

    set_enabled(true).unwrap();
    let config = adamantine_config::load().unwrap();
    assert!(config.unlock.remember_device);
    assert_eq!(config.api_url(), "http://hand-edited.test/v1");

    set_enabled(false).unwrap();
    assert!(!adamantine_config::load().unwrap().unlock.remember_device);
}

#[test]
fn enabling_does_not_overwrite_a_config_file_that_cannot_be_read() {
    let dir = isolated_config_dir();
    let path = dir.path().join("config.toml");
    fs::write(&path, "api_url = [broken").unwrap();

    assert!(set_enabled(true).is_err());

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
    entry[0] = 2;
    store.set(&account, &entry).unwrap();

    let reason = stale_reason(unlock_error(&store, &directory));

    assert!(reason.contains("version (2)"), "{reason}");
}

#[test]
fn an_entry_that_does_not_decode_is_stale() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();
    let account = account(directory.path()).unwrap();
    remembered(&store, &directory);
    let whole = store.get(&account).unwrap().unwrap().to_vec();
    let garbage: [&[u8]; 5] = [
        &[],
        &[1],
        &[1, 0, 0],
        &[1, 0, 0, 0, 200, 1, 2, 3],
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
    remember(&store, directory.path(), &salt, &other.keys).unwrap();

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
    assert!(recall(&store, directory.path(), &salt).unwrap().is_none());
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

    assert!(unlock(&store, directory.path()).is_ok());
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
        remember(&store, directory.path(), &salt, &directory.keys),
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

    let Some(Err(failure)) =
        unlock_automatically(directory.path(), &key_sources(Some(store), true, None))
    else {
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
