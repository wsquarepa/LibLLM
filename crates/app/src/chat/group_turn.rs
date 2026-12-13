//! One group turn: the turn prompt of the cast member who speaks, rendered through the single
//! render path with per-speaker inputs, and the reply it stores (ADR-0019).

use adamantine_core::character::{CharacterCard, CharacterId};
use adamantine_core::context::ContextManager;
use adamantine_core::group_chat::ActionValueSnapshot;
use adamantine_core::regex_rules::RegexRule;
use adamantine_core::session::{Message, Role, Session};
use adamantine_core::system_block::{GroupCast, SystemBlockInputs};
use adamantine_core::text::folded_name;
use adamantine_storage::DbError;
use adamantine_storage::db::Database;
use uuid::Uuid;

use crate::prompt::{TurnPresets, TurnPrompt};

/// What a group turn's prompt is rendered with besides the session and its speaker.
pub(crate) struct GroupTurnSettings<'a> {
    pub context: &'a ContextManager,
    /// The global World books, which apply ahead of the session's own.
    pub global_worldbooks: &'a [Uuid],
    /// The stored regex rules.
    pub regex: &'a [RegexRule],
    pub presets: TurnPresets<'a>,
    /// The body of the system prompt the session links.
    pub linked_prompt: &'a str,
    /// Replaces the system slot for one run, winning over the speaker's card.
    pub run_override: Option<&'a str>,
    /// The `[group_chat] nudge_prompt` template; blank sends no nudge.
    pub nudge: &'a str,
}

/// The member of `session`'s cast whose stored name is `name`, compared in any case, or `None`
/// when no member has it. Errors when a member's name cannot be read.
pub(crate) fn cast_member(
    session: &Session,
    db: &Database,
    name: &str,
) -> Result<Option<CharacterId>, DbError> {
    let wanted = folded_name(name);
    for member in &session.characters {
        if folded_name(&db.load_character_name(&member.id)?) == wanted {
            return Ok(Some(member.id.clone()));
        }
    }
    Ok(None)
}

/// The prompt of `speaker`'s turn in the group `session`, whose branch ends where the reply goes:
/// the single turn prompt (see [`TurnPrompt::load`]) rendered with the whole cast in the story
/// string and `speaker` as the character, ending with the nudge and `speaker`'s name. `speaker`
/// is expected to be a member of the cast; one that is not is described as the speaker and not
/// as a member. Errors when a card, persona or World book the prompt names cannot be read.
pub(crate) fn load_group_turn(
    session: &Session,
    db: &Database,
    speaker: &CharacterId,
    settings: &GroupTurnSettings<'_>,
) -> Result<TurnPrompt, DbError> {
    let members = session
        .characters
        .iter()
        .map(|member| db.load_character(&member.id))
        .collect::<Result<Vec<CharacterCard>, _>>()?;
    let outsider;
    let card = match session
        .characters
        .iter()
        .zip(&members)
        .find(|(member, _)| member.id == *speaker)
    {
        Some((_, card)) => card,
        None => {
            outsider = db.load_character(speaker)?;
            &outsider
        }
    };
    let prompt = TurnPrompt::load(
        session,
        Some(db),
        settings.context,
        settings.global_worldbooks,
        settings.regex,
        &settings.presets,
        &SystemBlockInputs {
            linked_prompt: settings.linked_prompt,
            card: Some(card),
            group: Some(GroupCast {
                members: &members,
                scenario: session.scenario.as_deref(),
            }),
            persona: None,
            run_override: settings.run_override,
        },
    )?;
    Ok(prompt.with_nudge(settings.nudge))
}

/// The reply `body` as a group reply by `speaker` is stored: the body alone, without the name the
/// prompt opened it with, recording `speaker` and `snapshot`, the action values of the cast as
/// they stood before the turn, when there is one.
pub(crate) fn group_reply(
    speaker: &CharacterId,
    snapshot: Option<&ActionValueSnapshot>,
    body: String,
) -> Message {
    Message {
        speaker: Some(speaker.clone()),
        pre_turn_action_points: snapshot.map(ActionValueSnapshot::encode),
        ..Message::new(Role::Assistant, body)
    }
}

#[cfg(test)]
mod tests {
    use adamantine_core::author_note::AuthorNote;
    use adamantine_core::character::{CharacterCard, CharacterId};
    use adamantine_core::config::{CliOverrides, Config, GroupChatConfig};
    use adamantine_core::group_chat::{ActionValueSnapshot, CharacterAttachment};
    use adamantine_core::persona::PersonaFile;
    use adamantine_core::session::{Message, Role, SaveMode, Session};
    use adamantine_core::worldinfo::{Entry, WorldBook};
    use adamantine_storage::db::Database;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::chat::next_prompt;
    use crate::chat::one_shot::{OneShotError, OneShotRequest, send_one_shot};
    use crate::chat::tests::{api_url, context_at, sse_body};
    use crate::presets::PresetLibrary;
    use crate::settings::{ConnectionFlags, Environment, resolve_connection};

    const SESSION: &str = "group";

    async fn replying(tokens: &[&str]) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse_body(tokens)))
            .mount(&server)
            .await;
        server
    }

    /// The prompt and stop sequences of the one completion request `server` received.
    async fn request_sent(server: &MockServer) -> (String, Vec<String>) {
        let requests: Vec<_> = server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|request| request.url.path() == "/v1/completions")
            .collect();
        assert_eq!(requests.len(), 1, "one completion request");
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        let stops = body["stop"]
            .as_array()
            .unwrap()
            .iter()
            .map(|stop| stop.as_str().unwrap().to_owned())
            .collect();
        (body["prompt"].as_str().unwrap().to_owned(), stops)
    }

    struct Group {
        _dir: tempfile::TempDir,
        db: Database,
        alice: CharacterId,
        bob: CharacterId,
    }

    /// A stored group of Alice and Bob, talking to the persona Trav in a tavern, whose branch is
    /// a user message naming `{{char}}` and Bob's reply to it.
    fn group() -> Group {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&dir.path().join("data.db"), None).unwrap();
        let alice = db
            .insert_character(&CharacterCard {
                name: "Alice".to_owned(),
                description: "A wandering bard.".to_owned(),
                personality: "Cheerful.".to_owned(),
                system_prompt: "ALICE-SYSTEM for {{char}}.".to_owned(),
                post_history_instructions: "Stay as {{char}}.".to_owned(),
                author_note: Some(AuthorNote {
                    text: "ALICE-NOTE".to_owned(),
                    depth: 1,
                    at_top: false,
                }),
                ..CharacterCard::default()
            })
            .unwrap();
        let bob = db
            .insert_character(&CharacterCard {
                name: "Bob".to_owned(),
                description: "A grumpy dwarf.".to_owned(),
                system_prompt: "BOB-SYSTEM".to_owned(),
                post_history_instructions: "BOB-AFTER".to_owned(),
                author_note: Some(AuthorNote {
                    text: "BOB-NOTE".to_owned(),
                    depth: 1,
                    at_top: false,
                }),
                ..CharacterCard::default()
            })
            .unwrap();
        let trav = db
            .insert_persona(&PersonaFile {
                name: "Trav".to_owned(),
                persona: "A traveler.".to_owned(),
            })
            .unwrap();
        let member = |id: &CharacterId, action_value| CharacterAttachment {
            action_points: action_value,
            ..CharacterAttachment::new(id.clone())
        };
        let mut session = Session {
            characters: vec![member(&alice, 0.25), member(&bob, 0.75)],
            persona: Some(trav),
            scenario: Some("A tavern.".to_owned()),
            ..Session::default()
        };
        let asked = session.tree.push(
            None,
            Message::new(Role::User, "Hello, {{char}}.".to_owned()),
        );
        session.tree.push(
            Some(asked),
            Message {
                speaker: Some(bob.clone()),
                ..Message::new(Role::Assistant, "Grr.".to_owned())
            },
        );
        db.insert_session(SESSION, &session).unwrap();
        Group {
            _dir: dir,
            db,
            alice,
            bob,
        }
    }

    /// Sends `text` in the stored session `continued` as `speaker`, to `server`, with `config`'s
    /// group settings, and returns what was written to stdout.
    async fn force(
        db: &mut Database,
        server: &MockServer,
        group_chat: GroupChatConfig,
        continued: &str,
        speaker: &str,
    ) -> Result<String, OneShotError> {
        let working_dir = tempfile::tempdir().unwrap();
        let config = Config {
            api_url: Some(api_url(server)),
            group_chat,
            ..Config::default()
        };
        let request = OneShotRequest {
            text: "And you, {{char}}?".to_owned(),
            stdin: None,
            working_dir: working_dir.path(),
            config: &config,
            connection: &resolve_connection(
                &config,
                &Environment::default(),
                &ConnectionFlags::default(),
            ),
            overrides: CliOverrides::default(),
            presets: &PresetLibrary::builtin(),
            sessionless_sampling: None,
            sessionless_rules: Vec::new(),
            continue_session: Some(continued),
            speaker: Some(speaker),
            save_mode: SaveMode::Database {
                id: continued.to_owned(),
            },
            database_key: None,
        };
        let mut stdout = Vec::new();
        send_one_shot(request, Some(db), &mut stdout, &mut Vec::new()).await?;
        Ok(String::from_utf8(stdout).unwrap())
    }

    #[test]
    fn the_next_prompt_of_a_group_is_the_turn_prompt_of_its_likely_speaker() {
        let Group { _dir, db, .. } = group();
        let ctx = context_at(db.path(), "http://127.0.0.1:9/v1");

        let next = next_prompt(&ctx, SESSION, "And you, {{char}}?", None).unwrap();

        let prompt = next.prompt.render(0).text;
        position(&prompt, "[Description for Bob]\nA grumpy dwarf.");
        position(&prompt, "And you, Alice?");
        assert!(prompt.ends_with("Alice: "), "{prompt}");
    }

    fn position(prompt: &str, needle: &str) -> usize {
        prompt
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} is sent:\n{prompt}"))
    }

    #[tokio::test]
    async fn a_forced_turn_sends_the_speakers_prompt_and_ends_it_with_their_name() {
        let Group { _dir, mut db, .. } = group();
        let server = replying(&["Hi ", "there."]).await;

        force(
            &mut db,
            &server,
            GroupChatConfig::default(),
            SESSION,
            "alice",
        )
        .await
        .unwrap();

        let (prompt, _) = request_sent(&server).await;
        position(&prompt, "[Description for Alice]\nA wandering bard.");
        position(&prompt, "[Description for Bob]\nA grumpy dwarf.");
        position(&prompt, "ALICE-SYSTEM for Alice.");
        position(&prompt, "Hello, Alice.");
        position(&prompt, "ALICE-NOTE");
        for absent in ["BOB-SYSTEM", "BOB-AFTER", "BOB-NOTE", "{{char}}"] {
            assert!(
                !prompt.contains(absent),
                "{absent:?} is not sent:\n{prompt}"
            );
        }
        let order = [
            position(&prompt, "Bob: Grr."),
            position(&prompt, "And you, Alice?"),
            position(&prompt, "Stay as Alice."),
            position(&prompt, "[Write the next reply only as Alice.]"),
        ];
        assert!(order.is_sorted(), "{order:?} in:\n{prompt}");
        assert!(prompt.ends_with("Alice: "), "{prompt}");
    }

    #[tokio::test]
    async fn world_book_keys_match_char_as_the_speaker() {
        let Group { _dir, mut db, .. } = group();
        let lore = |key: &str| Entry {
            keys: vec![key.to_owned()],
            content: format!("{key}-LORE"),
            ..Entry::blank()
        };
        let book = db
            .insert_worldbook(&WorldBook {
                name: "Names".to_owned(),
                entries: vec![lore("Alice"), lore("Bob")],
            })
            .unwrap();
        let mut session = db.load_session(SESSION).unwrap();
        session.worldbooks = vec![book];
        db.save_session(SESSION, &session).unwrap();
        let server = replying(&["Hi."]).await;

        force(
            &mut db,
            &server,
            GroupChatConfig::default(),
            SESSION,
            "alice",
        )
        .await
        .unwrap();

        let (prompt, _) = request_sent(&server).await;
        position(&prompt, "Alice-LORE");
        assert!(!prompt.contains("Bob-LORE"), "{prompt}");
    }

    #[tokio::test]
    async fn every_other_member_and_the_persona_stop_the_reply() {
        let Group { _dir, mut db, .. } = group();
        let server = replying(&["Hi."]).await;

        force(
            &mut db,
            &server,
            GroupChatConfig::default(),
            SESSION,
            "Alice",
        )
        .await
        .unwrap();

        let (_, stops) = request_sent(&server).await;
        for stop in ["\nBob:", "\n[Bob]:", "\nTrav:", "\n[Trav]:"] {
            assert!(
                stops.iter().any(|sent| sent == stop),
                "{stop:?} in {stops:?}"
            );
        }
        assert!(
            !stops.iter().any(|sent| sent.contains("Alice")),
            "{stops:?}"
        );
    }

    #[tokio::test]
    async fn an_empty_or_whitespace_nudge_sends_none() {
        for blank in ["", " \n\t "] {
            let Group { _dir, mut db, .. } = group();
            let server = replying(&["Hi."]).await;
            let silent = GroupChatConfig {
                nudge_prompt: blank.to_owned(),
                ..GroupChatConfig::default()
            };

            force(&mut db, &server, silent, SESSION, "alice")
                .await
                .unwrap();

            let (prompt, _) = request_sent(&server).await;
            assert!(
                !prompt.contains("[Write the next reply"),
                "{blank:?}: {prompt}"
            );
            assert!(prompt.ends_with("Alice: "), "{blank:?}: {prompt}");
        }
    }

    #[tokio::test]
    async fn a_forced_reply_stores_its_body_speaker_and_unchanged_snapshot() {
        let Group {
            _dir,
            mut db,
            alice,
            bob,
        } = group();
        let server = replying(&["Hi ", "there."]).await;

        let printed = force(
            &mut db,
            &server,
            GroupChatConfig::default(),
            SESSION,
            "alice",
        )
        .await
        .unwrap();

        assert_eq!(printed, "Alice: Hi there.\n");
        let session = db.load_session(SESSION).unwrap();
        let path = session.tree.branch_path();
        assert_eq!(path[path.len() - 2].content, "And you, {{char}}?");
        let reply = path[path.len() - 1];
        assert_eq!(
            (reply.role, reply.content.as_str(), reply.speaker.as_ref()),
            (Role::Assistant, "Hi there.", Some(&alice))
        );
        let snapshot =
            ActionValueSnapshot::decode(reply.pre_turn_action_points.as_deref().unwrap()).unwrap();
        assert_eq!(
            [snapshot.get(&alice), snapshot.get(&bob)],
            [Some(0.25), Some(0.75)]
        );
        let action_values: Vec<(CharacterId, f32)> = session
            .characters
            .iter()
            .map(|member| (member.id.clone(), member.action_points))
            .collect();
        assert_eq!(action_values, [(alice, 0.25), (bob, 0.75)]);
    }

    #[tokio::test]
    async fn a_speaker_outside_the_cast_or_a_solo_chat_is_refused_before_anything_is_sent() {
        let Group { _dir, mut db, .. } = group();
        db.insert_character(&CharacterCard {
            name: "Carol".to_owned(),
            ..CharacterCard::default()
        })
        .unwrap();
        let alone = db.insert_session_as("solo", &Session::default(), "solo");
        alone.unwrap();
        let server = replying(&["Hi."]).await;

        let outsider = force(
            &mut db,
            &server,
            GroupChatConfig::default(),
            SESSION,
            "Carol",
        )
        .await;
        let solo = force(
            &mut db,
            &server,
            GroupChatConfig::default(),
            "solo",
            "Alice",
        )
        .await;

        assert!(
            matches!(&outsider, Err(OneShotError::SpeakerNotInCast { name, .. }) if name == "Carol"),
            "{outsider:?}"
        );
        assert!(
            matches!(&solo, Err(OneShotError::SpeakerOutsideGroup { .. })),
            "{solo:?}"
        );
        assert!(server.received_requests().await.unwrap().is_empty());
        let stored = db.load_session(SESSION).unwrap();
        assert_eq!(stored.tree.node_count(), 2);
    }
}
