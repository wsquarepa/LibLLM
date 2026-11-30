# World book entries inject by depth, and attach per session or globally

A World book entry reaches the turn prompt only one way: when it activates, it is injected as a system message at its depth, counted back from the end of the sent message list, exactly as in 3.x. Entries have no position field. The Context preset's `wiBefore` and `wiAfter` variables exist for SillyTavern compatibility and render empty. Adding SillyTavern-style positions (before or after the character, at the author's note) would mean a second placement path that every prompt-assembly change has to honour, and nothing in 3.x data uses one. An entry's optional Title names it in the app and never reaches the model.

Entries are not substituted by the injection step. The turn prompt's single `{{char}}`/`{{user}}` pass (ADR-0022) fills them along with every other message, so an entry always uses the names the rest of the prompt uses. In a session with no character card they stay raw, and such a session still gets its entries. The 3.x rule that a character-less session gets none existed only because the injector had no name to fill.

A book is attached in two independent ways: per session (the `session_worldbooks` link, set from the World books chip) and globally (its UUID in `config.toml` `worldbooks`, set by a switch in the book's Library detail panel). The books that apply to a turn are the global ones followed by the session's own, each once. A session's own link to a global book is kept and matters again if the book stops being global. The 3.x off → session → global cycle, which moved a book between the two lists, was rejected: it made one control edit both a session and the configuration, and it dropped the session link silently.

What a turn activated is reported from the prompt actually sent, after context fitting, and is kept in memory per open session. It is not persisted, so it describes the last request rather than any stored message.

## Consequences

- Deleting a book removes it everywhere: the foreign key cascades its session links, and the delete also removes its UUID from the config. A global UUID with no row (a hand-edited config, or a config write that failed after the delete) is skipped with a warning; it never fails a turn.
- Prompt rendering returns the activations along with the prompt text, so the chip and the request cannot disagree.
- Per-message activation history would need a schema change and a new ADR.
