# One writer per data directory

Amends ADR-0003.

Any process that writes to a data directory holds an advisory exclusive lock on a lock file inside it: the desktop app for its lifetime, CLI write commands for their duration. A second writer fails immediately with exit code 4 and the holder's pid; read-only commands never take the lock. A second launch of the desktop app focuses the running window instead. This replaces the `BEGIN IMMEDIATE` liveness probe that only the `db` subcommands ran, and it is what makes whole-file config saves (last writer wins) and the app's in-memory caches safe. Full multi-writer support (`PRAGMA data_version` polling, cache invalidation, config merging) was rejected as far more code for a case that one lock removes.
