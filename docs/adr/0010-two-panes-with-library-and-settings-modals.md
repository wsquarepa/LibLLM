# Two panes, with Library and Settings modals

Amends the v4-core window layout.

The desktop window has two panes, sidebar and chat. Everything that is not "this session right now" is a modal: **Library** holds authored objects (characters, personas, world books, system prompts, sampling, instruct, context and reasoning presets, regex rules, macros, themes), and **Settings** holds only configuration values. A Settings row that picks an object links into the Library at that object instead of editing it. The composer footer has three per-session controls, in order: World books, Sampling preset and Prompt. The Prompt menu includes the author's note. The docked banner anchors the replacement picker for a deleted character. Editors open in place inside their modal with a breadcrumb and Back; only the unsaved-changes guard and confirmations stack, so at most two layers exist, with one exception. For an object that the new-chat wizard asks for, the Library opens over the wizard and returns to it, so a question over that Library is a third layer. Any other modal opened while one is open takes its place, except while the database is being restored or replaced or the passkey is being changed: then nothing on screen is dismissed and the new modal does not open.

The v4-core inspector is removed: at a 200 px minimum it could not host long-text editors, and splitting each object between an inspector form and a full editor gave two places to look. A full-window "Manage" view that replaced the panes, like the as-built settings view, was rejected by the owner in favour of modals drawn in the Figma design of record (`.scratch/v4-ui-design/spec.md`). The command palette is also removed: Ctrl/Cmd+K opens a command drawer docked to the composer, built from the same command list, so one command surface exists instead of two.

The rule that decides placement for any new surface: an authored object goes to the Library, a configuration value goes to Settings, a choice that applies to the open session goes into a composer chip.

A group keeps its cast, talkativeness, speaker mode and scenario from creation because its history was written under those settings.
