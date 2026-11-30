# One import flow, with kind adapters

Every import, from the desktop app or from `admc import`, runs through one engine in `adamantine-app`. The engine owns detection order, forced kinds, size checks, collision handling (Rename, Replace, Skip in the app; fail in `admc`) and per-item results. Each importable kind plugs in an adapter that supplies:

- the extensions it accepts and a signature its detector looks for;
- a parser with its size cap that returns one or more items, since one file can hold several (a preset export, a theme set), and a one-line preview per item;
- four storage operations: find by name case-insensitively, insert, replace a found item's fields in place, and list names.

The engine never touches keys. Collisions are decided by name, and Replace keeps the stored item's identity, so every session reference survives it. The key scheme behind an adapter (slugs today, UUIDs after each kind's own migration under ADR-0018) can change without touching the engine or the Import view.

Detection is by signature, never by whether a parser happens to accept the file: the card parser accepts any JSON object with a `name`, so "it parses" would take macros, presets, World books and theme sets for cards. The adapters that accept a file's extension are tried in one fixed order, signature-keyed kinds before the Character card, and the first whose signature matches wins. The order is macro (`kind`), each preset kind (its own keys), World book (`entries`), theme set (`themes` array, app only), then Character card (`spec`, a `data` object, or a V1 card field). A file whose signature matches nothing (every `.txt`, which Persona and System prompt both accept) needs its kind chosen. An Import… button with a kind preset forces that kind, as `--type` does, and never re-detects.

Each item is its own row with its own collision choice and commits in its own transaction, so one bad item never blocks the others. When any row replaces stored data, a backup is taken first and its failure aborts the commit.

Per-surface import code was rejected. 3.x grew detection in the CLI only, and each new kind (themes, presets, macros) would otherwise add its own picker, rules and collision policy. A single generic parser registry with no storage operations was also rejected, because collision handling needs to look up and replace stored items, and that is kind-specific.
