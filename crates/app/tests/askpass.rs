//! Askpass and passkey-source behaviour against real shell scripts.
//!
//! These spawn child processes, so they live in their own test binary: a fork in the library's
//! unit-test process would let the child briefly inherit writer-lock descriptors held by
//! concurrent tests.
#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use adamantine_app::askpass::{AskpassError, PROMPT_ENV, run_askpass};
use adamantine_app::data_dir::{read_salt, set_up_passkey};
use adamantine_app::os_reauth::{OsAuthenticator, ScriptedAuthenticator};
use adamantine_app::passkey_sources::{
    AutomaticUnlock, AutomaticUnlockError, AutomaticUnlockFailure, KeySource, key_sources,
    unlock_automatically,
};
use adamantine_app::remembered_device::{CredentialStore, Gate, InMemoryCredentialStore, remember};
use zeroize::Zeroizing;

/// Writes an executable `/bin/sh` script named `askpass` that runs `body` into `dir`.
///
/// A child process does the writing. Were this process to hold a writable descriptor to the
/// script, a test forking on another thread would inherit it, and executing the script would
/// fail with "Text file busy" until that fork had run its own program.
fn askpass_printing(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("askpass");
    let output = Command::new("/bin/sh")
        .args([
            "-c",
            r#"printf '#!/bin/sh\n%s\n' "$2" > "$1" && chmod 755 "$1""#,
            "sh",
        ])
        .arg(&path)
        .arg(body)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "could not write {}: {output:?}",
        path.display()
    );
    path
}

fn passkey_of(body: &str) -> Result<String, AskpassError> {
    let dir = tempfile::tempdir().unwrap();
    let program = askpass_printing(dir.path(), body);
    run_askpass(&program, "Passkey").map(|passkey| passkey.as_str().to_owned())
}

#[test]
fn one_trailing_newline_is_removed() {
    assert_eq!(passkey_of("printf 'hunter2\\n'").unwrap(), "hunter2");
}

#[test]
fn output_without_a_trailing_newline_is_kept_whole() {
    assert_eq!(passkey_of("printf 'hunter2'").unwrap(), "hunter2");
}

#[test]
fn a_crlf_ending_is_removed_as_one_line_ending() {
    assert_eq!(passkey_of("printf 'hunter2\\r\\n'").unwrap(), "hunter2");
}

#[test]
fn only_one_line_ending_is_removed_and_spaces_are_kept() {
    assert_eq!(
        passkey_of("printf '  pass phrase \\n\\n'").unwrap(),
        "  pass phrase \n"
    );
}

#[test]
fn a_bare_carriage_return_is_part_of_the_passkey() {
    assert_eq!(passkey_of("printf 'hunter2\\r'").unwrap(), "hunter2\r");
}

#[test]
fn the_prompt_arrives_in_the_environment_with_no_arguments_and_no_stdin() {
    let passkey = passkey_of(
        "[ \"$#\" -eq 0 ] || exit 3\n\
         [ -z \"$(cat)\" ] || exit 4\n\
         printf '%s' \"$ADAMANTINE_ASKPASS_PROMPT\"",
    )
    .unwrap();
    assert_eq!(passkey, "Passkey");
    assert_eq!(PROMPT_ENV, "ADAMANTINE_ASKPASS_PROMPT");
}

#[test]
fn a_non_zero_exit_reports_the_status_and_stderr() {
    let error = passkey_of("echo 'vault is locked' >&2\nprintf 'ignored'\nexit 7").unwrap_err();
    let AskpassError::Failed { status, stderr, .. } = &error else {
        panic!("expected Failed, got {error:?}");
    };
    assert_eq!(status.code(), Some(7));
    assert_eq!(stderr, "vault is locked");
    let message = error.to_string();
    assert!(message.contains("askpass"), "{message}");
    assert!(message.contains("exit status: 7"), "{message}");
    assert!(message.contains("vault is locked"), "{message}");
}

#[test]
fn long_stderr_is_truncated_in_the_message() {
    let error = passkey_of("head -c 5000 /dev/zero | tr '\\0' x >&2\nexit 1").unwrap_err();
    let message = error.to_string();
    assert!(message.len() < 1000, "{} bytes", message.len());
}

#[test]
fn empty_output_is_an_error_carrying_the_status_and_stderr() {
    let error = passkey_of("echo 'nothing found' >&2").unwrap_err();
    let AskpassError::Empty { status, stderr, .. } = &error else {
        panic!("expected Empty, got {error:?}");
    };
    assert!(status.success());
    assert_eq!(stderr, "nothing found");
    assert!(error.to_string().contains("nothing found"));
}

#[test]
fn output_that_is_only_a_line_ending_is_empty() {
    assert!(matches!(
        passkey_of("printf '\\r\\n'"),
        Err(AskpassError::Empty { .. })
    ));
    assert!(matches!(
        passkey_of("printf '\\n'"),
        Err(AskpassError::Empty { .. })
    ));
}

#[test]
fn output_that_is_not_utf8_is_an_error_not_lossy() {
    assert!(matches!(
        passkey_of("printf '\\377\\376'"),
        Err(AskpassError::NotUtf8 { .. })
    ));
}

#[test]
fn a_missing_program_is_a_spawn_error_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("no-such-program");
    let error = run_askpass(&missing, "Passkey").unwrap_err();
    assert!(matches!(error, AskpassError::Spawn { .. }), "{error:?}");
    assert!(error.to_string().contains("no-such-program"));
}

const PASSKEY: &str = "correct horse battery staple";

fn encrypted_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    set_up_passkey(dir.path(), Zeroizing::new(PASSKEY.to_owned())).unwrap();
    dir
}

fn unlock(
    data: &Path,
    sources: &[KeySource],
) -> Result<AutomaticUnlock<()>, AutomaticUnlockFailure> {
    unlock_automatically(data, sources, || Some(()))
}

fn unlock_with(program: &Path, data: &Path) -> Result<(), AutomaticUnlockFailure> {
    unlock(data, &key_sources(None, false, Some(program))).map(|_| ())
}

#[test]
fn without_an_askpass_program_there_are_no_sources() {
    assert!(key_sources(None, false, None).is_empty());
}

#[test]
fn the_askpass_program_is_the_source() {
    let sources = key_sources(None, false, Some(Path::new("/bin/pw")));
    assert!(
        matches!(sources.as_slice(), [KeySource::Askpass { program }] if program == Path::new("/bin/pw")),
        "{sources:?}"
    );
}

#[test]
fn a_correct_askpass_passkey_unlocks_the_directory() {
    let data = encrypted_dir();
    let tools = tempfile::tempdir().unwrap();
    let program = askpass_printing(tools.path(), &format!("echo '{PASSKEY}'"));
    assert!(matches!(unlock_with(&program, data.path()), Ok(())));
}

#[test]
fn a_wrong_askpass_passkey_is_reported_as_wrong() {
    let data = encrypted_dir();
    let tools = tempfile::tempdir().unwrap();
    let program = askpass_printing(tools.path(), "echo nope");
    let Err(error) = unlock_with(&program, data.path()) else {
        panic!("a wrong passkey unlocked the directory");
    };
    assert!(matches!(
        error.errors(),
        [AutomaticUnlockError::WrongPasskey]
    ));
    assert_eq!(error.to_string(), "Askpass passkey was wrong");
}

#[test]
fn a_failing_askpass_program_is_reported_with_its_message() {
    let data = encrypted_dir();
    let tools = tempfile::tempdir().unwrap();
    let program = askpass_printing(tools.path(), "echo 'vault is locked' >&2\nexit 1");
    let Err(error) = unlock_with(&program, data.path()) else {
        panic!("a failing program unlocked the directory");
    };
    let message = error.to_string();
    assert!(message.starts_with("Askpass program failed: "), "{message}");
    assert!(message.contains("vault is locked"), "{message}");
}
/// The remembered-device input of `key_sources` for `store`, whose entries are ungated.
fn with_authenticator(
    store: Arc<dyn CredentialStore>,
) -> Option<(Arc<dyn CredentialStore>, Arc<dyn OsAuthenticator>)> {
    Some((store, Arc::new(ScriptedAuthenticator::passing())))
}

fn remembering_store(data: &Path) -> Arc<dyn CredentialStore> {
    let (_database, keys) =
        adamantine_app::data_dir::unlock(data, Zeroizing::new(PASSKEY.to_owned())).unwrap();
    let store = InMemoryCredentialStore::new();
    remember(
        &store,
        data,
        &read_salt(data).unwrap(),
        &keys,
        Gate::Ungated,
    )
    .unwrap();
    Arc::new(store)
}

#[test]
fn a_remembered_device_unlocks_before_askpass_is_run() {
    let data = encrypted_dir();
    let tools = tempfile::tempdir().unwrap();
    let ran = tools.path().join("ran");
    let program = askpass_printing(tools.path(), &format!("touch '{}'\nexit 1", ran.display()));
    let sources = key_sources(
        with_authenticator(remembering_store(data.path())),
        true,
        Some(&program),
    );

    assert!(unlock(data.path(), &sources).is_ok());

    assert!(
        !ran.exists(),
        "askpass ran although the remembered device unlocked"
    );
}

#[test]
fn an_unavailable_credential_store_does_not_block_askpass() {
    let data = encrypted_dir();
    let tools = tempfile::tempdir().unwrap();
    let program = askpass_printing(tools.path(), &format!("echo '{PASSKEY}'"));
    let store: Arc<dyn CredentialStore> =
        Arc::new(InMemoryCredentialStore::unavailable("no Secret Service"));

    let sources = key_sources(with_authenticator(Arc::clone(&store)), true, Some(&program));
    assert!(unlock(data.path(), &sources).is_ok());

    let failing = askpass_printing(tools.path(), "exit 1");
    let Err(failure) = unlock(
        data.path(),
        &key_sources(with_authenticator(store), true, Some(&failing)),
    ) else {
        panic!("nothing unlocked the directory");
    };
    let message = failure.to_string();
    assert_eq!(failure.errors().len(), 2, "{message}");
    assert!(message.contains("no Secret Service"), "{message}");
    assert!(message.contains("Askpass program failed"), "{message}");
}

#[test]
fn a_re_salted_directory_stays_locked_and_reports_the_stale_entry_before_askpass() {
    let data = encrypted_dir();
    let tools = tempfile::tempdir().unwrap();
    let program = askpass_printing(tools.path(), &format!("echo '{PASSKEY}'"));
    let store = remembering_store(data.path());
    std::fs::write(data.path().join(".salt"), [9u8; 16]).unwrap();

    let Err(failure) = unlock(
        data.path(),
        &key_sources(with_authenticator(store), true, Some(&program)),
    ) else {
        panic!("a re-salted directory still unlocked");
    };

    assert!(
        matches!(
            failure.errors(),
            [
                AutomaticUnlockError::Remembered(_),
                AutomaticUnlockError::WrongPasskey
            ]
        ),
        "{:?}",
        failure.errors()
    );
    let message = failure.to_string();
    assert!(
        message.starts_with("Remembered device not used: "),
        "{message}"
    );
    assert!(
        message.ends_with("\nAskpass passkey was wrong"),
        "{message}"
    );
}

#[test]
fn a_stale_entry_is_reported_as_skipped_when_askpass_then_unlocks() {
    let data = encrypted_dir();
    let tools = tempfile::tempdir().unwrap();
    let program = askpass_printing(tools.path(), &format!("echo '{PASSKEY}'"));
    let store: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let account = adamantine_app::remembered_device::account(data.path()).unwrap();
    store.set(&account, &[3]).unwrap();

    let sources = key_sources(with_authenticator(store), true, Some(&program));
    let Ok(unlocked) = unlock(data.path(), &sources) else {
        panic!("askpass did not unlock the directory");
    };

    let [skipped] = unlocked.skipped.as_slice() else {
        panic!("expected one skipped source, got {:?}", unlocked.skipped);
    };
    let message = skipped.to_string();
    assert!(
        message.starts_with("Remembered device not used: "),
        "{message}"
    );
    assert!(message.contains("unknown format version (3)"), "{message}");
}

#[test]
fn an_attempt_no_longer_wanted_asks_no_further_source_and_opens_nothing() {
    let data = encrypted_dir();
    std::fs::write(data.path().join("data.db"), b"").unwrap();
    let tools = tempfile::tempdir().unwrap();
    let ran = tools.path().join("ran");
    let program = askpass_printing(
        tools.path(),
        &format!("echo run >> '{}'\necho '{PASSKEY}'", ran.display()),
    );
    let sources = [(), ()].map(|()| KeySource::Askpass {
        program: program.clone(),
    });

    let outcome = unlock_automatically(data.path(), &sources, || None::<()>);

    assert!(outcome.is_err());
    assert_eq!(std::fs::read_to_string(ran).unwrap(), "run\n");
    assert_eq!(std::fs::read(data.path().join("data.db")).unwrap(), b"");
}
