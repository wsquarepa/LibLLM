# Five feedback channels

The desktop app tells the user about outcomes and conditions through exactly five channels, each with one job:

1. **Inline**, at the field or form the user acted in: validation, refused saves, compile errors.
2. **Docked banner** above the composer, with actions: conditions about the open session, such as a server template that differs from the preset.
3. **The condition's own control**, for app-level conditions that have one: the update button in the sidebar footer and its popover.
4. **Toast**, stacked top right: the outcome of an action that finished away from where the user is looking. Failure toasts stay until dismissed or until their action has opened its view, and carry Details; so do warnings, such as a result that could only be reached in part; a success hides by itself, later when it has an action. An action does not close a toast whose text is still needed after it: the text says what to do there, Details holds the only copy of the user's own words, or nothing tells whether the action worked. App-level conditions with no control of their own (remembered-device notices, regex rules skipped at startup) are sticky toasts whose action opens the place to fix them.
5. **Progress**, inline in the row or view that started the work, with Cancel only where cancelling leaves no partial state.

An error that can lose data or needs a decision is never toast-only.

The v4-core notice bar is removed. It sat above the whole window and mixed session-scoped and app-scoped conditions, so it became the place every new message went, which is how the TUI statusbar degraded before ADR-0001 fenced it. A new kind of message picks one of these five channels by the rules above; adding a sixth needs a new ADR.
