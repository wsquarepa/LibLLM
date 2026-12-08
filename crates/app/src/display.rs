//! What the chat shows for a stored message: the display-scope regex rules, the character and
//! persona names, and the model's thinking split from its reply. Nothing here changes what is
//! stored or what the prompt is built from.
//!
//! The order is the one the 3.x chat used: rules run on the whole text, thinking markers
//! included, then the names are filled in, then an assistant message's thinking is split off.
//! A reply that is still streaming is first rewritten by the prompt receive rules, as storing it
//! will rewrite it, then goes through the same steps, so it reads the way it will once it is
//! stored. A file snapshot is never touched by a rule.

use adamantine_core::config::Config;
use adamantine_core::preset::ReasoningPreset;
use adamantine_core::regex_rules::{self, CompiledRule, RegexRule, Scope};
use adamantine_core::session::{Role, Session};
use adamantine_core::thought::split_first_think_block;

use crate::chat::ChatContext;
use crate::message_header::MessageAuthors;
use crate::presets::PresetLibrary;
use crate::prompt::RoleNames;

/// A private-use character that [`DisplaySettings::reasoning_holds`] puts at a stored offset to
/// see where the display pipeline moves it.
const MATCH_MARK: char = '\u{E000}';

/// The rules and the reasoning preset the chat shows messages with.
pub struct DisplaySettings {
    rules: Vec<CompiledRule>,
    reasoning: Option<ReasoningPreset>,
}

impl DisplaySettings {
    pub fn new(rules: &[RegexRule], reasoning: Option<ReasoningPreset>) -> Self {
        Self {
            rules: crate::regex_rules::compile(rules),
            reasoning,
        }
    }

    /// Takes the stored `rules` and the reasoning preset of `presets` that `config` chooses.
    pub fn from_config(config: &Config, presets: &PresetLibrary, rules: &[RegexRule]) -> Self {
        Self::new(rules, Some(presets.reasoning(config).preset.clone()))
    }

    /// Takes the rules and the reasoning preset of a turn's context, which are the ones its
    /// prompt is built with.
    pub fn of_turn(context: &ChatContext) -> Self {
        Self::new(&context.regex, context.reasoning_preset.clone())
    }

    /// A stored message of `role` with text `raw` as the chat shows it. `names` fills
    /// `{{char}}` and `{{user}}` when the session has a character.
    ///
    /// A thinking block that never closed (a reply stopped mid-thought) is shown as the reply,
    /// as 3.x showed it, so it is not hidden behind a toggle.
    pub fn shown(&self, role: Role, raw: &str, names: Option<&RoleNames>) -> ShownMessage {
        ShownMessage {
            matched_display_rules: self.matched_display_rules(role, raw),
            ..self.render(role, raw, names)
        }
    }

    /// Whether byte `offset` of the stored text `raw` of a `role` message lands inside the
    /// reasoning that [`shown`](Self::shown) splits off it, with `names` filling the names as
    /// they fill them there. A private-use mark is put at `offset` and the text goes through the
    /// same rules, name filling and split; the answer is whether the mark ends up in the
    /// reasoning. An offset that is no character boundary of `raw` is not inside.
    ///
    /// Ceiling: the mark splits the text at `offset`, so a rule pattern or a `{{char}}` macro
    /// that spans that point no longer matches there, a rule that drops the mark answers "not
    /// inside", and a stored text that already holds the character can answer for its own copy.
    /// Upgrade path: carry the offset through each rule's replacements.
    pub fn reasoning_holds(
        &self,
        role: Role,
        raw: &str,
        offset: usize,
        names: Option<&RoleNames>,
    ) -> bool {
        let Some((before, after)) = raw.split_at_checked(offset) else {
            return false;
        };
        let marked = format!("{before}{MATCH_MARK}{after}");
        self.render(role, &marked, names)
            .reasoning
            .is_some_and(|reasoning| reasoning.contains(MATCH_MARK))
    }

    fn matched_display_rules(&self, role: Role, raw: &str) -> Vec<String> {
        regex_rules::applicable_rules(&self.rules, Scope::Display, role, raw)
            .filter(|compiled| compiled.re.is_match(raw))
            .map(|compiled| compiled.rule.name.clone())
            .collect()
    }

    fn render(&self, role: Role, raw: &str, names: Option<&RoleNames>) -> ShownMessage {
        let ruled = regex_rules::apply(&self.rules, Scope::Display, role, raw);
        let named = match names {
            Some(names) => names.fill(&ruled),
            None => ruled.into_owned(),
        };
        let (reasoning, text) = match role {
            Role::Assistant => split_reasoning(named, self.reasoning.as_ref()),
            Role::User | Role::System | Role::Summary => (None, named),
        };
        ShownMessage {
            reasoning,
            text,
            matched_display_rules: Vec::new(),
        }
    }

    /// An assistant reply that is still arriving, as it will be shown once stored. `reasoning`
    /// and `reply` are the two streams a generation reports; they are put back together the way
    /// the reply is stored, with the thinking markers around the thinking, rewritten by the
    /// prompt receive rules as storing it will rewrite it, and shown like any stored message. The
    /// thinking is taken as closed at the end of what has arrived, so a rule that spans the
    /// markers already applies while the model is still thinking.
    pub fn shown_draft(
        &self,
        names: Option<&RoleNames>,
        reasoning: &str,
        reply: &str,
    ) -> ShownMessage {
        let tagged = self
            .reasoning
            .as_ref()
            .filter(|_| !reasoning.is_empty())
            .map(|preset| {
                format!(
                    "{}{reasoning}{}{reply}",
                    preset.prefix.trim(),
                    preset.suffix.trim()
                )
            });
        let received = regex_rules::apply(
            &self.rules,
            Scope::PromptRecv,
            Role::Assistant,
            tagged.as_deref().unwrap_or(reply),
        );
        self.render(Role::Assistant, &received, names)
    }
}

/// A message as the chat shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownMessage {
    /// The model's thinking, when the reply opens with a thinking block that has closed.
    pub reasoning: Option<String>,
    /// The message itself, without the thinking.
    pub text: String,
    /// Names of display rules matching the stored text, before replacements, in rule list order.
    /// Empty for a streaming reply.
    pub matched_display_rules: Vec<String>,
}

/// The session's visible branch as the chat shows it, in order, each message's macros filled
/// with the names `authors` gives it (see [`MessageAuthors::role_names`]).
pub fn shown_branch(
    session: &Session,
    authors: &MessageAuthors,
    display: &DisplaySettings,
) -> Vec<ShownMessage> {
    session
        .tree
        .branch_path()
        .into_iter()
        .map(|message| {
            let names = authors.role_names(message.role, message.speaker.as_ref());
            display.shown(message.role, &message.content, names.as_ref())
        })
        .collect()
}

fn split_reasoning(content: String, preset: Option<&ReasoningPreset>) -> (Option<String>, String) {
    let split = split_first_think_block(&content, preset);
    let Some(thought) = split.thought else {
        return (None, content);
    };
    if !split.closed {
        return (None, thought.trim_start().to_owned());
    }
    let thought = thought.trim();
    (
        (!thought.is_empty()).then(|| thought.to_owned()),
        split.after.trim_start().to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use adamantine_core::files::build_snapshot_body;
    use adamantine_core::group_chat::CharacterAttachment;
    use adamantine_core::regex_rules::{RegexRule, Scope, Target};
    use adamantine_core::session::{Message, Role, Session};

    use super::*;
    use crate::characters::tests::{database, import_card};
    use crate::prompt::RoleNames;

    fn deepseek() -> ReasoningPreset {
        ReasoningPreset {
            name: "DeepSeek".to_owned(),
            prefix: "<think>\n".to_owned(),
            suffix: "\n</think>".to_owned(),
        }
    }

    fn display_rule(pattern: &str, replacement: &str, target: Target) -> RegexRule {
        RegexRule {
            name: "test".to_owned(),
            pattern: pattern.to_owned(),
            replacement: replacement.to_owned(),
            scopes: BTreeSet::from([Scope::Display]),
            targets: BTreeSet::from([target]),
            enabled: true,
        }
    }

    fn session_with(role: Role, content: &str) -> Session {
        let mut session = Session::default();
        session
            .tree
            .push(None, Message::new(role, content.to_owned()));
        session
    }

    fn shown(session: &Session, display: &DisplaySettings) -> ShownMessage {
        shown_branch(session, &MessageAuthors::default(), display).remove(0)
    }

    /// The 3.x test `display_rule_does_not_mutate_stored_content`, run through the branch the chat
    /// shows: the rule's output is the string 3.x displayed.
    #[test]
    fn a_display_rule_gives_the_text_3x_displayed_and_leaves_the_stored_text() {
        let display = DisplaySettings::new(
            &[display_rule(
                r"(?s)<think>.*?</think>\s*",
                "",
                Target::Assistant,
            )],
            None,
        );
        let session = session_with(Role::Assistant, "<think>plan</think>\n\nhello");

        assert_eq!(shown(&session, &display).text, "hello");
        assert_eq!(
            session.tree.branch_path()[0].content,
            "<think>plan</think>\n\nhello"
        );
    }

    #[test]
    fn a_rule_only_touches_the_roles_it_targets() {
        let display = DisplaySettings::new(&[display_rule("a", "b", Target::Assistant)], None);

        assert_eq!(shown(&session_with(Role::User, "a"), &display).text, "a");
    }

    #[test]
    fn reports_display_rules_matching_the_stored_text_in_list_order() {
        let display = DisplaySettings::new(
            &[
                RegexRule {
                    name: "Zulu".to_owned(),
                    ..display_rule("colour", "color", Target::Assistant)
                },
                RegexRule {
                    name: "Disabled".to_owned(),
                    enabled: false,
                    ..display_rule("colour", "wrong", Target::Assistant)
                },
                display_rule("(", "wrong", Target::Assistant),
                display_rule("colour", "wrong", Target::User),
                receive_rule("colour", "wrong"),
                display_rule("color", "COLOR", Target::Assistant),
                RegexRule {
                    name: "Alpha".to_owned(),
                    ..display_rule("colour", "wrong", Target::Assistant)
                },
            ],
            None,
        );

        let message = shown(&session_with(Role::Assistant, "the colour"), &display);
        assert_eq!(message.text, "the COLOR");
        assert_eq!(message.matched_display_rules, ["Zulu", "Alpha"]);
    }

    /// 3.x ran display rules on the stored text and filled the names afterwards, so a rule sees
    /// `{{char}}` and not the character's name.
    #[test]
    fn display_rules_run_before_the_names_are_filled_in() {
        let names = RoleNames::new("Ada", "User");
        let shown = |display: &DisplaySettings| {
            display.shown(Role::Assistant, "{{char}} waves", Some(&names))
        };
        let rewriting = DisplaySettings::new(
            &[display_rule(r"\{\{char\}\}", "Someone", Target::Assistant)],
            None,
        );
        let plain = DisplaySettings::new(&[], None);

        assert_eq!(shown(&rewriting).text, "Someone waves");
        assert_eq!(shown(&plain).text, "Ada waves");
    }

    #[test]
    fn a_closed_thinking_block_is_split_from_the_reply() {
        let display = DisplaySettings::new(&[], Some(deepseek()));
        let session = session_with(Role::Assistant, "<think>\nplan it\n</think>\n\nthe answer");

        let message = shown(&session, &display);

        assert_eq!(message.reasoning.as_deref(), Some("plan it"));
        assert_eq!(message.text, "the answer");
    }

    #[test]
    fn a_thinking_block_that_never_closed_is_shown_as_the_reply() {
        let display = DisplaySettings::new(&[], Some(deepseek()));
        let session = session_with(Role::Assistant, "<think>\nstill going");

        let message = shown(&session, &display);

        assert_eq!(message.reasoning, None);
        assert_eq!(message.text, "still going");
    }

    #[test]
    fn nothing_is_split_without_a_preset_or_from_a_user_message() {
        let tagged = "<think>\nplan\n</think>answer";

        let without = shown(
            &session_with(Role::Assistant, tagged),
            &DisplaySettings::new(&[], None),
        );
        let user = shown(
            &session_with(Role::User, tagged),
            &DisplaySettings::new(&[], Some(deepseek())),
        );

        assert_eq!((without.reasoning, without.text.as_str()), (None, tagged));
        assert_eq!((user.reasoning, user.text.as_str()), (None, tagged));
    }

    #[test]
    fn display_rules_see_the_thinking_block_before_it_is_split() {
        let display = DisplaySettings::new(
            &[display_rule("plan", "idea", Target::Assistant)],
            Some(deepseek()),
        );
        let session = session_with(Role::Assistant, "<think>\nplan\n</think>done");

        assert_eq!(shown(&session, &display).reasoning.as_deref(), Some("idea"));
    }

    fn stored_view(display: &DisplaySettings, raw: &str) -> ShownMessage {
        display.shown(Role::Assistant, raw, None)
    }

    #[test]
    fn a_streaming_reply_is_shown_as_the_stored_reply_will_be() {
        let display = DisplaySettings::new(&[], Some(deepseek()));

        let streaming = display.shown_draft(None, "\nplan\n", "\n\nDone.");

        assert_eq!(
            streaming,
            stored_view(&display, "<think>\nplan\n</think>\n\nDone.")
        );
        assert_eq!(streaming.reasoning.as_deref(), Some("plan"));
        assert_eq!(streaming.text, "Done.");
    }

    /// 3.x ran the rules on the whole buffer, markers included, so a rule that spans the thinking
    /// block must hide it while streaming just as it does once the reply is stored.
    #[test]
    fn a_rule_spanning_the_thinking_block_applies_to_a_streaming_reply() {
        let display = DisplaySettings::new(
            &[display_rule(
                r"(?s)<think>.*?</think>\s*",
                "",
                Target::Assistant,
            )],
            Some(deepseek()),
        );

        let streaming = display.shown_draft(None, "\nplan\n", "\n\nDone.");

        let stored = stored_view(&display, "<think>\nplan\n</think>\n\nDone.");
        assert_eq!(streaming.reasoning, stored.reasoning);
        assert_eq!(streaming.text, stored.text);
        assert_eq!(streaming.reasoning, None);
        assert_eq!(streaming.text, "Done.");
        assert!(streaming.matched_display_rules.is_empty());
        assert_eq!(stored.matched_display_rules, ["test"]);
    }

    #[test]
    fn a_reply_still_thinking_shows_the_thinking_so_far_and_no_text() {
        let display = DisplaySettings::new(&[], Some(deepseek()));

        let streaming = display.shown_draft(None, "\nplan so far", "");

        assert_eq!(streaming.reasoning.as_deref(), Some("plan so far"));
        assert_eq!(streaming.text, "");
    }

    #[test]
    fn a_streaming_reply_without_thinking_is_just_the_text() {
        let display = DisplaySettings::new(&[], None);

        let streaming = display.shown_draft(None, "", "hello");

        assert_eq!(streaming.reasoning, None);
        assert_eq!(streaming.text, "hello");
    }

    fn receive_rule(pattern: &str, replacement: &str) -> RegexRule {
        RegexRule {
            scopes: BTreeSet::from([Scope::PromptRecv]),
            ..display_rule(pattern, replacement, Target::Assistant)
        }
    }

    /// The display rule comes first in the list, so only the draft operation, not the list
    /// order, can put the receive rule before it.
    #[test]
    fn a_streaming_reply_shows_the_receive_rules_and_then_the_display_rules() {
        let display = DisplaySettings::new(
            &[
                display_rule("color", "COLOR", Target::Assistant),
                receive_rule("colour", "color"),
            ],
            None,
        );

        assert_eq!(
            display.shown_draft(None, "", "the colour").text,
            "the COLOR"
        );
        assert_eq!(stored_view(&display, "the colour").text, "the colour");
    }

    #[test]
    fn a_file_snapshot_is_shown_untouched_by_display_rules() {
        let snapshot = build_snapshot_body("notes.txt", "the colour chart");
        let display =
            DisplaySettings::new(&[display_rule("colour", "color", Target::System)], None);

        let message = display.shown(Role::System, &snapshot, None);
        assert_eq!(message.text, snapshot);
        assert!(message.matched_display_rules.is_empty());
        assert_eq!(
            display.shown(Role::System, "the colour", None).text,
            "the color"
        );
    }

    #[test]
    fn a_streaming_reply_gets_the_names_filled_in_after_the_rules() {
        let display = DisplaySettings::new(&[display_rule("Hi", "Hello", Target::Assistant)], None);
        let names = RoleNames::new("Ada", "Charles");

        let streaming = display.shown_draft(Some(&names), "", "Hi {{user}}, I am {{char}}");

        assert_eq!(streaming.text, "Hello Charles, I am Ada");
    }

    #[test]
    fn in_a_group_each_reply_names_its_own_speaker_or_position_0_and_the_users_messages_keep_char()
    {
        let (_dir, db) = database();
        let ada = import_card(&db, "Ada", "", "");
        let bob = import_card(&db, "Bob", "", "");
        let charles = db
            .insert_persona(&adamantine_core::persona::PersonaFile {
                name: "Charles".to_owned(),
                persona: String::new(),
            })
            .unwrap();
        let mut session = Session {
            characters: vec![
                CharacterAttachment::new(ada.clone()),
                CharacterAttachment::new(bob.clone()),
            ],
            persona: Some(charles),
            ..Session::default()
        };
        let mut parent = None;
        for (role, speaker, text) in [
            (Role::User, None, "Hi {{char}}, I am {{user}}"),
            (Role::Assistant, Some(&ada), "I am {{char}}, {{user}}"),
            (Role::Assistant, Some(&bob), "I am {{char}}"),
            (Role::Assistant, None, "Who is {{char}}?"),
        ] {
            let message = Message {
                speaker: speaker.cloned(),
                ..Message::new(role, text.to_owned())
            };
            parent = Some(session.tree.push(parent, message));
        }
        let authors = MessageAuthors::of(&session, &db).unwrap();

        let texts: Vec<String> = shown_branch(&session, &authors, &DisplaySettings::new(&[], None))
            .into_iter()
            .map(|shown| shown.text)
            .collect();

        assert_eq!(
            texts,
            [
                "Hi {{char}}, I am Charles",
                "I am Ada, Charles",
                "I am Bob",
                "Who is Ada?",
            ]
        );
    }
}
