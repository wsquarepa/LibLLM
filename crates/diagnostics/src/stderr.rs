//! The desktop app's diagnostics: `tracing` events written to stderr, filtered by the value the
//! process read from [`LOG_FILTER_ENV`].

use std::ffi::OsStr;

use tracing_subscriber::EnvFilter;

use crate::{DiagnosticsError, LOG_FILTER_ENV};

/// The filter when [`LOG_FILTER_ENV`] is unset: a normal run writes only problems.
const DEFAULT_FILTER: &str = "warn";

/// Installs the process's subscriber, writing the events that pass the filter `env_value` to
/// stderr. `env_value` is [`LOG_FILTER_ENV`] as the process read it, `None` when it is unset,
/// which filters at `warn`; an `env_logger`-style directive such as
/// `info,adamantine_storage::db=debug` is accepted.
///
/// # Errors
///
/// [`DiagnosticsError::NonUnicodeFilter`] or [`DiagnosticsError::InvalidEnvFilter`] when the
/// value cannot be read as a filter, and [`DiagnosticsError::InstallSubscriber`] when the process
/// already has a subscriber.
pub fn init(env_value: Option<&OsStr>) -> Result<(), DiagnosticsError> {
    tracing_subscriber::fmt()
        .with_env_filter(filter(env_value)?)
        .with_writer(std::io::stderr)
        .try_init()
        .map_err(DiagnosticsError::InstallSubscriber)
}

fn filter(env_value: Option<&OsStr>) -> Result<EnvFilter, DiagnosticsError> {
    let directive = match env_value {
        None => DEFAULT_FILTER,
        Some(value) => value.to_str().ok_or(DiagnosticsError::NonUnicodeFilter {
            variable: LOG_FILTER_ENV,
        })?,
    };
    EnvFilter::try_new(directive).map_err(|source| DiagnosticsError::InvalidEnvFilter {
        variable: LOG_FILTER_ENV,
        directive: directive.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use tracing_subscriber::filter::LevelFilter;

    use super::*;

    #[test]
    fn an_unset_variable_filters_at_warn() {
        let filter = filter(None).unwrap();

        assert_eq!(filter.max_level_hint(), Some(LevelFilter::WARN));
    }

    #[test]
    fn a_set_variable_is_the_filter() {
        let filter = filter(Some(OsStr::new("debug"))).unwrap();

        assert_eq!(filter.max_level_hint(), Some(LevelFilter::DEBUG));
    }

    #[test]
    fn an_invalid_directive_is_an_error_naming_the_variable() {
        let error = filter(Some(OsStr::new("[unclosed"))).unwrap_err();

        assert!(error.to_string().contains(LOG_FILTER_ENV), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_unicode_is_an_error_naming_the_variable() {
        use std::os::unix::ffi::OsStrExt as _;

        let error = filter(Some(OsStr::from_bytes(b"de\xffbug"))).unwrap_err();

        assert!(matches!(
            error,
            DiagnosticsError::NonUnicodeFilter {
                variable: LOG_FILTER_ENV
            }
        ));
        assert_eq!(error.to_string(), "ADAMANTINE_LOG is not valid Unicode");
    }
}
