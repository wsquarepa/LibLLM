//! OS re-authentication ("OS sign-in"): the check a gated remembered device runs at launch, the
//! Settings row that turns it on and off, and the install of a missing polkit action from that
//! row. A scripted authenticator stands in for the OS, and a scripted installer for `pkexec`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use adamantine_app::os_reauth::policy_install::{PolicyInstallError, PolicyInstaller};
use adamantine_app::os_reauth::{
    Availability, OsAuthenticator, OsReauthError, ScriptedAuthenticator,
};
use adamantine_app::remembered_device::{
    self, CredentialStore, CredentialStoreError, Gate, InMemoryCredentialStore,
};
use adamantine_gui::app_view::{
    AppView, FeedbackText, POLKIT_NOT_RELOADED, REMEMBERED_DEVICE_SETTINGS_SELECTOR,
};
use adamantine_gui::launch::{self, Target};
use adamantine_gui::screens::UNLOCK_SELECTOR;
use adamantine_gui::settings_modal::{
    CLOSE_SELECTOR, FORGET_DEVICE_SELECTOR, OS_SIGN_IN_INSTALL_SELECTOR,
    OS_SIGN_IN_MANUAL_STEPS_SELECTOR, OS_SIGN_IN_SELECTOR, OsSignIn, Row, Section,
    settings_row_selector, settings_status_selector,
};
use gpui::{Entity, Pixels, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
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
    settings_modal(view, visual).read_with(visual, |settings, cx| {
        settings.locked_reason(Row::OsSignIn, cx)
    })
}

/// Opens Settings at Data & security and waits for the row to have read the entry.
/// How tall the OS sign-in row is laid out.
fn row_height(visual: &mut VisualTestContext) -> Pixels {
    bounds_of(visual, leak(settings_row_selector(Row::OsSignIn)))
        .size
        .height
}

/// Whether the OS sign-in row says anything in place of its description.
fn says_something(visual: &mut VisualTestContext) -> bool {
    rendered(visual, leak(settings_status_selector(Row::OsSignIn))).is_some()
}

fn open_data_and_security(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    open_settings_at(visual, Section::DataSecurity);
    wait_until(visual, |visual| !row(view, visual).busy());
}

fn toggle(view: &Entity<AppView>, visual: &mut VisualTestContext) {
    click_in_settings(visual, OS_SIGN_IN_SELECTOR);
    wait_until(visual, |visual| !row(view, visual).busy());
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

/// Relaunches with a check that fails with `outcome` and an askpass program that prints the
/// passkey, and checks that askpass opens the directory with no toast and the gate kept.
#[cfg(unix)]
fn askpass_after_failed_check(cx: &mut TestAppContext, outcome: OsReauthError) {
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Gated);
    let failing = Arc::new(ScriptedAuthenticator::failing(outcome));
    let tools = tempfile::tempdir().expect("askpass dir");
    let askpass = askpass_script(tools.path(), &format!("echo '{PASSKEY}'"));

    let (_window, view, mut visual) =
        relaunch_authenticating(cx, &store, shared(&failing), Some(askpass));
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    advance_feedback_clock(&visual, Duration::from_secs(60));

    assert_eq!(failing.checks(), 1);
    assert_eq!(rendered(&mut visual, UNLOCK_SELECTOR), None);
    assert_eq!(toast_count(&mut visual), 0);
    assert_eq!(stored_gate(&store), Some(Gate::Gated), "the gate stays");
}

#[cfg(unix)]
#[gpui::test]
async fn a_cancelled_os_sign_in_falls_to_a_configured_askpass(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    askpass_after_failed_check(cx, OsReauthError::Cancelled);
}

#[cfg(unix)]
#[gpui::test]
async fn a_denied_os_sign_in_falls_to_a_configured_askpass(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    askpass_after_failed_check(cx, OsReauthError::Denied);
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
    assert_toast_text(&feedback, "OS sign-in unavailable: no polkit agent");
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
                "settings-description-Asks you to sign in to your system before using the \
                 remembered key. Other programs can still read your keyring."
            )
            .is_some()
        );
    }
    assert_eq!(locked_reason(&view, &visual), None);
    assert_eq!(row(&view, &visual).gate, Gate::Ungated);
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
    assert!(
        rendered(&mut visual, leak(settings_status_selector(Row::OsSignIn))).is_some(),
        "the reason is drawn in the row, in place of its description"
    );
    assert_eq!(
        rendered(&mut visual, leak(format!("settings-note-{NO_AGENT}"))),
        None,
        "no line is added to the row"
    );
    assert_eq!(unavailable.checks(), 0, "a locked switch runs no check");
    assert_eq!(row(&view, &visual).gate, Gate::Ungated);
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
    let height = row_height(&mut visual);

    toggle(&view, &mut visual);

    assert_eq!(row_height(&mut visual), height);
    assert_eq!(cancelled.checks(), 1);
    let shown = row(&view, &visual);
    assert_eq!(shown.gate, Gate::Ungated, "the switch stays off");
    assert_eq!(shown.problem.as_deref(), Some("OS sign-in was cancelled"));
    assert!(rendered(&mut visual, leak(settings_status_selector(Row::OsSignIn))).is_some());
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
    assert_eq!(row(&view, &visual).gate, Gate::Gated);
    assert_eq!(row(&view, &visual).problem, None);
    assert_eq!(stored_gate(&store), Some(Gate::Gated));

    toggle(&view, &mut visual);
    assert_eq!(passing.checks(), 1, "turning it off asks nothing");
    assert_eq!(row(&view, &visual).gate, Gate::Ungated);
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
    let inputs = TestInputs {
        askpass: None,
        environment: Default::default(),
        store: Some(dyn_store),
        authenticator: shared(&passing),
        policy_installer: None,
    };
    let (_window, view, mut visual) =
        open_visual_authenticating(cx, Default::default(), encrypted_dir_startup(), inputs);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    open_data_and_security(&view, &mut visual);
    store.refusing.store(true, Ordering::SeqCst);

    toggle(&view, &mut visual);

    let shown = row(&view, &visual);
    assert_eq!(shown.gate, Gate::Ungated);
    let problem = shown.problem.expect("the failure is shown inline");
    assert!(problem.contains("keychain locked"), "{problem}");
    assert_eq!(
        remembered_device::remembered_gate(store.as_ref(), &adamantine_config::data_dir())
            .expect("the entry reads"),
        Some(Gate::Ungated)
    );
}

#[gpui::test]
async fn a_store_that_refuses_turning_it_off_shows_why_inline_and_keeps_it_required(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let store = Arc::new(RefusingWrites::default());
    let dyn_store: Arc<dyn CredentialStore> = store.clone();
    let passing = Arc::new(ScriptedAuthenticator::passing());
    let inputs = TestInputs {
        askpass: None,
        environment: Default::default(),
        store: Some(dyn_store),
        authenticator: shared(&passing),
        policy_installer: None,
    };
    let (_window, view, mut visual) =
        open_visual_authenticating(cx, Default::default(), encrypted_dir_startup(), inputs);
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    open_data_and_security(&view, &mut visual);
    toggle(&view, &mut visual);
    assert_eq!(row(&view, &visual).gate, Gate::Gated);
    store.refusing.store(true, Ordering::SeqCst);

    toggle(&view, &mut visual);

    let shown = row(&view, &visual);
    assert_eq!(shown.gate, Gate::Gated, "the switch stays on");
    let problem = shown.problem.expect("the failure is shown inline");
    assert!(problem.contains("keychain locked"), "{problem}");
    assert_eq!(
        remembered_device::remembered_gate(store.as_ref(), &adamantine_config::data_dir())
            .expect("the entry reads"),
        Some(Gate::Gated)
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
    assert_eq!(row(&view, &visual).gate, Gate::Gated);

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
    wait_until(&mut visual, |visual| toast_count(visual) == 1);
    advance_feedback_clock(&visual, Duration::from_secs(60));

    assert_eq!(stored_gate(&store), Some(Gate::Gated));
    assert_eq!(toast_count(&mut visual), 1, "the toast stays");
    assert_toast_text(&feedback, "OS sign-in unavailable: no polkit agent");
}

#[gpui::test]
async fn an_unavailable_os_sign_in_still_shows_its_toast_when_remembering_again_fails(
    cx: &mut TestAppContext,
) {
    let feedback = capture_feedback(cx);
    let _data_dir = isolated_data_dir();
    let store = Arc::new(RefusingWrites::default());
    let dyn_store: Arc<dyn CredentialStore> = store.clone();
    let passing = Arc::new(ScriptedAuthenticator::passing());
    let (window, view, mut visual) = open_visual_authenticating(
        cx,
        Default::default(),
        encrypted_dir_startup(),
        TestInputs {
            askpass: None,
            environment: Default::default(),
            store: Some(dyn_store.clone()),
            authenticator: shared(&passing),
            policy_installer: None,
        },
    );
    wait_until(&mut visual, |visual| is_idle(&view, visual));
    unlock_remembering(&view, &mut visual);
    let keys = view
        .read_with(&visual, |view, _| view.keys().cloned())
        .expect("the directory is unlocked");
    remembered_device::remember_directory(
        store.as_ref(),
        &adamantine_config::data_dir(),
        &keys,
        Gate::Gated,
    )
    .expect("the entry is rewritten");
    close_app(window, view, visual, cx);
    store.refusing.store(true, Ordering::SeqCst);
    let startup = launch::acquire(&Target::explicit(adamantine_config::data_dir()));
    let (_window, view, mut visual) = open_visual_authenticating(
        cx,
        saved_config(),
        startup,
        TestInputs {
            askpass: None,
            environment: Default::default(),
            store: Some(dyn_store),
            authenticator: shared(&unavailable()),
            policy_installer: None,
        },
    );
    wait_until(&mut visual, |visual| is_idle(&view, visual));

    unlock_remembering(&view, &mut visual);
    wait_until(&mut visual, |visual| toast_count(visual) == 2);
    advance_feedback_clock(&visual, Duration::from_secs(60));

    let shown = feedback.borrow();
    assert!(
        shown.contains(&FeedbackText::Toast(
            "Could not remember this device".into()
        )),
        "{shown:?}"
    );
    assert_eq!(
        shown.last(),
        Some(&FeedbackText::Toast(
            "OS sign-in unavailable: no polkit agent".into()
        ))
    );
    drop(shown);
    assert_eq!(toast_count(&mut visual), 2, "both toasts stay");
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
    assert_eq!(row(&view, &visual).gate, Gate::Gated);
    let checks_at_launch = unavailable.checks();

    toggle(&view, &mut visual);

    assert_eq!(row(&view, &visual).gate, Gate::Ungated);
    assert_eq!(row(&view, &visual).problem, None);
    assert_eq!(stored_gate(&store), Some(Gate::Ungated));
    assert_eq!(locked_reason(&view, &visual).as_deref(), Some(NO_AGENT));

    toggle(&view, &mut visual);

    assert_eq!(
        row(&view, &visual).gate,
        Gate::Ungated,
        "turning it on stays locked"
    );
    assert_eq!(stored_gate(&store), Some(Gate::Ungated));
    assert_eq!(unavailable.checks(), checks_at_launch, "no check ran");
}

const ACTION_MISSING: &str = "the polkit action dev.wsquarepa.Adamantine.unlock is not installed";
/// What the row says of a missing polkit action.
const NOT_SET_UP: &str = "OS sign-in is not set up yet";

/// polkit without the action registered, until the scripted installer installs it.
#[derive(Debug, Default)]
struct UnregisteredAction {
    registered: AtomicBool,
}

impl OsAuthenticator for UnregisteredAction {
    fn mechanism(&self) -> &'static str {
        "scripted"
    }

    fn availability(&self) -> Availability {
        if self.registered.load(Ordering::SeqCst) {
            Availability::Available
        } else {
            Availability::PolkitActionMissing {
                reason: ACTION_MISSING.to_owned(),
            }
        }
    }

    fn authenticate(&self) -> Result<(), OsReauthError> {
        if self.registered.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(OsReauthError::Unavailable {
                reason: ACTION_MISSING.to_owned(),
            })
        }
    }
}

/// An installer that stands in for `pkexec`: it can run while `pkexec_on_path` is set, each
/// install waits for the test's answer, and a successful one registers the action unless
/// `polkit_lags` is set, as when polkitd has not reloaded its actions yet.
#[derive(Debug)]
struct ScriptedInstaller {
    pkexec_on_path: bool,
    polkit_lags: AtomicBool,
    action: Arc<UnregisteredAction>,
    answers: Mutex<Receiver<Result<(), PolicyInstallError>>>,
    installs: AtomicUsize,
}

impl ScriptedInstaller {
    fn installs(&self) -> usize {
        self.installs.load(Ordering::SeqCst)
    }
}

impl PolicyInstaller for ScriptedInstaller {
    fn can_run(&self) -> bool {
        self.pkexec_on_path
    }

    fn install(&self) -> Result<(), PolicyInstallError> {
        self.installs.fetch_add(1, Ordering::SeqCst);
        let answer = self
            .answers
            .lock()
            .expect("no install panicked")
            .recv()
            .expect("the test answers every install");
        if answer.is_ok() && !self.polkit_lags.load(Ordering::SeqCst) {
            self.action.registered.store(true, Ordering::SeqCst);
        }
        answer
    }
}

/// The app relaunched on a remembered directory whose check reports `availability`'s
/// authenticator, with Settings open at Data & security and a scripted installer that can run
/// while `pkexec_on_path` is set.
struct InstallSetup {
    _window: WindowHandle<Root>,
    view: Entity<AppView>,
    visual: VisualTestContext,
    store: Arc<InMemoryCredentialStore>,
    installer: Arc<ScriptedInstaller>,
    answer: Sender<Result<(), PolicyInstallError>>,
}

fn install_setup(
    cx: &mut TestAppContext,
    authenticator: impl FnOnce(&Arc<UnregisteredAction>) -> Arc<dyn OsAuthenticator>,
    pkexec_on_path: bool,
) -> InstallSetup {
    let store = in_memory_store();
    remembered_with_gate(cx, &store, Gate::Ungated);
    let action = Arc::new(UnregisteredAction::default());
    let (answer, answers) = mpsc::channel();
    let installer = Arc::new(ScriptedInstaller {
        pkexec_on_path,
        polkit_lags: AtomicBool::new(false),
        action: action.clone(),
        answers: Mutex::new(answers),
        installs: AtomicUsize::new(0),
    });
    let shared_installer: Arc<dyn PolicyInstaller> = installer.clone();
    let (window, view, mut visual) = relaunch_with_inputs(
        cx,
        &store,
        authenticator(&action),
        None,
        Some(shared_installer),
    );
    wait_until(&mut visual, |visual| showing_layout(&view, visual));
    open_data_and_security(&view, &mut visual);
    InstallSetup {
        _window: window,
        view,
        visual,
        store,
        installer,
        answer,
    }
}

fn unregistered(action: &Arc<UnregisteredAction>) -> Arc<dyn OsAuthenticator> {
    action.clone()
}

/// Clicks "Set up OS sign-in…" and lets the install start.
fn start_install(setup: &mut InstallSetup) {
    click_in_settings(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR);
    let installer = setup.installer.clone();
    wait_until(&mut setup.visual, |_| installer.installs() == 1);
}

/// Answers the install in flight and waits for the row to show the outcome.
fn finish_install(setup: &mut InstallSetup, answer: Result<(), PolicyInstallError>) {
    setup.answer.send(answer).expect("the install waits");
    let view = setup.view.clone();
    wait_until(&mut setup.visual, |visual| !row(&view, visual).busy());
}

#[gpui::test]
async fn a_missing_polkit_action_locks_the_row_and_offers_to_install_it(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    let mut setup = install_setup(cx, unregistered, true);

    assert_eq!(
        locked_reason(&setup.view, &setup.visual).as_deref(),
        Some(NOT_SET_UP)
    );
    assert!(rendered(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR).is_some());
    assert_eq!(
        setup.installer.installs(),
        0,
        "showing the row installs nothing"
    );
}

#[gpui::test]
async fn a_check_that_cannot_run_for_another_reason_offers_no_install(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();

    let mut setup = install_setup(cx, |_| unavailable(), true);

    assert_eq!(
        locked_reason(&setup.view, &setup.visual).as_deref(),
        Some(NO_AGENT)
    );
    assert_eq!(
        rendered(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR),
        None
    );
}

#[gpui::test]
async fn installing_the_polkit_action_shows_progress_then_unlocks_the_row(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut setup = install_setup(cx, unregistered, true);

    let height = row_height(&mut setup.visual);
    let button = bounds_of(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR);

    start_install(&mut setup);

    assert!(row(&setup.view, &setup.visual).busy());
    assert_eq!(
        bounds_of(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR).size,
        button.size,
        "the button keeps its size, and so its neighbour its place"
    );
    assert_eq!(row_height(&mut setup.visual), height);
    assert!(says_something(&mut setup.visual));
    click_in_settings(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR);
    setup.visual.run_until_parked();
    assert_eq!(
        setup.installer.installs(),
        1,
        "a second install cannot start"
    );

    finish_install(&mut setup, Ok(()));

    assert_eq!(locked_reason(&setup.view, &setup.visual), None);
    assert_eq!(row(&setup.view, &setup.visual).problem, None);
    assert_eq!(
        rendered(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR),
        None
    );
    assert!(!says_something(&mut setup.visual));
    toggle(&setup.view, &mut setup.visual);
    assert_eq!(row(&setup.view, &setup.visual).gate, Gate::Gated);
    assert_eq!(stored_gate(&setup.store), Some(Gate::Gated));
}

#[gpui::test]
async fn an_install_polkit_has_not_loaded_yet_says_to_reopen_settings(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut setup = install_setup(cx, unregistered, true);
    setup.installer.polkit_lags.store(true, Ordering::SeqCst);
    start_install(&mut setup);

    finish_install(&mut setup, Ok(()));

    assert_eq!(row(&setup.view, &setup.visual).problem, None);
    assert!(says_something(&mut setup.visual));
    assert_eq!(
        locked_reason(&setup.view, &setup.visual).as_deref(),
        Some(POLKIT_NOT_RELOADED),
        "it does not also say that nothing is set up"
    );

    setup
        .installer
        .action
        .registered
        .store(true, Ordering::SeqCst);
    click(&mut setup.visual, CLOSE_SELECTOR);
    open_data_and_security(&setup.view, &mut setup.visual);

    assert_eq!(locked_reason(&setup.view, &setup.visual), None);
    assert_eq!(row(&setup.view, &setup.visual).problem, None);
}

#[gpui::test]
async fn a_failed_install_shows_the_exit_status_and_stderr_inline_and_offers_it_again(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut setup = install_setup(cx, unregistered, true);
    let height = row_height(&mut setup.visual);
    start_install(&mut setup);

    finish_install(
        &mut setup,
        Err(PolicyInstallError::Failed {
            code: Some(126),
            stderr: "Error executing command as another user: Not authorized".to_owned(),
        }),
    );

    assert_eq!(
        row(&setup.view, &setup.visual).problem.as_deref(),
        Some(
            "pkexec exited with status 126: Error executing command as another user: Not authorized"
        )
    );
    assert_eq!(row_height(&mut setup.visual), height);
    assert!(says_something(&mut setup.visual));
    assert_eq!(
        locked_reason(&setup.view, &setup.visual).as_deref(),
        Some(NOT_SET_UP)
    );

    click_in_settings(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR);
    let installer = setup.installer.clone();
    wait_until(&mut setup.visual, |_| installer.installs() == 2);
    finish_install(&mut setup, Ok(()));
    assert_eq!(locked_reason(&setup.view, &setup.visual), None);
}

#[gpui::test]
async fn without_pkexec_the_reason_points_to_the_manual_steps(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut setup = install_setup(cx, unregistered, true);
    start_install(&mut setup);

    finish_install(&mut setup, Err(PolicyInstallError::NoPkexec));

    let reason = locked_reason(&setup.view, &setup.visual).expect("the row stays locked");
    assert!(reason.starts_with(NOT_SET_UP), "{reason}");
    assert!(reason.contains("pkexec is not on PATH"), "{reason}");
    assert!(reason.contains("manual steps"), "{reason}");
    assert!(rendered(&mut setup.visual, OS_SIGN_IN_MANUAL_STEPS_SELECTOR).is_some());
    assert_eq!(
        rendered(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR),
        None
    );
    assert_eq!(row(&setup.view, &setup.visual).problem, None);
}

#[gpui::test]
async fn without_pkexec_on_path_the_row_points_to_the_manual_steps_on_every_opening(
    cx: &mut TestAppContext,
) {
    let _data_dir = isolated_data_dir();
    let mut setup = install_setup(cx, unregistered, false);

    for opening in ["first", "reopened"] {
        let reason = locked_reason(&setup.view, &setup.visual).expect("the row is locked");
        assert!(reason.starts_with(NOT_SET_UP), "{opening}: {reason}");
        assert!(
            reason.contains("pkexec is not on PATH"),
            "{opening}: {reason}"
        );
        assert!(reason.contains("manual steps"), "{opening}: {reason}");
        assert!(
            rendered(&mut setup.visual, OS_SIGN_IN_MANUAL_STEPS_SELECTOR).is_some(),
            "{opening}"
        );
        assert_eq!(
            rendered(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR),
            None,
            "{opening}"
        );
        click(&mut setup.visual, CLOSE_SELECTOR);
        open_data_and_security(&setup.view, &mut setup.visual);
    }
    assert_eq!(setup.installer.installs(), 0);
}

#[gpui::test]
async fn settings_reopened_during_the_install_still_show_it_running(cx: &mut TestAppContext) {
    let _data_dir = isolated_data_dir();
    let mut setup = install_setup(cx, unregistered, true);
    start_install(&mut setup);

    click(&mut setup.visual, CLOSE_SELECTOR);
    open_settings_at(&mut setup.visual, Section::DataSecurity);

    assert!(row(&setup.view, &setup.visual).busy());
    assert!(says_something(&mut setup.visual));
    click_in_settings(&mut setup.visual, OS_SIGN_IN_INSTALL_SELECTOR);
    setup.visual.run_until_parked();
    assert_eq!(
        setup.installer.installs(),
        1,
        "a second install cannot start"
    );

    finish_install(&mut setup, Ok(()));

    assert_eq!(locked_reason(&setup.view, &setup.visual), None);
}
