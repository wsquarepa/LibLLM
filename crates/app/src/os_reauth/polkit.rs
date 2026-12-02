//! OS re-authentication through polkit: `CheckAuthorization` of the action [`ACTION_ID`] on the
//! system bus, with this process's own bus name as the subject and user interaction allowed, so
//! the desktop's polkit agent prompts and the user's PAM modules (a fingerprint reader, a face
//! scan) apply. The action is declared by [`POLICY`], which has to be installed in the system
//! polkit actions directory.

use std::collections::HashMap;

use thiserror::Error;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::Value;

use super::{Availability, OsAuthenticator, OsReauthError};

/// The polkit action the check asks about.
pub const ACTION_ID: &str = "dev.wsquarepa.Adamantine.unlock";

/// The policy file that declares [`ACTION_ID`], embedded from the one the packages install so
/// that the in-app install writes the same bytes.
pub(super) const POLICY: &str =
    include_str!("../../../../packaging/linux/dev.wsquarepa.Adamantine.policy");

const AUTHORITY_NAME: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY_INTERFACE: &str = "org.freedesktop.PolicyKit1.Authority";
/// `CheckAuthorizationFlags.AllowUserInteraction`.
const ALLOW_USER_INTERACTION: u32 = 0x1;
/// The detail an agent sets when the user dismissed its prompt.
const DISMISSED_DETAIL: &str = "polkit.dismissed";
const NO_AGENT_REASON: &str = "no polkit authentication agent answered";

/// polkit's answer to `CheckAuthorization` (`(bba{ss})`): whether the subject is authorised,
/// whether it could be by authenticating, and polkit's details.
type AuthorizationResult = (bool, bool, HashMap<String, String>);

/// One entry of `EnumerateActions` (`(ssssssuuua{ss})`). Only the first field, the action id,
/// is read.
type ActionDescription = (
    String,
    String,
    String,
    String,
    String,
    String,
    u32,
    u32,
    u32,
    HashMap<String, String>,
);

/// What a polkit answer means for the user. An agent that the user dismissed reports
/// `polkit.dismissed`; a challenge left standing while user interaction was allowed means no
/// agent answered.
fn outcome((authorized, challenge, details): &AuthorizationResult) -> Result<(), OsReauthError> {
    if *authorized {
        Ok(())
    } else if details
        .get(DISMISSED_DETAIL)
        .is_some_and(|value| value == "true")
    {
        Err(OsReauthError::Cancelled)
    } else if *challenge {
        Err(OsReauthError::Unavailable {
            reason: NO_AGENT_REASON.to_owned(),
        })
    } else {
        Err(OsReauthError::Denied)
    }
}

/// Why the check cannot run. Only a missing action can be fixed from the app, by installing
/// [`POLICY`].
#[derive(Debug, Error)]
enum Unreachable {
    #[error("the polkit action {ACTION_ID} is not installed")]
    ActionMissing,
    #[error("the system bus cannot be reached")]
    SystemBus(#[source] zbus::Error),
    #[error("no polkit authority answered")]
    NoAuthority(#[source] zbus::Error),
    #[error("the system bus gave this process no name")]
    NoBusName,
    #[error("the polkit check failed")]
    Check(#[source] zbus::Error),
}

impl Unreachable {
    /// The reason to show the user: this error and the zbus error under it. Only one level,
    /// because zbus's own `Display` already includes the error it wraps.
    fn reason(&self) -> String {
        match std::error::Error::source(self) {
            Some(zbus_error) => format!("{self}: {zbus_error}"),
            None => self.to_string(),
        }
    }
}

impl From<Unreachable> for Availability {
    fn from(unreachable: Unreachable) -> Self {
        let reason = unreachable.reason();
        match unreachable {
            Unreachable::ActionMissing => Self::PolkitActionMissing { reason },
            Unreachable::SystemBus(_)
            | Unreachable::NoAuthority(_)
            | Unreachable::NoBusName
            | Unreachable::Check(_) => Self::Unavailable { reason },
        }
    }
}

/// Whether polkit's enumeration of its registered actions includes [`ACTION_ID`].
fn registration(actions: &[ActionDescription]) -> Result<(), Unreachable> {
    if actions.iter().any(|action| action.0 == ACTION_ID) {
        Ok(())
    } else {
        Err(Unreachable::ActionMissing)
    }
}

/// The polkit authority on a new system bus connection, once it has said that [`ACTION_ID`] is
/// registered. Errors with why the check cannot run: no system bus, no polkit authority, or the
/// action not installed.
fn authority_with_action() -> Result<(Connection, Proxy<'static>), Unreachable> {
    let connection = Connection::system().map_err(Unreachable::SystemBus)?;
    let authority = Proxy::new(
        &connection,
        AUTHORITY_NAME,
        AUTHORITY_PATH,
        AUTHORITY_INTERFACE,
    )
    .map_err(Unreachable::NoAuthority)?;
    let actions: Vec<ActionDescription> = authority
        .call("EnumerateActions", &("",))
        .map_err(Unreachable::NoAuthority)?;
    registration(&actions)?;
    Ok((connection, authority))
}

/// Asks polkit, which can block while its agent prompts the user. Errors with why the check
/// could not be made.
fn check_authorization(
    connection: &Connection,
    authority: &Proxy<'_>,
) -> Result<AuthorizationResult, Unreachable> {
    let name = connection.unique_name().ok_or(Unreachable::NoBusName)?;
    let subject = (
        "system-bus-name",
        HashMap::from([("name", Value::from(name.as_str()))]),
    );
    let details: HashMap<&str, &str> = HashMap::new();
    authority
        .call(
            "CheckAuthorization",
            &(subject, ACTION_ID, details, ALLOW_USER_INTERACTION, ""),
        )
        .map_err(Unreachable::Check)
}

/// polkit, through whichever agent the session runs. Each call opens its own system bus
/// connection, since a check is rare and the subject is that connection's bus name.
#[derive(Debug, Default)]
pub struct PolkitAuthenticator;

impl OsAuthenticator for PolkitAuthenticator {
    fn mechanism(&self) -> &'static str {
        "polkit"
    }

    fn availability(&self) -> Availability {
        match authority_with_action() {
            Ok(_) => Availability::Available,
            Err(unreachable) => unreachable.into(),
        }
    }

    fn authenticate(&self) -> Result<(), OsReauthError> {
        let answer = authority_with_action()
            .and_then(|(connection, authority)| check_authorization(&connection, &authority))
            .map_err(|unreachable| OsReauthError::Unavailable {
                reason: unreachable.reason(),
            })?;
        outcome(&answer)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{
        ACTION_ID, ActionDescription, AuthorizationResult, Availability, OsReauthError, POLICY,
        Unreachable, outcome, registration,
    };

    fn answer(authorized: bool, challenge: bool, details: &[(&str, &str)]) -> AuthorizationResult {
        let details: HashMap<String, String> = details
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect();
        (authorized, challenge, details)
    }

    #[test]
    fn an_authorised_subject_passes() {
        assert_eq!(outcome(&answer(true, false, &[])), Ok(()));
    }

    #[test]
    fn a_challenge_left_standing_means_no_agent_answered() {
        assert_eq!(
            outcome(&answer(false, true, &[])),
            Err(OsReauthError::Unavailable {
                reason: "no polkit authentication agent answered".to_owned()
            })
        );
    }

    #[test]
    fn no_authorisation_without_a_challenge_is_a_denial() {
        assert_eq!(
            outcome(&answer(false, false, &[])),
            Err(OsReauthError::Denied)
        );
    }

    #[test]
    fn a_prompt_the_agent_reports_dismissed_is_cancelled() {
        assert_eq!(
            outcome(&answer(false, false, &[("polkit.dismissed", "true")])),
            Err(OsReauthError::Cancelled)
        );
    }

    #[test]
    fn the_packaged_policy_declares_the_action_the_check_asks_about() {
        let declarations = [
            format!(r#"<action id="{ACTION_ID}">"#),
            "<message>Authentication is required to unlock Adamantine Chat</message>".to_owned(),
            "<allow_any>auth_self</allow_any>".to_owned(),
            "<allow_inactive>auth_self</allow_inactive>".to_owned(),
            "<allow_active>auth_self</allow_active>".to_owned(),
        ];

        for declaration in declarations {
            assert!(POLICY.contains(&declaration), "{declaration}");
        }
    }

    fn action(id: &str) -> ActionDescription {
        (
            id.to_owned(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            0,
            0,
            0,
            HashMap::new(),
        )
    }

    #[test]
    fn an_enumeration_without_the_action_reports_it_missing_so_it_can_be_installed() {
        let missing = registration(&[action("org.freedesktop.policykit.exec")])
            .expect_err("the action is not registered");

        assert_eq!(
            Availability::from(missing),
            Availability::PolkitActionMissing {
                reason: "the polkit action dev.wsquarepa.Adamantine.unlock is not installed"
                    .to_owned()
            }
        );
    }

    #[test]
    fn an_enumeration_with_the_action_lets_the_check_run() {
        assert!(
            registration(&[action("org.freedesktop.policykit.exec"), action(ACTION_ID)]).is_ok()
        );
    }

    #[test]
    fn a_missing_authority_is_unavailable_with_the_bus_error_and_offers_no_install() {
        let bus_error =
            zbus::Error::Failure("org.freedesktop.PolicyKit1 is not running".to_owned());

        assert_eq!(
            Availability::from(Unreachable::NoAuthority(bus_error)),
            Availability::Unavailable {
                reason: "no polkit authority answered: org.freedesktop.PolicyKit1 is not running"
                    .to_owned()
            }
        );
    }

    #[test]
    fn an_unreachable_system_bus_names_its_io_error_once() {
        let bus_error = zbus::Error::InputOutput(std::sync::Arc::new(std::io::Error::from(
            std::io::ErrorKind::NotFound,
        )));
        let expected = format!("the system bus cannot be reached: {bus_error}");

        assert_eq!(
            Availability::from(Unreachable::SystemBus(bus_error)),
            Availability::Unavailable { reason: expected }
        );
    }
}
