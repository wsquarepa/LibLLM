# Group turns run in the app crate, and replies store the body only

A group chat's turn chain (choosing each speaker, building that speaker's turn prompt, streaming the reply, ending the chain) lives in the application crate, in the one runner that answers every request of the desktop app, where the reply of a one-character chat is a chain of one, so the desktop app and `admc -m` run the same engine. The core crate keeps the pure speaker-choice functions; its separate group prompt builder is folded into the single live render path, so a group reply is a solo turn with per-speaker inputs rather than a second prompt pipeline.

A stored group reply holds only its body. Who spoke is the message's speaker column, a card UUID. The history renderer adds the "Name: " prefix from that column when it builds a prompt, and the reply is prefilled with the same prefix, so the model sees exactly what 3.x showed it. 3.x stored the prefix inside the text and stripped it for display. That made every consumer of message text (edit, copy, display regex rules, markdown, search, export) handle a prefix that is really metadata, and 4.x shipped without the strip. A one-time migration removes a leading "Name: " from stored group replies whose speaker's card name matches, running after the card UUID migration it depends on.

Round-robin order is derived, not stored: the next speaker follows the most recent assistant speaker on the branch path, in cast order. That keeps it correct across retry, branch switches and forks without a new column, and replaces the 3.x behaviour where the first member answered every message.

## Consequences

- Text-handling code never needs to know whether a message belongs to a group.
- A reply's speaker cannot be changed by editing its text; retry keeps the speaker and `@Name` asks someone else.
- A group's cast can change after creation without relabelling its history, so it is exempt from the lock that fixes a one-character chat's character at creation. The persona stays locked in both.
- Replies with no recorded speaker keep any prefix they were stored with. A deleted character keeps its name (ADR-0018), so its replies are stripped like any other.
