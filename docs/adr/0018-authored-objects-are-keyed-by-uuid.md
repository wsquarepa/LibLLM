# Authored objects are keyed by UUID

Extends ADR-0013's identity model from presets to every other authored object stored in the database: Character cards, Personas, system prompts and World books.

Each of these kinds is identified only by a UUID primary key. A name is free text: it is trimmed, must not be empty, has no length limit, and is unique within its kind case-insensitively among live rows. The database enforces uniqueness through a stored folded key (the trimmed name in Unicode lowercase) under a unique index that excludes deleted rows. Renaming changes the name and nothing else.

Every stored reference is a UUID: session links, message speakers, attachment tables, and `config.toml` defaults (rewritten after the migration commits, by ADR-0013's two-phase rule). Names are resolved to UUIDs only at input boundaries: `admc` arguments, `admc edit`, and import. Importing assigns a new UUID, except that Replace on a name collision keeps the existing row's UUID so its references hold. Built-in rows, such as the built-in system prompts, are seeded with fixed, well-known UUIDs.

What deletion does to references is decided per kind in its spec. Presets move their sessions to the kind's default (ADR-0013). A deleted Character card keeps its UUID and name, with all content cleared, so old chats and messages still name their speaker. A deleted Persona is removed and its references are set to null.

Each kind's spec owns its own migration. Converting from slugs never needs to deduplicate names: two names equal case-insensitively always produced the same slug, so slug uniqueness already guarantees name uniqueness.

## Consequences

- Renaming can no longer orphan a session. In 3.x and 4.0, renaming a card deleted its row and re-inserted it under a new slug, leaving every reference behind.
- Names made only of non-ASCII characters, which all slugified to the same empty slug, become ordinary distinct names.
- `slugify` stops being a storage key. It survives only inside the migrations.
- UUIDs are stable across restore. Restoring a backup older than a UUID migration re-runs that migration, and `config.toml` references (the default persona, global world books, preset defaults) must still resolve afterwards. Every migration that mints UUIDs for existing rows therefore derives them as UUIDv5 from the application namespace UUID `340fecf1-477f-419a-81eb-26945ab16a16` and the name `<kind>:<old slug>` (for example `character:ada`), so a re-run yields the same UUIDs. Rows created after migration get UUIDv4.

Keeping slugs and rewriting every reference inside the rename transaction was rejected. Every new referencing column would have to join that rewrite, and the database could not enforce the links.
