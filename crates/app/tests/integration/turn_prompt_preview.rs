//! The turn prompt preview, through the app crate's public API on a real database in a temporary
//! data directory: the current chat and the sample conversation, rendered with a draft preset in
//! place of the configured one, its segments marked, its tokens counted, and how a reasoning
//! draft splits the sample reply.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed setup step should panic at its call site"
)]

use adamantine_app::chat::turn::{Ask, Storing, Turn};
use adamantine_app::chat::{ChatContext, TokenizerState, TurnOverrides, system_clock};
use adamantine_app::file_summarizer::SummariesInFlight;
use adamantine_app::turn_prompt_preview::{
    PresetDraft, PreviewSource, TurnPromptPreview, read_preview,
};
use adamantine_core::config::{Auth, FilesConfig, GroupChatConfig, SummarizationConfig};
use adamantine_core::preset::{
    ContextPreset, InstructPreset, ReasoningPreset, builtin_context_presets,
};
use adamantine_core::sampling::SamplingOverrides;
use adamantine_core::segmented_text::{Contributor, Segment};
use adamantine_core::session::{Message, Role, Session};
use adamantine_protocol::client::ApiClient;
use adamantine_protocol::tokenizer::{HeuristicTokenizer, TokenCounter, TokenizerBackend};
use adamantine_storage::db::Database;
use tempfile::TempDir;

const SESSION_ID: &str = "previewed";

struct DataDir {
    _dir: TempDir,
    context: ChatContext,
}

/// A data directory holding one session without a character, whose turns alternate from a user
/// message, and a turn context with an instruct preset that adds nothing, no reasoning preset and
/// the built-in Default context preset.
fn data_dir(turns: &[&str]) -> DataDir {
    let dir = tempfile::tempdir().unwrap();
    let database_path = dir.path().join("data.db");
    let mut db = Database::open(&database_path, None).unwrap();
    let mut session = Session::default();
    let mut parent = None;
    for (position, text) in turns.iter().enumerate() {
        let role = if position % 2 == 0 {
            Role::User
        } else {
            Role::Assistant
        };
        parent = Some(
            session
                .tree
                .push(parent, Message::new(role, (*text).to_owned())),
        );
    }
    db.insert_session(SESSION_ID, &session, None).unwrap();
    let context = ChatContext {
        database_path,
        database_key: None,
        client: ApiClient::new("http://127.0.0.1:9", false, Auth::None),
        instruct_preset: InstructPreset::default(),
        reasoning_preset: None,
        context_preset: builtin_context_presets().remove(0).preset,
        sampling_overrides: SamplingOverrides::default(),
        worldbooks: Vec::new(),
        regex: Vec::new(),
        files: FilesConfig::default(),
        context_limit: 8192,
        token_counter: TokenCounter::new_with_backend(TokenizerBackend::Heuristic(
            HeuristicTokenizer::standard(),
        )),
        clock: system_clock(),
        summarization: SummarizationConfig::default(),
        group_chat: GroupChatConfig::default(),
        file_summaries: SummariesInFlight::default(),
        connection_guard: None,
    };
    DataDir { _dir: dir, context }
}

fn tagged_instruct() -> InstructPreset {
    InstructPreset {
        name: "Tagged".to_owned(),
        system_sequence: "<sys>".to_owned(),
        system_suffix: "</sys>".to_owned(),
        input_sequence: "<u>".to_owned(),
        input_suffix: "</u>".to_owned(),
        output_sequence: "<a>".to_owned(),
        output_suffix: "</a>".to_owned(),
        ..InstructPreset::default()
    }
}

fn deepseek() -> ReasoningPreset {
    ReasoningPreset {
        name: "DeepSeek".to_owned(),
        prefix: "<think>\n".to_owned(),
        suffix: "\n</think>".to_owned(),
    }
}

fn preview(data: &DataDir, source: &PreviewSource, draft: PresetDraft) -> TurnPromptPreview {
    let read = read_preview(&data.context, source, &draft).unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(read.render(TokenizerState::Answering))
}

fn text(preview: &TurnPromptPreview) -> String {
    preview.segments.to_string()
}

fn preset_texts(preview: &TurnPromptPreview) -> Vec<&str> {
    preview
        .segments
        .segments()
        .iter()
        .filter(|segment| segment.contributor == Contributor::Preset)
        .map(|segment| segment.text.as_str())
        .collect()
}

fn segment(contributor: Contributor, text: &str) -> Segment {
    Segment {
        contributor,
        text: text.to_owned(),
    }
}

fn current_chat(composed: &str) -> PreviewSource {
    asking(Ask::Send {
        text: composed.to_owned(),
        attachments: Vec::new(),
        speaker: None,
    })
}

fn asking(ask: Ask) -> PreviewSource {
    PreviewSource::CurrentChat(Box::new(Turn {
        session_id: SESSION_ID.to_owned(),
        ask,
        overrides: TurnOverrides::default(),
        storing: Storing::MessageFirst,
    }))
}

#[test]
fn the_current_chat_renders_with_the_instruct_draft_and_what_is_composed() {
    let data = data_dir(&["Hi there", "Hello"]);

    let shown = preview(
        &data,
        &current_chat("How are you?"),
        PresetDraft::Instruct(Box::new(tagged_instruct())),
    );

    assert_eq!(
        text(&shown),
        "<u>Hi there</u><a>Hello</a><u>How are you?</u><a>"
    );
    assert_eq!(
        preset_texts(&shown),
        ["<u>", "</u><a>", "</a><u>", "</u><a>"]
    );
    assert!(shown.sample_reply.is_none());
}

#[test]
fn the_token_count_is_of_the_prompt_shown() {
    let data = data_dir(&["Hi there", "Hello"]);

    let shown = preview(
        &data,
        &current_chat(""),
        PresetDraft::Instruct(Box::new(tagged_instruct())),
    );

    let counted = tokio::runtime::Runtime::new().unwrap().block_on(
        data.context
            .token_counter
            .count_authoritative(&text(&shown)),
    );
    assert_eq!(shown.tokens.count, counted.unwrap());
    assert_eq!(shown.tokens.dropped, 0);
}

#[test]
fn the_sample_conversation_renders_its_character_persona_and_system_prompt() {
    let data = data_dir(&[]);

    let shown = preview(
        &data,
        &PreviewSource::Sample,
        PresetDraft::Instruct(Box::new(tagged_instruct())),
    );

    assert_eq!(
        text(&shown),
        "<sys>You are Mira in an ongoing roleplay with Jun. Stay in character and write only \
         Mira's next reply.\n\
         You are Mira.\n\
         A lighthouse keeper on a storm-worn island who collects stories from passing ships.\n\
         Warm, wry and patient, with a habit of answering questions with questions.\n\
         Jun has rowed out to the lighthouse to wait out a storm.\n\
         Jun is a cartographer mapping the northern coast.\n\
         <START>\n\
         Jun: Do you ever get lonely out here?\n\
         Mira: Lonely? The sea talks more than most people.</sys>\
         <u>Hello? Is anyone up there? The storm caught me halfway across.</u>\
         <a>*Mira leans over the railing, lantern raised.* Come up before the waves take you \
         too! There's tea on the stove.</a>\
         <u>Thank you. I'm Jun, and I've been mapping the coast.</u>\
         <a>A mapmaker! Then you'll want my charts. Half of them are wrong, but wrong in \
         interesting ways.</a>\
         <u>Show me the strangest one.</u><a>"
    );
}

#[test]
fn story_string_literals_and_sequences_are_marked_as_the_presets() {
    let data = data_dir(&[]);

    let shown = preview(
        &data,
        &PreviewSource::Sample,
        PresetDraft::Instruct(Box::new(tagged_instruct())),
    );

    // The Default story string ends each field it shows with a line break, and trims the last.
    assert_eq!(
        preset_texts(&shown),
        [
            "<sys>",
            "\n",
            "\n",
            "\n",
            "\n",
            "\n",
            "</sys><u>",
            "</u><a>",
            "</a><u>",
            "</u><a>",
            "</a><u>",
            "</u><a>"
        ]
    );
}

#[test]
fn a_context_draft_replaces_the_configured_story_string() {
    let data = data_dir(&[]);
    let draft = ContextPreset {
        name: "Labelled".to_owned(),
        story_string: "Card: {{description}}\nUser: {{persona}}".to_owned(),
    };

    let shown = preview(&data, &PreviewSource::Sample, PresetDraft::Context(draft));

    assert_eq!(
        shown.segments.segments(),
        [
            segment(Contributor::Preset, "Card: "),
            segment(
                Contributor::Content,
                "You are Mira.\nA lighthouse keeper on a storm-worn island who collects \
                 stories from passing ships."
            ),
            segment(Contributor::Preset, "\nUser: "),
            segment(
                Contributor::Content,
                "Jun is a cartographer mapping the northern coast.\
                 Hello? Is anyone up there? The storm caught me halfway across.\
                 *Mira leans over the railing, lantern raised.* Come up before the waves take \
                 you too! There's tea on the stove.\
                 Thank you. I'm Jun, and I've been mapping the coast.\
                 A mapmaker! Then you'll want my charts. Half of them are wrong, but wrong in \
                 interesting ways.\
                 Show me the strangest one."
            ),
        ]
    );
}

#[test]
fn a_reasoning_draft_ends_the_prompt_and_splits_the_sample_reply() {
    let data = data_dir(&["Hi there"]);

    let shown = preview(&data, &current_chat(""), PresetDraft::Reasoning(deepseek()));

    assert_eq!(
        shown.segments.segments().last(),
        Some(&segment(Contributor::Preset, "<think>\n"))
    );
    let reply = shown.sample_reply.unwrap();
    assert_eq!(
        reply.text,
        "<think>\nJun wants the strangest chart. The one with the island nobody has found \
         again.\n</think>*She unrolls a yellowed chart across the table.* This one. Look at the \
         bay."
    );
    assert_eq!(
        reply.shown.reasoning.as_deref(),
        Some("Jun wants the strangest chart. The one with the island nobody has found again.")
    );
    assert_eq!(
        reply.shown.text,
        "*She unrolls a yellowed chart across the table.* This one. Look at the bay."
    );
    assert_eq!(reply.thought_seconds, Some(4));
}

#[test]
fn a_reasoning_draft_with_only_a_prefix_splits_nothing() {
    let data = data_dir(&[]);
    let draft = ReasoningPreset {
        suffix: String::new(),
        ..deepseek()
    };

    let shown = preview(&data, &PreviewSource::Sample, PresetDraft::Reasoning(draft));

    let reply = shown.sample_reply.unwrap();
    assert_eq!(reply.shown.reasoning, None);
    assert_eq!(
        reply.shown.text,
        "<think>\nJun wants the strangest chart. The one with the island nobody has found \
         again.*She unrolls a yellowed chart across the table.* This one. Look at the bay."
    );
    assert_eq!(reply.thought_seconds, None);
}

#[test]
fn the_sample_conversation_ignores_the_session_open() {
    let data = data_dir(&["Hi there", "Hello"]);

    let shown = preview(
        &data,
        &PreviewSource::Sample,
        PresetDraft::Instruct(Box::new(tagged_instruct())),
    );

    assert!(!text(&shown).contains("Hi there"), "{}", text(&shown));
    assert!(
        text(&shown).ends_with("<u>Show me the strangest one.</u><a>"),
        "{}",
        text(&shown)
    );
}

#[test]
fn the_current_chat_while_a_message_is_edited_ends_above_it_with_the_edit() {
    let data = data_dir(&["Hi there", "Hello", "How are you?"]);
    let session = Database::open(&data.context.database_path, None)
        .unwrap()
        .load_session(SESSION_ID)
        .unwrap();
    let edited = session
        .tree
        .nodes()
        .iter()
        .find(|node| node.message.content == "How are you?")
        .unwrap()
        .id;

    let shown = preview(
        &data,
        &asking(Ask::Edit {
            node_id: edited,
            text: "Still there?".to_owned(),
            attachments: Vec::new(),
        }),
        PresetDraft::Instruct(Box::new(tagged_instruct())),
    );

    assert_eq!(
        text(&shown),
        "<u>Hi there</u><a>Hello</a><u>Still there?</u><a>"
    );
}
