# One import flow, with kind adapters

Every import, from the desktop app or from `admc import`, runs through one engine in `adamantine-app`. The engine owns detection order, forced kinds, size checks, collision handling (Rename, Replace, Skip in the app; fail in `admc`) and per-file results. Each importable kind plugs in an adapter that supplies:

- the extensions it accepts and a detector;
- a parser with its size cap and a one-line preview;
- four storage operations: find by name case-insensitively, insert, replace a found item's fields in place, and list names.

The engine never touches keys. Collisions are decided by name, and Replace keeps the stored item's identity, so every session reference survives it. The key scheme behind an adapter (slugs today, UUIDs after v4-character-editor's migration) can change without touching the engine or the Import view.

Auto-detection tries the adapters that accept a file's extension in one fixed order, Character card first, then World book, then later kinds in the order they are added, and the first match wins. A file no adapter detects (every `.txt`, which Persona and System prompt both accept) needs its kind chosen. An Import… button with a kind preset forces that kind, as `--type` does, and never re-detects.

Each row commits in its own transaction, so one bad file never blocks the others. When any row replaces stored data, a backup is taken first and its failure aborts the commit.

Per-surface import code was rejected. 3.x grew detection in the CLI only, and each new kind (themes, presets, macros) would otherwise add its own picker, rules and collision policy. A single generic parser registry with no storage operations was also rejected, because collision handling needs to look up and replace stored items, and that is kind-specific.
