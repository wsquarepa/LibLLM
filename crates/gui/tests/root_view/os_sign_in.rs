//! OS re-authentication ("OS sign-in"): the check a gated remembered device runs at launch, and
//! the Settings row that turns it on and off. A scripted authenticator stands in for the OS.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adamantine_app::os_reauth::{OsAuthenticator, OsReauthError, ScriptedAuthenticator};
use adamantine_app::remembered_device::{
    self, CredentialStore, CredentialStoreError, Gate, InMemoryCredentialStore,
};
use adamantine_gui::app_view::{AppView, REMEMBERED_DEVICE_SETTINGS_SELECTOR};
use adamantine_gui::screens::UNLOCK_SELECTOR;
use adamantine_gui::settings_modal::{
    FORGET_DEVICE_SELECTOR, OS_SIGN_IN_PROBLEM_SELECTOR, OS_SIGN_IN_SELECTOR, OsSignIn, Row,
    Section, settings_row_selector,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use zeroize::Zeroizing;

use crate::support::*;

const NO_AGENT: &str = "no polkit agent";

fn unavailable() -> Arc<ScriptedAuthenticator> {
    Arc::new(ScriptedAuthenticator::failing(OsReauthError::Unavailable {
        reason: NO_AGENT.to_owned(),
    }))
}

fn shared(authenticator: &Arc<ScriptedAuthenticator>) -> Arc<dyn OsAuthenticator> {
    authenticator.clone()
}

/// Remembers this device on unlock, rewrites its entry with `gate` and closes the app, so the
/// next launch starts from a remembered device.
fn remembered_with_gate(cx: &mut TestAppContext, store: &Arc<InMemoryCredentialStore>, gate: Gate) {
    let (window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    let keys = view
        .read_with(&visual, |view, _| view.keys().cloned())
        .expect("the directory is unlocked");
    remembered_device::remember_directory(
        store.as_ref(),
        &adamantine_config::data_dir(),
        &keys,
        gate,
    )
    .expect("the entry is rewritten");
    close_app(window, view, visual, cx);
}

fn stored_gate(store: &InMemoryCredentialStore) -> Option<Gate> {
    remembered_device::remembered_gate(store, &adamantine_config::data_dir())
        .expect("the entry reads")
}

fn row(view: &Entity<AppView>, visual: &VisualTestContext) -> OsSignIn {
    settings_modal(view, visual).read_with(visual, |settings, _| settings.os_sign_in().clone())
}

fn locked_reason(view: &Entity<AppView>, visual: &VisualTestContext) -> Option<String> {
    settings_modal(view, visual)
        .read_with(visual, |settings, _| settings.locked_reason(Row::OsSignIn))
}

/// Opens Settings at Data & security and waits for the row to have read the entry.
fn open_data_and_security(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    open_settings_at(visual, Section::DataSecurity);
    wait_until(visual, |visual| !row(view, visual).busy);
}

fn toggle(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    click_in_settings(visual, OS_SIGN_IN_SELECTOR);
    wait_until(visual, |visual| !row(view, visual).busy);
}

#[gpui::test]
async fn a_passing_os_sign_in_opens_straight_into_the_layout(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Gated);
    let passing = Arc::new(ScriptedAuthenticator::passing());

    let (_window, view, mut visual) = relaunch_authenticating(cx, &store, shared(&passing), None);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    assert_eq!(passing.checks(), 1);
    assert_eq!(rendered(&mut visual, UNLOCK_SELECTOR), None);
}

/// Relaunches with a check that fails with `outcome`, unlocks with the typed passkey and says
/// whether any toast showed.
fn unlock_after_failed_check(cx: &mut TestAppContext, outcome: OsReauthError) -> usize {
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Gated);
    let failing = Arc::new(ScriptedAuthenticator::failing(outcome));

    let (_window, view, mut visual) = relaunch_authenticating(cx, &store, shared(&failing), None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    assert_eq!(failing.checks(), 1);
    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    assert!(!showing_layout(&view, &visual));
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(60));
    assert_eq!(stored_gate(&store), Some(Gate::Gated), "the gate stays");
    toast_count(&mut visual)
}

#[gpui::test]
async fn a_cancelled_os_sign_in_shows_the_passkey_field_and_no_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    let toasts = unlock_after_failed_check(cx, OsReauthError::Cancelled);

    assert_eq!(toasts, 0);
}

#[gpui::test]
async fn a_denied_os_sign_in_shows_the_passkey_field_and_no_toast(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    let toasts = unlock_after_failed_check(cx, OsReauthError::Denied);

    assert_eq!(toasts, 0);
}

#[gpui::test]
async fn an_unavailable_os_sign_in_shows_a_sticky_toast_after_unlocking_that_opens_settings(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Gated);
    let unavailable = unavailable();

    let (_window, view, mut visual) =
        relaunch_authenticating(cx, &store, shared(&unavailable), None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    assert!(rendered(&mut visual, UNLOCK_SELECTOR).is_some());
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    advance_feedback_clock(&visual, Duration::from_secs(60));

    assert_eq!(toast_count(&mut visual), 1, "the toast stays");
    assert_toast_text(
        &feedback,
        "OS re-authentication unavailable: no polkit agent",
    );
    click(&mut visual, REMEMBERED_DEVICE_SETTINGS_SELECTOR);
    assert_eq!(breadcrumb(&view, &visual), "Settings / Data & security");
}

#[gpui::test]
async fn remembering_again_after_a_cancelled_os_sign_in_keeps_it_required(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Gated);
    let cancelled = Arc::new(ScriptedAuthenticator::failing(OsReauthError::Cancelled));
    let (_window, view, mut visual) = relaunch_authenticating(cx, &store, shared(&cancelled), None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    unlock_remembering(&view, &mut visual);

    assert_eq!(stored_gate(&store), Some(Gate::Gated));
}

#[gpui::test]
async fn the_os_sign_in_row_is_hidden_without_a_remembered_device(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    let (_window, view, mut visual) = open_with_store(cx, encrypted_dir_startup(), &store, None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);

    open_settings_at(&mut visual, Section::DataSecurity);

    assert!(row_shown(&mut visual, Row::Passkey));
    assert!(!row_shown(&mut visual, Row::OsSignIn));
}

#[gpui::test]
async fn the_os_sign_in_row_sits_below_the_remembered_device_with_what_it_stops(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Ungated);
    let passing = Arc::new(ScriptedAuthenticator::passing());
    let (_window, view, mut visual) = relaunch_authenticating(cx, &store, shared(&passing), None);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    open_data_and_security(&view, &mut visual);

    let device = rendered(
        &mut visual,
        leak(settings_row_selector(Row::RememberedDevice)),
    )
    .expect("device row");
    let sign_in =
        rendered(&mut visual, leak(settings_row_selector(Row::OsSignIn))).expect("OS sign-in row");
    assert!(sign_in.top() >= device.bottom());
    assert!(rendered(&mut visual, "settings-title-Require OS sign-in to unlock").is_some());
    if cfg!(target_os = "linux") {
        assert!(
            rendered(
                &mut visual,
                "settings-description-Asks polkit before using the remembered key. Stops use of \
                 this app, not other programs that can read your keyring."
            )
            .is_some()
        );
    }
    assert_eq!(locked_reason(&view, &visual), None);
    assert!(!row(&view, &visual).required);
    assert_eq!(passing.checks(), 0, "showing the row runs no check");
}

#[gpui::test]
async fn the_os_sign_in_row_is_locked_with_its_reason_when_the_check_cannot_run(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Ungated);
    let unavailable = unavailable();
    let (_window, view, mut visual) =
        relaunch_authenticating(cx, &store, shared(&unavailable), None);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));

    open_data_and_security(&view, &mut visual);
    click_in_settings(&mut visual, OS_SIGN_IN_SELECTOR);
    visual.run_until_parked();

    assert!(row_shown(&mut visual, Row::OsSignIn));
    assert_eq!(locked_reason(&view, &visual).as_deref(), Some(NO_AGENT));
    assert_eq!(unavailable.checks(), 0, "a locked switch runs no check");
    assert!(!row(&view, &visual).required);
    assert_eq!(stored_gate(&store), Some(Gate::Ungated));
}

#[gpui::test]
async fn turning_os_sign_in_on_runs_the_check_and_a_failure_leaves_it_off_with_the_reason(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Ungated);
    let cancelled = Arc::new(ScriptedAuthenticator::failing(OsReauthError::Cancelled));
    let (_window, view, mut visual) = relaunch_authenticating(cx, &store, shared(&cancelled), None);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    open_data_and_security(&view, &mut visual);

    toggle(&view, &mut visual);

    assert_eq!(cancelled.checks(), 1);
    let shown = row(&view, &visual);
    assert!(!shown.required, "the switch stays off");
    assert_eq!(
        shown.problem.as_deref(),
        Some("OS re-authentication was cancelled")
    );
    assert!(rendered(&mut visual, OS_SIGN_IN_PROBLEM_SELECTOR).is_some());
    assert_eq!(stored_gate(&store), Some(Gate::Ungated));
    assert_eq!(
        toast_count(&mut visual),
        0,
        "the reason is shown inline only"
    );
    assert!(feedback.borrow().is_empty());
}

#[gpui::test]
async fn turning_os_sign_in_on_checks_once_and_off_rewrites_the_entry_without_a_check(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Ungated);
    let passing = Arc::new(ScriptedAuthenticator::passing());
    let (window, view, mut visual) = relaunch_authenticating(cx, &store, shared(&passing), None);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    open_data_and_security(&view, &mut visual);

    toggle(&view, &mut visual);
    assert_eq!(passing.checks(), 1);
    assert!(row(&view, &visual).required);
    assert_eq!(row(&view, &visual).problem, None);
    assert_eq!(stored_gate(&store), Some(Gate::Gated));

    toggle(&view, &mut visual);
    assert_eq!(passing.checks(), 1, "turning it off asks nothing");
    assert!(!row(&view, &visual).required);
    assert_eq!(stored_gate(&store), Some(Gate::Ungated));
    close_app(window, view, visual, cx);

    let (_window, view, mut visual) = relaunch_authenticating(cx, &store, shared(&passing), None);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    assert_eq!(passing.checks(), 1, "an ungated launch runs no check");
}

/// A store that reads like the in-memory one and refuses writes while `refusing` is set.
#[derive(Debug, Default)]
struct RefusingWrites {
    entries: InMemoryCredentialStore,
    refusing: AtomicBool,
}

impl CredentialStore for RefusingWrites {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CredentialStoreError> {
        self.entries.get(account)
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), CredentialStoreError> {
        if self.refusing.load(Ordering::SeqCst) {
            return Err(CredentialStoreError {
                message: "keychain locked".to_owned(),
            });
        }
        self.entries.set(account, secret)
    }

    fn delete(&self, account: &str) -> Result<(), CredentialStoreError> {
        self.entries.delete(account)
    }
}

#[gpui::test]
async fn a_store_that_refuses_the_rewrite_shows_why_inline_and_leaves_the_switch(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = Arc::new(RefusingWrites::default());
    let dyn_store: Arc<dyn CredentialStore> = store.clone();
    let passing = Arc::new(ScriptedAuthenticator::passing());
    let inputs = (None, Default::default(), Some(dyn_store), shared(&passing));
    let (_window, view, mut visual) =
        open_visual_authenticating(cx, Default::default(), encrypted_dir_startup(), inputs);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    open_data_and_security(&view, &mut visual);
    store.refusing.store(true, Ordering::SeqCst);

    toggle(&view, &mut visual);

    let shown = row(&view, &visual);
    assert!(!shown.required);
    let problem = shown.problem.expect("the failure is shown inline");
    assert!(problem.contains("keychain locked"), "{problem}");
    assert_eq!(
        remembered_device::remembered_gate(store.as_ref(), &adamantine_config::data_dir())
            .expect("the entry reads"),
        Some(Gate::Ungated)
    );
}

#[gpui::test]
async fn forgetting_the_device_removes_the_os_sign_in_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Gated);
    let passing = Arc::new(ScriptedAuthenticator::passing());
    let (_window, view, mut visual) = relaunch_authenticating(cx, &store, shared(&passing), None);
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    open_data_and_security(&view, &mut visual);
    assert!(row(&view, &visual).required);

    click_in_settings(&mut visual, FORGET_DEVICE_SELECTOR);
    wait_until(&mut visual, |visual| toast_count(visual) == 1);

    assert!(!row_shown(&mut visual, Row::OsSignIn));
    assert!(!remembered_entry_exists(&store));
}

#[gpui::test]
async fn an_unavailable_os_sign_in_still_shows_its_toast_after_remembering_again(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Gated);
    let unavailable = unavailable();
    let (_window, view, mut visual) =
        relaunch_authenticating(cx, &store, shared(&unavailable), None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    unlock_remembering(&view, &mut visual);
    advance_feedback_clock(&visual, Duration::from_secs(60));

    assert_eq!(stored_gate(&store), Some(Gate::Gated));
    assert_eq!(toast_count(&mut visual), 1, "the toast stays");
    assert_toast_text(
        &feedback,
        "OS re-authentication unavailable: no polkit agent",
    );
}

#[gpui::test]
async fn a_gated_entry_can_be_switched_off_while_the_check_is_unavailable(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Gated);
    let unavailable = unavailable();
    let (_window, view, mut visual) =
        relaunch_authenticating(cx, &store, shared(&unavailable), None);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_with_typed_passkey(&view, &mut visual, PASSKEY);
    open_data_and_security(&view, &mut visual);
    assert_eq!(locked_reason(&view, &visual).as_deref(), Some(NO_AGENT));
    assert!(row(&view, &visual).required);
    let checks_at_launch = unavailable.checks();

    toggle(&view, &mut visual);

    assert!(!row(&view, &visual).required);
    assert_eq!(row(&view, &visual).problem, None);
    assert_eq!(stored_gate(&store), Some(Gate::Ungated));
    assert_eq!(locked_reason(&view, &visual).as_deref(), Some(NO_AGENT));

    toggle(&view, &mut visual);

    assert!(!row(&view, &visual).required, "turning it on stays locked");
    assert_eq!(stored_gate(&store), Some(Gate::Ungated));
    assert_eq!(unavailable.checks(), checks_at_launch, "no check ran");
}
