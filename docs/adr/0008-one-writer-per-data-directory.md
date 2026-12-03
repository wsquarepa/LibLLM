# One writer per data directory

Amends ADR-0003.

Any process that writes to a data directory holds an advisory exclusive lock on a lock file inside it: the desktop app for its lifetime, CLI write commands for their duration. A second writer fails immediately with exit code 4 and the holder's pid; read-only commands never take the lock. A second launch of the desktop app focuses the running window instead. This replaces the `BEGIN IMMEDIATE` liveness probe that only the `db` subcommands ran, and it is what makes whole-file config saves (last writer wins) and the app's in-memory caches safe. Full multi-writer support (`PRAGMA data_version` polling, cache invalidation, config merging) was rejected as far more code for a case that one lock removes.

## Decision: closing the window ends the app

The desktop app quits when its window closes, on macOS too. The macOS convention of staying open without a window would keep the writer lock and block every `admc` write with nothing on screen to explain it.

## Decision: single-instance focus

The desktop app listens on a local socket at `<data dir>/.gui.sock` (a named pipe on Windows, named after a hash of the canonical data directory path) using the `interprocess` crate while it holds the writer lock. A second launch whose lock acquisition fails with `Held` connects and sends `focus\n`. It exits 0 after the running instance acknowledges the request and queues the window activation. When closing begins, the running instance refuses new requests. A refusal or missing acknowledgment sends the second launch to the held-lock screen with the holder's pid and a Retry button. On Unix the next listener removes the previous socket file when it binds, which is safe because only the lock holder binds. The directory validation rules treat `.gui.sock` like `.lock` and `.lock.pid`: it never makes a directory non-empty. The lock itself, not the socket, stays the source of truth for who may write, so a missing or unreachable socket never lets a second writer in. The pid in `.lock.pid` alone could name the holder but cannot ask it to do anything, which is why the socket exists.
