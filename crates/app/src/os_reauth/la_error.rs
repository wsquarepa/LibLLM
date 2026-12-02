//! What LocalAuthentication's answer means for the user. Pure, so it is tested on every
//! platform; the macOS shell that asks `LAContext` is `local_authentication`.

use super::{Availability, OsReauthError};

/// `LAErrorDomain`, the domain of every `LAError`.
const LA_ERROR_DOMAIN: &str = "com.apple.LocalAuthentication";

// `LAError.Code` values, from `LocalAuthentication/LAError.h`
// (https://developer.apple.com/documentation/localauthentication/laerror-swift.struct/code).
const AUTHENTICATION_FAILED: isize = -1;
const USER_CANCEL: isize = -2;
const USER_FALLBACK: isize = -3;
const SYSTEM_CANCEL: isize = -4;
const PASSCODE_NOT_SET: isize = -5;
/// Also `touchIDNotAvailable`.
const BIOMETRY_NOT_AVAILABLE: isize = -6;
/// Also `touchIDLockout`.
const BIOMETRY_LOCKOUT: isize = -8;
const APP_CANCEL: isize = -9;
const NOT_INTERACTIVE: isize = -1004;

const NO_ERROR_REASON: &str = "LocalAuthentication refused without saying why";

/// An `NSError` that LocalAuthentication reported: its domain and code.
#[derive(Clone, Debug)]
pub(super) struct ReportedError {
    pub domain: String,
    pub code: isize,
}

/// The outcome of `evaluatePolicy:localizedReason:reply:`, from the two arguments of its reply:
/// whether the policy was satisfied and, when it was not, the error, which should never be nil
/// then but is read as unavailable if it is.
///
/// The groups follow what Apple's `LAError.Code` documentation says each code means:
/// - `userCancel` (the user tapped Cancel), `appCancel` (the app cancelled), `systemCancel` (the
///   system cancelled, such as when another app came forward) and `userFallback` (the user
///   tapped the fallback button) are cancelled: the prompt ended without the user proving or
///   failing to prove their identity. Under the device-owner policy the password is already the
///   fallback, so a fallback tap means the user chose not to answer here.
/// - `authenticationFailed` (the user failed to give valid credentials) is denied.
/// - Every other code is unavailable, because it says the check could not run: Touch ID locked
///   out (`biometryLockout`), no account password (`passcodeNotSet`), no biometry
///   (`biometryNotAvailable`), a process that may not show UI (`notInteractive`), or a code this
///   build does not know. So is an error from any other domain.
pub(super) fn evaluation_outcome(
    success: bool,
    error: Option<ReportedError>,
) -> Result<(), OsReauthError> {
    if success {
        return Ok(());
    }
    let Some(error) = error else {
        return Err(OsReauthError::Unavailable {
            reason: NO_ERROR_REASON.to_owned(),
        });
    };
    if error.domain == LA_ERROR_DOMAIN {
        match error.code {
            USER_CANCEL | APP_CANCEL | SYSTEM_CANCEL | USER_FALLBACK => {
                return Err(OsReauthError::Cancelled);
            }
            AUTHENTICATION_FAILED => return Err(OsReauthError::Denied),
            _ => {}
        }
    }
    Err(OsReauthError::Unavailable {
        reason: unavailable_reason(error),
    })
}

/// Whether the check can run, from the error `canEvaluatePolicy:error:` reported: `None` when
/// it reported none. Any error means the policy cannot be evaluated here.
pub(super) fn availability(error: Option<ReportedError>) -> Availability {
    match error {
        None => Availability::Available,
        Some(error) => Availability::Unavailable {
            reason: unavailable_reason(error),
        },
    }
}

/// Why the check cannot run, for the user, ending in the error's code.
fn unavailable_reason(ReportedError { domain, code }: ReportedError) -> String {
    if domain != LA_ERROR_DOMAIN {
        return format!("LocalAuthentication reported {domain} error {code}");
    }
    let description = match code {
        PASSCODE_NOT_SET => "this Mac account has no password",
        BIOMETRY_NOT_AVAILABLE => "Touch ID is not available",
        BIOMETRY_LOCKOUT => "Touch ID is locked after too many failed attempts",
        NOT_INTERACTIVE => "this process may not show the sign-in prompt",
        _ => "LocalAuthentication cannot check your identity",
    };
    format!("{description} (LAError {code})")
}

#[cfg(test)]
mod tests {
    use super::{Availability, OsReauthError, ReportedError, availability, evaluation_outcome};

    fn local_authentication_error(code: isize) -> Option<ReportedError> {
        Some(ReportedError {
            domain: "com.apple.LocalAuthentication".to_owned(),
            code,
        })
    }

    #[test]
    fn a_successful_evaluation_passes() {
        assert_eq!(evaluation_outcome(true, None), Ok(()));
    }

    #[test]
    fn a_prompt_stopped_by_the_user_the_app_or_the_system_is_cancelled() {
        let user_cancel = -2;
        let user_fallback = -3;
        let system_cancel = -4;
        let app_cancel = -9;

        for code in [user_cancel, user_fallback, system_cancel, app_cancel] {
            assert_eq!(
                evaluation_outcome(false, local_authentication_error(code)),
                Err(OsReauthError::Cancelled),
                "LAError {code}"
            );
        }
    }

    #[test]
    fn credentials_the_system_refused_are_a_denial() {
        let authentication_failed = -1;

        assert_eq!(
            evaluation_outcome(false, local_authentication_error(authentication_failed)),
            Err(OsReauthError::Denied)
        );
    }

    #[test]
    fn a_locked_out_touch_id_is_unavailable_with_its_reason() {
        let biometry_lockout = -8;

        assert_eq!(
            evaluation_outcome(false, local_authentication_error(biometry_lockout)),
            Err(OsReauthError::Unavailable {
                reason: "Touch ID is locked after too many failed attempts (LAError -8)".to_owned()
            })
        );
    }

    #[test]
    fn a_check_that_cannot_run_is_unavailable_and_names_its_code() {
        let passcode_not_set = -5;
        let biometry_not_available = -6;
        let not_interactive = -1004;
        let unknown = -42;

        for code in [
            passcode_not_set,
            biometry_not_available,
            not_interactive,
            unknown,
        ] {
            let outcome = evaluation_outcome(false, local_authentication_error(code));
            let Err(OsReauthError::Unavailable { reason }) = outcome else {
                panic!("LAError {code} gave {outcome:?}");
            };
            assert!(reason.ends_with(&format!("(LAError {code})")), "{reason}");
        }
    }

    #[test]
    fn an_error_from_another_domain_is_unavailable_and_names_it() {
        let outcome = evaluation_outcome(
            false,
            Some(ReportedError {
                domain: "NSOSStatusErrorDomain".to_owned(),
                code: -34018,
            }),
        );

        assert_eq!(
            outcome,
            Err(OsReauthError::Unavailable {
                reason: "LocalAuthentication reported NSOSStatusErrorDomain error -34018"
                    .to_owned()
            })
        );
    }

    #[test]
    fn a_policy_the_preflight_accepts_is_available() {
        assert_eq!(availability(None), Availability::Available);
    }

    #[test]
    fn a_policy_the_preflight_refuses_is_unavailable_with_its_reason() {
        let passcode_not_set = -5;

        assert_eq!(
            availability(local_authentication_error(passcode_not_set)),
            Availability::Unavailable {
                reason: "this Mac account has no password (LAError -5)".to_owned()
            }
        );
    }

    #[test]
    fn a_failure_without_an_error_is_unavailable() {
        assert_eq!(
            evaluation_outcome(false, None),
            Err(OsReauthError::Unavailable {
                reason: "LocalAuthentication refused without saying why".to_owned()
            })
        );
    }
}
