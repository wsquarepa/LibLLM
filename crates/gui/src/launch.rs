//! Everything between process start and the first window: the data directory choice, the
//! developer-build gate, the 3.x migration, the config, and the writer lock.

use std::path::{Path, PathBuf};

use adamantine_app::data_dir::{
    self, DEV_DEFAULT_DATA_DIR_ENV, DataDirError, OpenedDataDir, dev_build_refuses_default_data_dir,
};
use adamantine_app::data_dir_migration;
use adamantine_config::ConfigError;
use adamantine_core::config::Config;
use clap::Parser;

/// Build channel; developer builds have none. Set at compile time by the release pipeline.
const CHANNEL: &str = match option_env!("ADAMANTINE_CHANNEL") {
    Some(channel) => channel,
    None => data_dir::DEV_CHANNEL,
};

#[derive(Debug, Parser)]
#[command(name = "adamantine", version, about = "Adamantine Chat desktop app")]
pub struct Args {
    /// Data directory path (same meaning as `admc --data`)
    #[arg(short = 'd', long)]
    pub data: Option<PathBuf>,
}

/// A start-up failure to show on the error screen.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    /// The directory to try again, for failures that waiting can fix (a held lock).
    pub retry_dir: Option<PathBuf>,
}

impl Failure {
    /// A failure that retrying cannot fix.
    pub fn fatal(message: String) -> Self {
        Self {
            message,
            retry_dir: None,
        }
    }
}

/// The outcome of taking the data directory, which decides the first screen.
#[derive(Debug)]
pub enum Startup {
    Ready(OpenedDataDir),
    Failed(Failure),
}

/// What the first window opens with.
#[derive(Debug)]
pub struct Launch {
    pub config: Config,
    pub startup: Startup,
}

/// Opens the lock on `data_dir`, or explains why not.
pub fn acquire(data_dir: &Path) -> Startup {
    match data_dir::open_data_dir(data_dir) {
        Ok(opened) => Startup::Ready(opened),
        Err(error) => {
            let retry_dir = matches!(error, DataDirError::Lock(_)).then(|| data_dir.to_path_buf());
            Startup::Failed(Failure {
                message: error.to_string(),
                retry_dir,
            })
        }
    }
}

fn dev_gate_failure() -> Failure {
    Failure {
        message: format!(
            "This is a developer build, which refuses the default data directory ({}). \
             Start it with --data <directory>, or set {DEV_DEFAULT_DATA_DIR_ENV}=1 to use the default.",
            adamantine_config::default_data_dir().display()
        ),
        retry_dir: None,
    }
}

fn migrate_default_data_dir() -> Result<(), data_dir_migration::DataDirMigrationError> {
    data_dir_migration::migrate(
        &adamantine_config::legacy_default_data_dir(),
        &adamantine_config::default_data_dir(),
    )
    .map(|_| ())
}

fn failed_launch(failure: Failure) -> Launch {
    Launch {
        config: Config::default(),
        startup: Startup::Failed(failure),
    }
}

/// Runs the launch order: gate, data directory choice, migration, config, lock.
///
/// A broken `config.toml` is an error: starting on defaults would let the app overwrite the
/// user's file. Everything else that can go wrong is shown on the error screen.
pub fn prepare(
    args: &Args,
    channel: &str,
    dev_opt_in: Option<&str>,
) -> Result<Launch, ConfigError> {
    if dev_build_refuses_default_data_dir(channel, args.data.is_some(), dev_opt_in) {
        return Ok(failed_launch(dev_gate_failure()));
    }
    match &args.data {
        Some(dir) => adamantine_config::set_data_dir(dir.clone())?,
        None => {
            if let Err(error) = migrate_default_data_dir() {
                return Ok(failed_launch(Failure {
                    message: error.to_string(),
                    retry_dir: None,
                }));
            }
        }
    }
    adamantine_config::ensure_dirs()?;
    let config = adamantine_config::load()?;
    let startup = acquire(&adamantine_config::data_dir());
    Ok(Launch { config, startup })
}

/// [`prepare`] for this build and environment.
pub fn prepare_from_environment(args: &Args) -> Result<Launch, ConfigError> {
    let opt_in = std::env::var(DEV_DEFAULT_DATA_DIR_ENV).ok();
    prepare(args, CHANNEL, opt_in.as_deref())
}

#[cfg(test)]
mod tests {
    use adamantine_app::data_dir::DataDirState;
    use adamantine_app::writer_lock::WriterLock;

    use super::{Args, Startup, acquire, prepare};

    #[test]
    fn a_developer_build_without_a_data_directory_is_refused_with_the_rule() {
        let launch = prepare(&Args { data: None }, "unknown", None).unwrap();
        let Startup::Failed(failure) = launch.startup else {
            panic!("the gate did not refuse");
        };
        assert!(failure.message.contains("--data"), "{}", failure.message);
        assert!(
            failure
                .message
                .contains("ADAMANTINE_DEV_DEFAULT_DATA_DIR=1"),
            "{}",
            failure.message
        );
        assert_eq!(failure.retry_dir, None);
    }

    #[test]
    fn an_explicit_data_directory_passes_the_gate_and_is_opened() {
        let dir = tempfile::tempdir().unwrap();
        let args = Args {
            data: Some(dir.path().to_path_buf()),
        };
        let launch = prepare(&args, "unknown", None).unwrap();
        let Startup::Ready(opened) = launch.startup else {
            panic!("the directory was not opened");
        };
        assert_eq!(opened.path(), dir.path());
        assert_eq!(opened.state(), DataDirState::FirstRun);
    }

    #[test]
    fn a_held_directory_fails_with_the_holder_and_can_be_retried() {
        let dir = tempfile::tempdir().unwrap();
        let holder = WriterLock::acquire(dir.path()).unwrap();

        let Startup::Failed(failure) = acquire(dir.path()) else {
            panic!("a held directory was opened");
        };
        assert!(
            failure
                .message
                .contains(&format!("pid {}", std::process::id()))
        );
        assert_eq!(failure.retry_dir.as_deref(), Some(dir.path()));

        drop(holder);
        assert!(matches!(acquire(dir.path()), Startup::Ready(_)));
    }
}
