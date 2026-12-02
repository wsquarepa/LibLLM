//! What Windows Hello's answer means for the user. Pure, so it is tested on every platform; the
//! Windows shell that asks `UserConsentVerifier` is `windows_hello`.

use super::{Availability, OsReauthError};

// `UserConsentVerificationResult` values
// (https://learn.microsoft.com/en-us/uwp/api/windows.security.credentials.ui.userconsentverificationresult).
const VERIFIED: i32 = 0;
const RETRIES_EXHAUSTED: i32 = 5;
const CANCELED: i32 = 6;

// The values both `UserConsentVerificationResult` and `UserConsentVerifierAvailability`
// (https://learn.microsoft.com/en-us/uwp/api/windows.security.credentials.ui.userconsentverifieravailability)
// give when the check cannot run.
const AVAILABLE: i32 = 0;
const DEVICE_NOT_PRESENT: i32 = 1;
const NOT_CONFIGURED_FOR_USER: i32 = 2;
const DISABLED_BY_POLICY: i32 = 3;
const DEVICE_BUSY: i32 = 4;

/// The outcome of a verification request, from its `UserConsentVerificationResult` value.
///
/// `Verified` passes, `Canceled` (the user dismissed the prompt) is cancelled, and
/// `RetriesExhausted` (the user failed to verify too many times; Windows reports no separate
/// mismatch) is denied. Every other value, including one this build does not know, says the
/// check could not run and is unavailable with its reason.
pub(super) fn verification_outcome(result: i32) -> Result<(), OsReauthError> {
    match result {
        VERIFIED => Ok(()),
        CANCELED => Err(OsReauthError::Cancelled),
        RETRIES_EXHAUSTED => Err(OsReauthError::Denied),
        _ => Err(OsReauthError::Unavailable {
            reason: format!(
                "{} (UserConsentVerificationResult {result})",
                cannot_run_description(result)
            ),
        }),
    }
}

/// Whether the check can run, from the `UserConsentVerifierAvailability` value that
/// `CheckAvailabilityAsync` gave: `Available` is available, and every other value, including one
/// this build does not know, is unavailable with its reason.
pub(super) fn availability(value: i32) -> Availability {
    match value {
        AVAILABLE => Availability::Available,
        _ => Availability::Unavailable {
            reason: format!(
                "{} (UserConsentVerifierAvailability {value})",
                cannot_run_description(value)
            ),
        },
    }
}

/// Why the check cannot run, for the user, from a value both enumerations share.
fn cannot_run_description(value: i32) -> &'static str {
    match value {
        DEVICE_NOT_PRESENT => "no Windows Hello device is present",
        NOT_CONFIGURED_FOR_USER => "Windows Hello is not set up for this account",
        DISABLED_BY_POLICY => "Windows Hello is turned off by policy",
        DEVICE_BUSY => "the Windows Hello device is busy",
        _ => "Windows Hello gave an answer this build does not know",
    }
}

#[cfg(test)]
mod tests {
    use super::{Availability, OsReauthError, availability, verification_outcome};

    #[test]
    fn a_verified_user_passes() {
        let verified = 0;

        assert_eq!(verification_outcome(verified), Ok(()));
    }

    #[test]
    fn a_dismissed_prompt_is_cancelled() {
        let canceled = 6;

        assert_eq!(
            verification_outcome(canceled),
            Err(OsReauthError::Cancelled)
        );
    }

    #[test]
    fn exhausting_the_retries_is_a_denial() {
        let retries_exhausted = 5;

        assert_eq!(
            verification_outcome(retries_exhausted),
            Err(OsReauthError::Denied)
        );
    }

    #[test]
    fn a_verification_that_could_not_run_is_unavailable_with_its_reason() {
        let cases = [
            (1, "no Windows Hello device is present"),
            (2, "Windows Hello is not set up for this account"),
            (3, "Windows Hello is turned off by policy"),
            (4, "the Windows Hello device is busy"),
            (42, "Windows Hello gave an answer this build does not know"),
        ];

        for (result, description) in cases {
            assert_eq!(
                verification_outcome(result),
                Err(OsReauthError::Unavailable {
                    reason: format!("{description} (UserConsentVerificationResult {result})")
                }),
            );
        }
    }

    #[test]
    fn an_available_verifier_is_available() {
        let available = 0;

        assert_eq!(availability(available), Availability::Available);
    }

    #[test]
    fn a_verifier_that_cannot_run_is_unavailable_with_its_reason() {
        let cases = [
            (1, "no Windows Hello device is present"),
            (2, "Windows Hello is not set up for this account"),
            (3, "Windows Hello is turned off by policy"),
            (4, "the Windows Hello device is busy"),
            (42, "Windows Hello gave an answer this build does not know"),
        ];

        for (value, description) in cases {
            assert_eq!(
                availability(value),
                Availability::Unavailable {
                    reason: format!("{description} (UserConsentVerifierAvailability {value})")
                },
            );
        }
    }
}
