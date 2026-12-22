# Authored objects are keyed by UUID

Extends ADR-0013's identity model from presets to every other authored object stored in the database: Character cards, Personas, system prompts and World books.

Each of these kinds is identified only by a UUID primary key. A name is free text: it is trimmed, must not be empty, has no length limit, and is unique within its kind case-insensitively among live rows. The database enforces uniqueness through a stored folded key (the trimmed name in Unicode lowercase) under a unique index that excludes deleted rows. Renaming changes the name and nothing else.

Every stored reference is a UUID: session links, message speakers, attachment tables, and `config.toml` defaults (rewritten after the migration commits, by ADR-0013's two-phase rule). Names are resolved to UUIDs at input boundaries: `admc` arguments, `admc edit`, and import. A `config.toml` whose World book list still holds 3.x names, because its rewrite has not succeeded yet, is also resolved at turn time: each turn resolves those names among the stored books as the rewrite would, until the rewrite replaces them with UUIDs. Importing assigns a new UUID, except that Replace on a name collision keeps the existing row's UUID so its references hold. Built-in rows, such as the built-in system prompts, are seeded with fixed, well-known UUIDs.

Presets follow the same naming rule. Instruct, context and reasoning presets were brought under it by schema v23, and sampling presets by v26: a sampling name was until then stored as written and unique only as spelled, so v26 trims each, names a blank one "Unnamed", and renames a collision as v23 does, keeping the Default sampling preset's name. One naming rule across the Library outweighs keeping a padded or case-variant sampling name.

What deletion does to references is decided per kind in its spec. Presets move their sessions to the kind's default (ADR-0013). A deleted Character card keeps its UUID and name, with all content cleared, so old chats and messages still name their speaker. A deleted Persona likewise keeps its UUID and name, with its description and picture cleared. Its sessions keep sending, and `{{user}}` still resolves to that name.

Each kind's spec owns its own migration. Where a row's slug was derived from its name, converting needs no deduplication: two names equal case-insensitively always produced the same slug, so slug uniqueness already guarantees name uniqueness. Rows written by the 3.x file-to-database `migrate` tool are keyed by raw file stem instead, for every kind it imported, so two rows of a kind can share a folded name and a name can be blank; each kind's migration handles both. The World book and system prompt migrations name a blank-named row by its old slug, trimmed, and give a row whose folded name an earlier row already has the first free " (2)", " (3)" suffix, in row order; the system prompt migration counts the built-ins' names as taken first. Each World book's UUID is derived from its stored slug verbatim (`worldbook:<stored slug>`), which was the 3.x primary key and so is unique.

## Consequences

- Renaming can no longer orphan a session. In 3.x and 4.0, renaming a card deleted its row and re-inserted it under a new slug, leaving every reference behind.
- Names made only of non-ASCII characters, which all slugified to the same empty slug, become ordinary distinct names.
- `slugify` stops being a storage key. It survives only inside the migrations and in resolving the 3.x World book names of a `config.toml` not yet rewritten.
- UUIDs are stable across restore. Restoring a backup older than a UUID migration re-runs that migration, and `config.toml` references (the default persona, global world books, preset defaults) must still resolve afterwards. Every migration that mints UUIDs for existing rows therefore derives them as UUIDv5 from the application namespace UUID `340fecf1-477f-419a-81eb-26945ab16a16` and the name `<kind>:<old slug>` (for example `character:ada`), so a re-run yields the same UUIDs. Rows created after migration get UUIDv4.

Keeping slugs and rewriting every reference inside the rename transaction was rejected. Every new referencing column would have to join that rewrite, and the database could not enforce the links.
