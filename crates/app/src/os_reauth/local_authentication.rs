//! OS re-authentication through LocalAuthentication: an `LAContext` evaluating the device-owner
//! policy, which Touch ID, a paired Apple Watch or the account password satisfies, so a Mac
//! without Touch ID is covered. A biometrics-only policy would lock those Macs out.
//!
//! The binding's methods are all `unsafe fn`, so this module is the one place the workspace's
//! `unsafe_code` lint is expected; each call states its invariant.

use std::sync::mpsc;

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::Bool;
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};

use super::la_error::{self, ReportedError};
use super::{Availability, OsAuthenticator, OsReauthError};

/// What the prompt says the check is for, after the name of the app asking.
const LOCALIZED_REASON: &str = "use the remembered key to open your sessions";
const NO_REPLY_REASON: &str = "LocalAuthentication ended without an answer";

/// A fresh context, one per check, so no earlier evaluation is reused.
fn new_context() -> Retained<LAContext> {
    // SAFETY: `+[LAContext new]` takes no arguments and returns an owned, initialised context.
    unsafe { LAContext::new() }
}

fn reported(error: &NSError) -> ReportedError {
    ReportedError {
        domain: error.domain().to_string(),
        code: error.code(),
    }
}

/// `reply`, unchanged, once the compiler has proved it `Send`. The framework calls the reply
/// block on a private queue, so everything the block captures has to be sendable.
fn sendable<F: Fn(Bool, *mut NSError) + Send + 'static>(reply: F) -> F {
    reply
}

/// LocalAuthentication with `LAPolicy::DeviceOwnerAuthentication`.
#[derive(Debug, Default)]
pub struct LocalAuthenticationAuthenticator;

impl OsAuthenticator for LocalAuthenticationAuthenticator {
    fn mechanism(&self) -> &'static str {
        "local-authentication"
    }

    fn availability(&self) -> Availability {
        // The error out-parameter is autoreleased, and a blocking thread's implicit pool may
        // never drain, so this pool releases it once its code and domain are copied out.
        autoreleasepool(|_| {
            let context = new_context();
            // SAFETY: the context is valid, the policy is one of the framework's own constants,
            // and the binding turns the error out-parameter into the returned `Result`.
            let preflight =
                unsafe { context.canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthentication) };
            la_error::availability(preflight.err().as_deref().map(reported))
        })
    }

    fn authenticate(&self) -> Result<(), OsReauthError> {
        let context = new_context();
        let (sender, receiver) = mpsc::channel();
        let reply = RcBlock::new(sendable(move |success: Bool, error: *mut NSError| {
            // SAFETY: the framework passes nil or an `NSError` that stays valid for this call.
            let error = unsafe { error.as_ref() }.map(reported);
            // The receiver lives until `authenticate` has the first reply, and the framework
            // replies once, so a send can fail only for a second reply, which nobody waits for.
            let _ = sender.send(la_error::evaluation_outcome(success.as_bool(), error));
        }));
        let localized_reason = NSString::from_str(LOCALIZED_REASON);
        // SAFETY: the block is sendable, as the framework requires because it calls the block on
        // a private queue, and `sendable` has checked that. The context, policy constant and
        // reason are valid for the call, and the framework copies the block it keeps.
        unsafe {
            context.evaluatePolicy_localizedReason_reply(
                LAPolicy::DeviceOwnerAuthentication,
                &localized_reason,
                &reply,
            );
        }
        // Only the framework's copy may hold the sender now, so a block it drops unanswered ends
        // the wait instead of blocking forever.
        drop(reply);
        let outcome = receiver.recv().unwrap_or_else(|_| {
            Err(OsReauthError::Unavailable {
                reason: NO_REPLY_REASON.to_owned(),
            })
        });
        // The context lives until the reply, since releasing it cancels the evaluation.
        drop(context);
        outcome
    }
}
