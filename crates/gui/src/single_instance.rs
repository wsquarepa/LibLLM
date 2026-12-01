//! The single-instance focus handshake.
//!
//! The running app listens on a local socket inside its data directory (`.gui.sock`; a named pipe
//! on Windows). A second launch that finds the writer lock held connects, sends one `focus`
//! line and exits. If nothing answers, the holder is not the app (a CLI writer) or has died, and
//! the second launch reports the held lock instead.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::tokio::{Listener as TokioListener, prelude::*};
use interprocess::local_socket::{ListenerOptions, Name, Stream};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, BufReader};
use tokio::sync::mpsc;

#[cfg(unix)]
use interprocess::local_socket::GenericFilePath;
#[cfg(windows)]
use interprocess::local_socket::GenericNamespaced;

pub const SOCKET_FILE: &str = ".gui.sock";

const FOCUS_REQUEST: &str = "focus\n";

/// A request is one short line; reading stops here so a stray client cannot make the listener
/// buffer without bound.
const MAX_REQUEST_BYTES: u64 = 64;

const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(1);

/// Pause after a failed accept so a persistent error cannot spin the listener thread.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(100);

#[derive(Debug, Error)]
pub enum FocusError {
    #[error("cannot name the single-instance socket for {}: {source}", .data_dir.display())]
    Name {
        data_dir: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot listen for a second launch on {}: {source}", .data_dir.display())]
    Listen {
        data_dir: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot start the single-instance listener runtime")]
    Runtime(#[source] io::Error),
    #[error("cannot start the single-instance listener thread: {0}")]
    Thread(#[source] io::Error),
    #[error("no running instance answers for {}: {source}", .data_dir.display())]
    Connect {
        data_dir: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to send the focus request to {}: {source}", .data_dir.display())]
    Send {
        data_dir: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[cfg(unix)]
fn socket_name(data_dir: &Path) -> io::Result<Name<'static>> {
    data_dir.join(SOCKET_FILE).to_fs_name::<GenericFilePath>()
}

/// Named pipes live in a flat namespace, so the name is derived from the canonical data
/// directory path: two launches on the same directory agree on it however they spelled the path.
#[cfg(windows)]
fn socket_name(data_dir: &Path) -> io::Result<Name<'static>> {
    let canonical = data_dir.canonicalize()?;
    let digest = blake3::hash(canonical.as_os_str().as_encoded_bytes());
    format!("adamantine-gui-{}", digest.to_hex()).to_ns_name::<GenericNamespaced>()
}

/// Starts listening for second launches on `data_dir` and returns a channel that yields one
/// item per focus request. The caller must hold the directory's writer lock, which is what makes
/// removing a leftover socket from a previous run safe. The listener thread runs until the
/// process exits or the receiver is dropped.
pub fn listen(data_dir: &Path) -> Result<mpsc::UnboundedReceiver<()>, FocusError> {
    let name = socket_name(data_dir).map_err(|source| FocusError::Name {
        data_dir: data_dir.to_path_buf(),
        source,
    })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(FocusError::Runtime)?;
    let listener = {
        let _entered = runtime.enter();
        ListenerOptions::new()
            .name(name)
            .try_overwrite(true)
            .create_tokio()
            .map_err(|source| FocusError::Listen {
                data_dir: data_dir.to_path_buf(),
                source,
            })?
    };
    let (requests, receiver) = mpsc::unbounded_channel();
    thread::Builder::new()
        .name("adamantine-single-instance".to_owned())
        .spawn(move || runtime.block_on(accept_requests(listener, requests)))
        .map_err(FocusError::Thread)?;
    Ok(receiver)
}

async fn accept_requests(listener: TokioListener, requests: mpsc::UnboundedSender<()>) {
    loop {
        tokio::select! {
            () = requests.closed() => return,
            connection = listener.accept() => match connection {
                Ok(connection) => {
                    let requests = requests.clone();
                    tokio::spawn(async move {
                        if is_focus_request(connection).await && requests.send(()).is_err() {
                            tracing::debug!("single_instance.receiver_closed");
                        }
                    });
                }
                Err(error) => {
                    tracing::warn!(error = %error, "single_instance.accept");
                    tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
                }
            }
        }
    }
}

async fn is_focus_request(connection: impl AsyncRead + Unpin) -> bool {
    let mut line = String::new();
    let mut reader = BufReader::new(connection.take(MAX_REQUEST_BYTES));
    match tokio::time::timeout(REQUEST_READ_TIMEOUT, reader.read_line(&mut line)).await {
        Ok(Ok(_)) if line == FOCUS_REQUEST => true,
        Ok(Ok(_)) => {
            tracing::debug!("single_instance.unknown_request");
            false
        }
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "single_instance.read");
            false
        }
        Err(error) => {
            tracing::debug!(error = %error, "single_instance.read_timeout");
            false
        }
    }
}

/// Asks the instance running on `data_dir` to focus its window.
///
/// Errors with [`FocusError::Connect`] when nothing listens, which means the lock holder is not
/// the desktop app or its socket is stale.
pub fn request_focus(data_dir: &Path) -> Result<(), FocusError> {
    let name = socket_name(data_dir).map_err(|source| FocusError::Name {
        data_dir: data_dir.to_path_buf(),
        source,
    })?;
    let mut stream = Stream::connect(name).map_err(|source| FocusError::Connect {
        data_dir: data_dir.to_path_buf(),
        source,
    })?;
    stream
        .write_all(FOCUS_REQUEST.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|source| FocusError::Send {
            data_dir: data_dir.to_path_buf(),
            source,
        })
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::time::Duration;

    use interprocess::local_socket::Stream;
    use interprocess::local_socket::prelude::*;

    use super::{FocusError, listen, request_focus, socket_name};

    const RECEIVE_TIMEOUT: Duration = Duration::from_secs(10);

    fn next_request(requests: &mut tokio::sync::mpsc::UnboundedReceiver<()>) -> Option<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        runtime
            .block_on(async { tokio::time::timeout(RECEIVE_TIMEOUT, requests.recv()).await })
            .unwrap()
    }

    #[test]
    fn a_focus_request_reaches_the_listener() {
        let dir = tempfile::tempdir().unwrap();
        let mut requests = listen(dir.path()).unwrap();

        request_focus(dir.path()).unwrap();
        request_focus(dir.path()).unwrap();

        assert_eq!(next_request(&mut requests), Some(()));
        assert_eq!(next_request(&mut requests), Some(()));
    }

    #[test]
    fn an_idle_client_does_not_block_a_later_focus_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut requests = listen(dir.path()).unwrap();
        let _idle = Stream::connect(socket_name(dir.path()).unwrap()).unwrap();

        request_focus(dir.path()).unwrap();

        assert_eq!(next_request(&mut requests), Some(()));
    }

    #[test]
    fn requesting_focus_without_a_listener_fails_to_connect() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            request_focus(dir.path()),
            Err(FocusError::Connect { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_socket_file_is_replaced_when_listening() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join(super::SOCKET_FILE);
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        assert!(socket.exists(), "the corpse socket is left behind");
        assert!(matches!(
            request_focus(dir.path()),
            Err(FocusError::Connect { .. })
        ));

        let mut requests = listen(dir.path()).unwrap();

        request_focus(dir.path()).unwrap();
        assert_eq!(next_request(&mut requests), Some(()));
    }

    #[test]
    fn other_lines_are_not_focus_requests() {
        let dir = tempfile::tempdir().unwrap();
        let mut requests = listen(dir.path()).unwrap();
        let name = socket_name(dir.path()).unwrap();
        {
            let mut stream = Stream::connect(name).unwrap();
            stream.write_all(b"quit\n").unwrap();
        }

        request_focus(dir.path()).unwrap();

        assert_eq!(next_request(&mut requests), Some(()));
        assert!(requests.try_recv().is_err());
    }
}
