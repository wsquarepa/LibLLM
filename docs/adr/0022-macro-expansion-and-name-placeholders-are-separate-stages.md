# Macro expansion and name placeholders are separate stages

Two kinds of `{{...}}` text exist, and they run at different times.

**Macro expansion** runs once, when the user sends `/macro <name> <args>` from the composer. It fills the positional placeholders (`{{}}`, `{{N}}`, ranges and tails) from the arguments, and its result is stored as an ordinary user message. **Name placeholders**, `{{char}}` and `{{user}}`, are substituted on stored text every time it is displayed, built into a turn prompt or exported, and the substituted text is never stored.

The two stages meet at one point: macro expansion passes `{{char}}`, `{{user}}`, `{{ char }}` and `{{ user }}` through as literal text, so a template can use them without escaping. Name substitution then fills `{{char}}` and `{{user}}` like typed text, and matches only those unspaced forms, so `{{ char }}` and `{{ user }}` reach the message as written. Any other non-numeric `{{...}}` in a template is an error, which catches typos. `\{{` still writes a literal `{{`, so 3.x templates written with `\{{char}}` keep working. One unified engine was rejected because the stages have different lifetimes: one result is stored, the other must follow later renames of the character or persona.

Name placeholders are substituted only in sessions with a character card. In a session without one they stay raw everywhere, exports included, so what is exported matches what the chat shows. A user in a plain assistant chat may be writing about templates literally. This reverses 3.x exports, which substituted "Assistant" and "User" in card-less sessions; ADR-0020 applies the same rule from the exports side.
