# Presets live in the database, keyed by UUID

Supersedes v4-cleanup decision D-1 (sampling stays global). Name uniqueness is refined by ADR-0018 (case-insensitive across every authored kind), and the restore flag `--discard-presets` is generalized by ADR-0024 to `--discard-newer-data`.

Every preset kind (sampling, instruct, context, reasoning) is stored in the encrypted database, one table per kind, and identified only by a UUID primary key. A preset's name is free text (spaces allowed) and unique within its kind; renaming changes the name and nothing else. Every stored reference is a UUID: the `config.toml` defaults for new sessions and every session link. Names are resolved to UUIDs only at input boundaries, such as `admc -t <name>`. The `presets/` directory stops being a storage location, and with it go the file-stem lookup, case-insensitive name matching, `backward_compat_alias`, `ensure_default_presets`, `regenerate_builtins`, and the `*_presets_dir()` helpers.

Built-in presets are seeded rows with fixed, well-known UUIDs, replacing the `include_str!` tables that are resolved by name. Each kind has one default that can never be deleted: Default (sampling), Mistral V3-Tekken (instruct), Default (context), and Off (reasoning). The two names that today are sentinels and never files, Raw (instruct) and Off (reasoning), become seeded rows too, so "no template" and "no reasoning split" are ordinary references instead of magic strings. Deleting a preset that is in use moves its sessions to the kind's default and deletes it in one transaction, after a confirmation naming the count.

Every session links to a sampling preset through `sessions.sampling_preset_id`, NOT NULL, a foreign key, so the database enforces the link. An explicit default row was chosen over "null means default" so there is one resolution path. `admc` resolves a session's sampling through the link, and its command-line flags still override per run (D-11).

## Migration

Numbered migrations, shared by `admc` and run on the main connection (ADR-0002), do all of this, each step inside its migration's transaction:

- creates the tables and seeds the built-ins;
- imports every `presets/{instruct,template,reasoning}/*.json` file under a new UUID, named by its file stem, which is the identity the file had. A file whose stem matches a built-in's name replaces that built-in row's content and keeps its fixed UUID, because today such a file shadows the built-in;
- seeds Default sampling from `config.toml [sampling]`;
- backfills every session to Default sampling.

After the migrations commit, `config.toml` is rewritten atomically: preset names become UUIDs (legacy aliases resolved once), and `[sampling]` is dropped. The imported files are then deleted. A file that does not parse is left in place and named in a warning, never silently dropped. If the config rewrite fails, the next start finds names where UUIDs belong and runs the same name-to-UUID step again; that step changes nothing once the rewrite has succeeded.

## Consequences

- Backups snapshot only `data.db`, so presets are covered by backups for the first time.
- A backup older than a preset table holds none of those presets. Sampling presets reached the database in an earlier migration than the other kinds, and neither the `[sampling]` section nor the preset files they were first made from outlive their migration. Restoring a backup that lacks any preset table the live database has is therefore refused unless the user accepts the loss (`admc recover restore --discard-presets`).
- Server-template matching returns preset UUIDs instead of names. `dismissed_template_prompts` is keyed by the server template's hash and is unaffected.
- Sharing goes through Library export and import: an exported preset is a file, and importing one always assigns a new UUID.
- Files keyed by name were rejected because a rename would have to rewrite every reference, and because loose files would sit outside encryption and backups.
