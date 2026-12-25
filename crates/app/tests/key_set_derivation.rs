//! Has its own test binary because it installs the process-wide tracing subscriber: a scoped one
//! does not reach the derivation's second thread.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use adamantine_core::crypto::{SALT_LEN, derive_key_set};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use zeroize::Zeroizing;

const MEETING_TIMEOUT: Duration = Duration::from_secs(20);

/// Holds each derivation at its start until both have started.
#[derive(Clone, Default)]
struct Rendezvous {
    started: Arc<(Mutex<usize>, Condvar)>,
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper: a poisoned lock means the other derivation already failed"
)]
impl<S: tracing::Subscriber> Layer<S> for Rendezvous {
    fn on_enter(&self, _: &tracing::span::Id, _: Context<'_, S>) {
        let (started, changed) = &*self.started;
        let mut started = started.lock().unwrap();
        *started += 1;
        changed.notify_all();
        let (_started, wait) = changed
            .wait_timeout_while(started, MEETING_TIMEOUT, |started| *started < 2)
            .unwrap();
        assert!(!wait.timed_out(), "the derivations ran one after the other");
    }
}

#[test]
fn both_keys_of_a_set_derive_at_the_same_time() {
    let rendezvous = Rendezvous::default();
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry().with(rendezvous.clone()),
    )
    .unwrap();

    derive_key_set(Zeroizing::new("passkey".to_owned()), &[7; SALT_LEN]).unwrap();

    assert_eq!(*rendezvous.started.0.lock().unwrap(), 2);
}
