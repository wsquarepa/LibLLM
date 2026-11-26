//! The remembered device against the in-memory credential store.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::fs;
use std::path::Path;
use std::sync::Arc;

use adamantine_app::data_dir::{read_salt, set_up_passkey};
use adamantine_app::passkey_sources::{AutomaticUnlockError, key_sources, unlock_automatically};
use adamantine_app::remembered_device::{
    CredentialStore, InMemoryCredentialStore, RememberedDeviceError, account, forget, recall,
    remember, unlock,
};
use adamantine_app::unlock::KeySet;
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

    let (_database, keys) = unlock(&store, directory.path())
        .unwrap()
        .expect("an entry exists");

    assert_eq!(
        keys.to_bytes().as_slice(),
        directory.keys.to_bytes().as_slice()
    );
}

#[test]
fn a_directory_nobody_remembered_has_nothing_to_offer() {
    let directory = encrypted_dir(PASSKEY);
    let store = InMemoryCredentialStore::new();

    assert!(unlock(&store, directory.path()).unwrap().is_none());
    let store: Arc<dyn CredentialStore> = Arc::new(store);
    assert!(unlock_automatically(directory.path(), &key_sources(Some(store), None)).is_none());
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

    assert!(unlock(&store, directory.path()).unwrap().is_some());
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
        unlock_automatically(directory.path(), &key_sources(Some(store), None))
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
