# One import flow, with kind adapters

Every import, from the desktop app or from `admc import`, runs through one engine in `adamantine-app`. The engine owns detection order, chosen kinds, size checks, collision handling (Rename, Replace, Skip in the app; fail in `admc`) and per-item results. Each importable kind plugs in an adapter that supplies:

- the extensions it accepts and a signature its detector looks for;
- a parser with its size cap that returns one or more items, since one file can hold several (a preset export, a theme set), and a one-line preview per item.

An adapter stores nothing. Every kind but Theme is an object of the database, and one catalog (`adamantine_app::stored`) lists the objects of a kind and finds one by name, ignoring case; the engine inserts an item, or replaces the fields of the object its name finds. A theme goes to the theme store (ADR-0025). Collisions are decided by name, and Replace keeps the stored object's typed id, so every session reference survives it. A Macro's id is its name (ADR-0021), which nothing refers to.

Detection is by signature, never by whether a parser happens to accept the file: the card parser accepts any JSON object with a `name`, so "it parses" would take macros, presets, World books and theme sets for cards. The adapters that accept a file's extension are tried in one fixed order, signature-keyed kinds before the Character card, and the first whose signature matches wins. The order is macro (`kind`), each preset kind (its own keys), World book (`entries`), theme set (`themes` array, app only), then Character card (`spec`, a `data` object, or a V1 card field). A file whose signature matches nothing (every `.txt`, which Persona and System prompt both accept) needs its kind chosen. An Import… button on the list of one kind settles only such a file, as that kind if it reads the extension: what a file holds decides before where it was opened from, so a World book picked in the Characters list is a World book. A kind the user chooses for the file, on its row or with `--type`, is taken as given and skips detection.

Each item is its own row with its own collision choice and commits in its own transaction, so one bad item never blocks the others. When any row replaces stored data, a backup is taken first and its failure aborts the commit.

Per-surface import code was rejected. 3.x grew detection in the CLI only, and each new kind (themes, presets, macros) would otherwise add its own picker, rules and collision policy. Giving each adapter its own find, list, insert and replace was tried first and dropped: listing and finding by name are the same for every kind, and the copies passed ids around as text.
