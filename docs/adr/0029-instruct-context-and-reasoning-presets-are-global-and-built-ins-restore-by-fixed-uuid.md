# Instruct, context and reasoning presets are global, and built-ins restore by fixed UUID

Extends ADR-0013.

Instruct, context and reasoning presets are not linked from sessions. The Settings › Generation default of each kind applies to every session, `admc -t` overrides the instruct preset for one run, and nothing else overrides them. The instruct and reasoning presets describe the model loaded on the server, not the conversation: a per-session link would go stale whenever the server swaps models, and the server-template-match suggestion would have to choose between switching the global default and every session's link. Accepting that suggestion therefore changes the global default. Sampling presets keep their per-session link, since they shape one conversation. The vestigial `sessions.template` column, an instruct preset name that nothing read for prompts, is dropped.

A built-in is identified by its fixed UUID alone, with no built-in column. Built-ins are ordinary rows: they can be edited, renamed, and (other than each kind's default) deleted. A row with a built-in UUID whose name or content differs from the bundled copy can be restored, and missing built-ins can be re-inserted at their UUIDs. Either is refused when another row already holds the built-in's name. This replaces 3.x's "regenerate built-ins" and covers every kind. Raw (instruct) and Off (reasoning) are locked: not editable, renamable or deletable, because their whole meaning is that they are empty.

The instruct `wrap`, context `example_separator` and `chat_start`, and reasoning `separator` fields are dropped from storage, the editors and export. They were stored and editable since 3.x but never reached a Turn prompt.

## Consequences

- No chip in the composer switches these presets; they are chosen in Settings and edited in Library.
- Importing a SillyTavern preset that sets the dropped fields loses them silently, like any other unknown key. Wiring them in later is a new feature with its own migration.
- Restoring needs the bundled copies in the binary, so `BUILTIN_*` stays as the seed and restore source.

Per-session links were rejected because of the model-swap staleness above. A read-only built-in with "duplicate to edit" was rejected because it leaves a renamed copy where the user expects the familiar name, and the restore action gives the same safety.
