# Macros and regex rules live in the encrypted database

Extends ADR-0013 to two more authored kinds.

Macros and regex rules are stored in the encrypted database, not in `config.toml`. They are authored objects edited in the Library (ADR-0010), so they belong with the other authored kinds: encrypted, covered by backups, and included in "Export database". `config.toml` keeps only configuration values.

Each kind chooses its identity by how it is referred to:

- A **macro** is keyed by its name. Nothing refers to a macro except its name typed after `/macro`, so the reason ADR-0013 gave presets UUIDs (a rename would rewrite every reference) does not apply. Names are unique case-insensitively among macros, by the folded key ADR-0018 defines (the trimmed name in Unicode lowercase), and contain no whitespace because a run's name ends at the first whitespace. Macros are the one authored kind ADR-0018's UUID rule does not cover, because they have no stored references.
- A **regex rule** is keyed by a UUID with a `position` column, because rules form one ordered list and their names need not be unique. v4-regex-rules owns the details.

Each kind has its own numbered migration (ADR-0002). The legacy config table is passed in through `MigrationInputs` and imported once, keeping invalid entries as written instead of dropping them. After the migrations commit, the config rewrite that runs on every open removes the imported table. That step changes nothing once done, so a failed rewrite retries on the next open. A table found in the config after the import is removed without importing it, and each entry the database does not already hold is reported: a sticky toast in the app, stderr from `admc`. For macros, two 3.x names that differ only by case are kept by suffixing the later one (`-2`, then the first free number) and reporting the rename.

## Consequences

- A backup taken before a kind's migration holds none of that kind, and the config table it came from is gone. The restore guard over kinds a backup lacks a table for, owned by v4-data-management, gains a row for each table, and every row counts since neither kind has built-ins.
- Macros are shared through Library export and import as files, as presets are. Regex rules have no import or export, because the import flow resolves collisions by name (ADR-0023) and rule names are not unique.
- Keeping the `[macros]` and `[[regex]]` tables as the source of truth was rejected: they would sit outside encryption and backups, and the Library would edit a hand-editable file whose changes it would also have to merge.
