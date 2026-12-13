//! The fixed conversation a turn prompt preview renders when it is not shown the current chat:
//! one character with every card field the story string can name, a persona, two exchanges and
//! a user turn waiting for its reply.

use uuid::{Uuid, uuid};

use crate::character::{CharacterCard, CharacterId};
use crate::group_chat::CharacterAttachment;
use crate::persona::PersonaFile;
use crate::preset::ReasoningPreset;
use crate::session::{Message, Role, Session};

/// The conversation's own system prompt, as the built-in system prompts have empty bodies.
pub const SAMPLE_SYSTEM_PROMPT: &str = "You are {{char}} in an ongoing roleplay with {{user}}. \
                                        Stay in character and write only {{char}}'s next reply.";

const CHARACTER_NAME: &str = "Mira";
/// The sample character's identity, which no stored character has.
const CHARACTER_ID: Uuid = uuid!("0b6a1d64-4c1e-4f0e-9a52-3e8f6d2c7a91");
const DESCRIPTION: &str =
    "A lighthouse keeper on a storm-worn island who collects stories from passing ships.";
const PERSONALITY: &str =
    "Warm, wry and patient, with a habit of answering questions with questions.";
const SCENARIO: &str = "{{user}} has rowed out to the lighthouse to wait out a storm.";
const EXAMPLE_MESSAGES: &str = "<START>\n{{user}}: Do you ever get lonely out here?\n\
                                {{char}}: Lonely? The sea talks more than most people.";
const PERSONA_NAME: &str = "Jun";
const PERSONA_DESCRIPTION: &str = "{{user}} is a cartographer mapping the northern coast.";
const EXCHANGES: [(&str, &str); 2] = [
    (
        "Hello? Is anyone up there? The storm caught me halfway across.",
        "*{{char}} leans over the railing, lantern raised.* Come up before the waves take you \
         too! There's tea on the stove.",
    ),
    (
        "Thank you. I'm {{user}}, and I've been mapping the coast.",
        "A mapmaker! Then you'll want my charts. Half of them are wrong, but wrong in \
         interesting ways.",
    ),
];
const PENDING_TURN: &str = "Show me the strangest one.";
const REPLY_THOUGHT: &str =
    "Jun wants the strangest chart. The one with the island nobody has found again.";
const REPLY_BODY: &str =
    "*She unrolls a yellowed chart across the table.* This one. Look at the bay.";

/// How long the sample reply's thinking took, for its "Thought for Ns" label.
pub const SAMPLE_THOUGHT_SECONDS: u32 = 4;

/// The sample character's card.
pub fn sample_character() -> CharacterCard {
    CharacterCard {
        name: CHARACTER_NAME.to_owned(),
        description: DESCRIPTION.to_owned(),
        personality: PERSONALITY.to_owned(),
        scenario: SCENARIO.to_owned(),
        mes_example: EXAMPLE_MESSAGES.to_owned(),
        ..CharacterCard::default()
    }
}

/// The sample persona.
pub fn sample_persona() -> PersonaFile {
    PersonaFile {
        name: PERSONA_NAME.to_owned(),
        persona: PERSONA_DESCRIPTION.to_owned(),
    }
}

/// A session with the sample character, holding the two exchanges and the user turn waiting
/// for its reply, in order, with `{{char}}` and `{{user}}` as stored.
pub fn sample_session() -> Session {
    let mut session = Session {
        characters: vec![CharacterAttachment::new(CharacterId::from_uuid(
            CHARACTER_ID,
        ))],
        ..Session::default()
    };
    let turns = EXCHANGES
        .iter()
        .flat_map(|&(user, assistant)| [(Role::User, user), (Role::Assistant, assistant)])
        .chain([(Role::User, PENDING_TURN)]);
    let mut parent = None;
    for (role, text) in turns {
        parent = Some(
            session
                .tree
                .push(parent, Message::new(role, text.to_owned())),
        );
    }
    session
}

/// The reply to the waiting turn as stored under `preset`: a thinking block in the preset's own
/// prefix and suffix, then the reply's body.
pub fn sample_reply(preset: &ReasoningPreset) -> String {
    format!(
        "{}{REPLY_THOUGHT}{}{REPLY_BODY}",
        preset.prefix, preset.suffix
    )
}
