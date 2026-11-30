# A search jump moves the stored branch path

Choosing a message search hit opens its session and makes the matched message part of the branch path. The head becomes the leaf reached by following preferred children down from that message, and the head and the branch choices along the path are stored at once. Branch switching with ‹ N/M › already works this way, so the session resumes from the branch the user last looked at, and sending next continues it.

We rejected showing the matched branch without storing it. The chat view has only one branch path, so this would need a separate "viewing another branch" mode. That mode would also have to decide what a send or retry continues from, and the app would hold a branch that disagrees with what is stored. The cost of the chosen rule: a jump can change which branch a session resumes from. The user moves back with ‹ › on the branched message.
