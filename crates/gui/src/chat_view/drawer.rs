//! What the drawer over the composer lists for the text typed there, and what taking one of its
//! rows does. It lists one of three things:
//!
//! - the commands, while a command name is being typed;
//! - the Macros, while the name of one is being typed after `/macro ` or `/m `;
//! - the characters, while a mention is being typed: an `@` at the start of a line or after
//!   whitespace, then the start of a name, up to the caret.
//!
//! Ctrl/Cmd+K lists the commands over a message too ([`commands_over_draft`]), which stays as it is.

use std::ops::Range;

use adamantine_core::character::CharacterId;
use adamantine_core::commands::{self, CommandInfo, MACRO};
use adamantine_core::group_chat::ChatMode;
use adamantine_core::macros::Macro;
use adamantine_core::text::folded_name;
use gpui::SharedString;
use gpui_kit_assets::IconName;

use crate::slash_commands;

/// The name of the row that stands in for the Macros when there are none.
pub const NEW_MACRO_LABEL: &str = "New macro…";

const NEW_MACRO_HINT: &str = "Write a reusable prompt in the Library";
const COMMAND_DRAWER: &str = "Command drawer";
const MENTION_SIGN: char = '@';
const CHARACTERS_HEADING: &str = "Characters";
/// The heading over the cast of a group, where choosing a member asks it for a reply.
const CAST_HEADING: &str = "Ask for a reply from";

/// Why there are no Macros to list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unlisted {
    /// The first read after the database opened has not ended.
    Reading,
    /// The last read failed, for the reason that this line says.
    Failed(SharedString),
}

/// The stored Macros, sorted by name.
pub(super) type MacroList = Result<Vec<Macro>, Unlisted>;

/// A character the drawer offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mention {
    pub(super) name: String,
    /// The cast member that choosing this inserts a mention chip for, in a group. `None` in a
    /// one-character chat, where choosing it inserts the plain name.
    pub(super) speaker: Option<CharacterId>,
}

/// What taking a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Accept {
    /// Submits this text as if it were typed.
    Submit(String),
    /// Puts this text in the composer, which may list what comes next.
    Fill(String),
    /// Puts the mention in place of what was typed for it, which is at `typed`.
    Mention {
        mention: Mention,
        typed: Range<usize>,
    },
    /// Opens Library › Macros at a new draft.
    NewMacro,
}

/// One row of the drawer.
#[derive(Clone)]
pub struct Row {
    pub(super) icon: IconName,
    pub name: String,
    /// What the row is or does, drawn after its name. Empty where the name says it all.
    pub detail: String,
    pub(super) tab: Accept,
    /// What the key that sends does.
    pub(super) enter: Accept,
    pub(super) click: Accept,
}

impl Row {
    /// The row as assistive technology hears it.
    pub fn label(&self) -> String {
        if self.detail.is_empty() {
            self.name.clone()
        } else {
            format!("{}, {}", self.name, self.detail)
        }
    }
}

/// What the composer holds under the open drawer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Beneath {
    /// What the drawer lists the matches of.
    Typed,
    /// What a row filled in. Escape puts back `typed`, which was there before.
    FilledIn { typed: String },
    /// A message, which no row touches.
    Draft,
}

/// The open drawer.
pub struct Drawer {
    /// What assistive technology calls the drawer.
    pub(super) title: &'static str,
    pub heading: &'static str,
    /// The rows, of which there is at least one, or why there is none to list.
    pub listed: Result<Vec<Row>, Unlisted>,
    /// The index of the highlighted row.
    pub selected: usize,
    pub(super) beneath: Beneath,
}

impl Drawer {
    /// A drawer with its first row highlighted, or `None` when `listed` holds no row.
    fn open(
        title: &'static str,
        heading: &'static str,
        listed: Result<Vec<Row>, Unlisted>,
    ) -> Option<Self> {
        let empty = listed.as_ref().is_ok_and(Vec::is_empty);
        (!empty).then_some(Self {
            title,
            heading,
            listed,
            selected: 0,
            beneath: Beneath::Typed,
        })
    }

    /// The rows in the order shown.
    pub fn rows(&self) -> &[Row] {
        self.listed.as_deref().unwrap_or_default()
    }

    /// The highlighted row, or `None` when the drawer only says why it lists nothing.
    pub fn highlighted(&self) -> Option<&Row> {
        self.rows().get(self.selected)
    }

    /// This drawer in place of `before`, which was open on the same text: the highlight stays on the
    /// row that fills the same in, while it is still listed, and Escape does the same.
    pub(super) fn in_place_of(self, before: Self) -> Self {
        let selected = before
            .highlighted()
            .and_then(|kept| self.rows().iter().position(|row| row.tab == kept.tab))
            .unwrap_or(0);
        Self {
            selected,
            beneath: before.beneath,
            ..self
        }
    }

    /// Moves the highlight by `delta` rows, -1 or 1, wrapping around the ends. The drawer must
    /// list rows.
    pub(super) fn move_selection(&mut self, delta: isize) {
        let count = self.rows().len();
        self.selected = (self.selected + count).saturating_add_signed(delta) % count;
    }
}

/// What the drawer lists while the composer holds `text` with the caret at the byte `cursor`, in
/// a session that is a group when it has a `speaker_mode` and where `@` offers `mentions`. `None`
/// when nothing that it lists is being typed or nothing matches what is.
pub(super) fn drawer_for(
    text: &str,
    cursor: usize,
    speaker_mode: Option<ChatMode>,
    macros: &MacroList,
    mentions: &[Mention],
) -> Option<Drawer> {
    commands_for(text, speaker_mode)
        .or_else(|| macros_for(text, macros))
        .or_else(|| mentions_for(text, cursor, mentions))
}

/// The commands that run without the composer, listed over a message in it: all but `/macro`, whose
/// name and arguments are typed there. Tab takes a row as the key that sends does, as filling a
/// command in would replace the message.
pub(super) fn commands_over_draft(speaker_mode: Option<ChatMode>) -> Option<Drawer> {
    let mut drawer = commands_for("/", speaker_mode)?;
    if let Ok(rows) = &mut drawer.listed {
        rows.retain(|row| row.name != MACRO.name);
        for row in rows {
            row.tab = row.enter.clone();
        }
    }
    Some(Drawer {
        beneath: Beneath::Draft,
        ..drawer
    })
}

/// The commands that match the name in `text`: those with a name or alias that starts with it,
/// then those whose description contains it, ignoring case. One that steers a group's turns is
/// listed only where it can run: in a group whose speaker mode picks a speaker.
fn commands_for(text: &str, speaker_mode: Option<ChatMode>) -> Option<Drawer> {
    let stem = text.strip_prefix('/')?;
    if stem.starts_with('/') || text.contains(char::is_whitespace) {
        return None;
    }
    let takes_rounds = speaker_mode.is_some_and(|mode| mode != ChatMode::Directed);
    let rows = commands::matching_commands(stem)
        .into_iter()
        .filter(|command| takes_rounds || !slash_commands::group_only(command))
        .map(command_row)
        .collect();
    Drawer::open(COMMAND_DRAWER, "Commands", Ok(rows))
}

fn command_row(command: &CommandInfo) -> Row {
    let run = Accept::Submit(command.name.to_owned());
    Row {
        icon: slash_commands::icon_for(command.action),
        name: command.name.to_owned(),
        detail: command.description.to_owned(),
        tab: Accept::Fill(command.name.to_owned()),
        enter: run.clone(),
        click: run,
    }
}

/// The partial Macro name in `text` when it is `/macro ` or one of its aliases followed by text
/// with no whitespace in it, which may be empty. `None` for any other text.
fn macro_name_prefix(text: &str) -> Option<&str> {
    let partial = std::iter::once(MACRO.name)
        .chain(MACRO.aliases.iter().copied())
        .find_map(|name| text.strip_prefix(name)?.strip_prefix(' '))?;
    (!partial.contains(char::is_whitespace)).then_some(partial)
}

/// The Macros whose names start with the partial name in `text`, ignoring case. With no Macros at
/// all, the row that makes one.
fn macros_for(text: &str, macros: &MacroList) -> Option<Drawer> {
    let prefix = folded_name(macro_name_prefix(text)?);
    let rows = macros.as_ref().map_err(Unlisted::clone).map(|stored| {
        if stored.is_empty() {
            return vec![new_macro_row()];
        }
        stored
            .iter()
            .filter(|listed| folded_name(&listed.name).starts_with(&prefix))
            .map(|listed| macro_row(listed, text, &prefix))
            .collect()
    });
    Drawer::open(COMMAND_DRAWER, "Macros", rows)
}

/// The row of `listed` while the composer holds `text`, which names a Macro as far as `typed`, a
/// folded name. The key that sends runs a Macro whose name is typed in full.
fn macro_row(listed: &Macro, text: &str, typed: &str) -> Row {
    let fill = Accept::Fill(format!("{} {} ", MACRO.name, listed.name));
    Row {
        icon: IconName::SquareTerminal,
        name: listed.name.clone(),
        detail: listed
            .template
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
        tab: fill.clone(),
        enter: if folded_name(&listed.name) == typed {
            Accept::Submit(text.to_owned())
        } else {
            fill.clone()
        },
        click: fill,
    }
}

fn new_macro_row() -> Row {
    Row {
        icon: IconName::Plus,
        name: NEW_MACRO_LABEL.to_owned(),
        detail: NEW_MACRO_HINT.to_owned(),
        tab: Accept::NewMacro,
        enter: Accept::NewMacro,
        click: Accept::NewMacro,
    }
}

/// The byte range of the mention typed in `text` before `cursor`, a byte offset: from its `@`,
/// which starts a line or follows whitespace, to the caret. `None` when the caret's line holds
/// no such `@` before it.
fn typed_mention(text: &str, cursor: usize) -> Option<Range<usize>> {
    let before = text.get(..cursor)?;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let line = &before[line_start..];
    let at = line.rfind(MENTION_SIGN)?;
    let starts_a_word = line[..at]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    starts_a_word.then_some(line_start + at..cursor)
}

/// The characters of `offered` whose names start with what follows the `@` before `cursor`,
/// ignoring case.
fn mentions_for(text: &str, cursor: usize, offered: &[Mention]) -> Option<Drawer> {
    let typed = typed_mention(text, cursor)?;
    let prefix = folded_name(&text[typed.start + MENTION_SIGN.len_utf8()..typed.end]);
    let rows = offered
        .iter()
        .filter(|mention| folded_name(&mention.name).starts_with(&prefix))
        .map(|mention| mention_row(mention, &typed))
        .collect();
    let in_cast = offered.iter().any(|mention| mention.speaker.is_some());
    let heading = if in_cast {
        CAST_HEADING
    } else {
        CHARACTERS_HEADING
    };
    Drawer::open("Mention drawer", heading, Ok(rows))
}

fn mention_row(mention: &Mention, typed: &Range<usize>) -> Row {
    let insert = Accept::Mention {
        mention: mention.clone(),
        typed: typed.clone(),
    };
    Row {
        icon: IconName::UserRound,
        name: mention.name.clone(),
        detail: String::new(),
        tab: insert.clone(),
        enter: insert.clone(),
        click: insert,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE_STORED: MacroList = Ok(Vec::new());
    const GROUP: Option<ChatMode> = Some(ChatMode::ActionValue);

    fn library(stored: &[(&str, &str)]) -> MacroList {
        Ok(stored
            .iter()
            .map(|(name, template)| Macro {
                name: (*name).to_owned(),
                template: (*template).to_owned(),
            })
            .collect())
    }

    /// The names listed for `text` with the caret at its end, or `None` with the drawer closed.
    fn listed(text: &str, macros: &MacroList) -> Option<Vec<String>> {
        let drawer = drawer_for(text, text.len(), GROUP, macros, &[])?;
        Some(drawer.rows().iter().map(|row| row.name.clone()).collect())
    }

    fn first_row(text: &str, macros: &MacroList) -> Row {
        let drawer = drawer_for(text, text.len(), GROUP, macros, &[]);
        drawer.expect("the drawer opens").rows()[0].clone()
    }

    #[test]
    fn a_moved_selection_wraps_around_both_ends() {
        let stored = library(&[("a", ""), ("b", ""), ("c", "")]);
        let mut drawer = drawer_for("/macro ", 7, None, &stored, &[]).expect("the drawer opens");
        for (delta, selected) in [(-1, 2), (1, 0), (1, 1), (-1, 0)] {
            drawer.move_selection(delta);
            assert_eq!(drawer.selected, selected);
        }
    }

    #[test]
    fn a_command_name_being_typed_lists_the_commands_that_match() {
        for (text, expected) in [
            ("/ret", &["/retry"][..]),
            ("/cont", &["/continue"]),
            ("/SESSION", &["/clear"]),
        ] {
            assert_eq!(listed(text, &NONE_STORED).expect(text), expected, "{text}");
        }
        assert_eq!(
            listed("/", &NONE_STORED).map(|rows| rows.len()),
            Some(commands::COMMANDS.len())
        );
        for text in ["", "hello", "/zzz", "/clear now", "//clear"] {
            assert_eq!(listed(text, &NONE_STORED), None, "{text:?}");
        }
    }

    #[test]
    fn a_command_for_rounds_is_listed_only_where_one_can_start() {
        let solo = |text: &str| {
            drawer_for(text, text.len(), None, &NONE_STORED, &[]).map(|drawer| drawer.rows().len())
        };
        assert_eq!(solo("/"), Some(commands::COMMANDS.len() - 1));
        assert_eq!(solo("/nex"), None);
        let directed = Some(ChatMode::Directed);
        assert!(drawer_for("/nex", 4, directed, &NONE_STORED, &[]).is_none());
        assert_eq!(listed("/nex", &NONE_STORED).expect("/next"), ["/next"]);
    }

    #[test]
    fn the_key_that_sends_and_a_click_run_a_command_and_tab_fills_it() {
        let retry = first_row("/re", &NONE_STORED);
        assert_eq!(retry.enter, Accept::Submit("/retry".to_owned()));
        assert_eq!(retry.click, Accept::Submit("/retry".to_owned()));
        assert_eq!(retry.tab, Accept::Fill("/retry".to_owned()));
    }

    #[test]
    fn a_macro_name_is_the_text_up_to_the_next_whitespace() {
        for (text, prefix) in [
            ("/macro ", Some("")),
            ("/m ", Some("")),
            ("/macro gr", Some("gr")),
            ("/m GR", Some("GR")),
            ("", None),
            ("/macro", None),
            ("/macro\tgr", None),
            ("/macro greet ", None),
            ("/macro  greet", None),
            ("/mac gr", None),
            ("//macro gr", None),
            ("/clear gr", None),
        ] {
            assert_eq!(macro_name_prefix(text), prefix, "{text:?}");
        }
    }

    #[test]
    fn the_macros_that_start_with_the_name_typed_are_listed_in_order_ignoring_case() {
        let stored = library(&[
            ("Greet", "Hello {{1}}\nsecond line"),
            ("grumble", "Ugh"),
            ("summary", "Sum"),
        ]);
        assert_eq!(
            listed("/macro ", &stored).expect("all"),
            ["Greet", "grumble", "summary"]
        );
        assert_eq!(listed("/m GR", &stored).expect("two"), ["Greet", "grumble"]);
        assert_eq!(listed("/m x", &stored), None);
        assert_eq!(first_row("/m GR", &stored).detail, "Hello {{1}}");
    }

    #[test]
    fn a_macro_is_filled_for_its_arguments_and_run_once_its_name_is_typed_in_full() {
        let stored = library(&[("Greet", "Hello"), ("greeting", "Hi")]);
        let fill = Accept::Fill("/macro Greet ".to_owned());

        let partial = first_row("/m gre", &stored);
        assert_eq!((&partial.tab, &partial.enter), (&fill, &fill));

        let full = first_row("/m GREET", &stored);
        assert_eq!(full.enter, Accept::Submit("/m GREET".to_owned()));
        assert_eq!((&full.tab, &full.click), (&fill, &fill));
    }

    #[test]
    fn a_list_read_again_keeps_the_highlight_on_its_row_unless_that_is_gone() {
        let open = |names: &[&str]| {
            let stored: Vec<_> = names.iter().map(|name| (*name, "Hello")).collect();
            drawer_for("/macro ", 7, None, &library(&stored), &[]).expect("it opens")
        };
        for (listed, selected) in [(["a", "aa", "b"], 2), (["a", "c", "d"], 0)] {
            let before = Drawer {
                selected: 1,
                ..open(&["a", "b"])
            };
            let after = open(&listed).in_place_of(before);
            assert_eq!(after.selected, selected, "{listed:?}");
        }
    }

    #[test]
    fn without_macros_a_new_one_is_offered_whatever_is_typed() {
        for text in ["/macro ", "/m anything"] {
            assert_eq!(listed(text, &NONE_STORED).expect(text), [NEW_MACRO_LABEL]);
            assert_eq!(first_row(text, &NONE_STORED).enter, Accept::NewMacro);
        }
    }

    #[test]
    fn macros_that_could_not_be_read_leave_the_reason_and_no_row_to_take() {
        let failed = Unlisted::Failed("The disk is gone".into());
        let unread = Err(failed.clone());
        let drawer = drawer_for("/macro gr", 9, None, &unread, &[]).expect("it says why");
        assert!(matches!(&drawer.listed, Err(unlisted) if *unlisted == failed));
        assert!(drawer.highlighted().is_none());
    }

    const CAST: [&str; 3] = ["Ada Lovelace", "Bob Builder", "Alan Turing"];

    fn mentioned(text: &str, cursor: usize) -> Option<Drawer> {
        let offered = CAST.map(|name| Mention {
            name: name.to_owned(),
            speaker: None,
        });
        drawer_for(text, cursor, GROUP, &NONE_STORED, &offered)
    }

    #[test]
    fn a_mention_starts_a_line_or_follows_whitespace_and_ends_at_the_caret() {
        for (text, cursor, expected) in [
            ("@", 1, &CAST[..]),
            ("@a", 2, &["Ada Lovelace", "Alan Turing"]),
            ("@ADA L", 6, &["Ada Lovelace"]),
            ("Hello @b", 8, &["Bob Builder"]),
            ("first line\n@b", 13, &["Bob Builder"]),
            ("@bob and more", 2, &["Bob Builder"]),
        ] {
            let drawer = mentioned(text, cursor).expect(text);
            let names: Vec<_> = drawer.rows().iter().map(|row| &*row.name).collect();
            assert_eq!(names, expected, "{text:?}");
        }
        for (text, cursor) in [
            ("mail me at someone@b", 20),
            ("x @bob", 1),
            ("@zed", 4),
            ("@ada, how are you", 17),
            ("hello", 5),
        ] {
            assert!(mentioned(text, cursor).is_none(), "{text:?}");
        }
    }

    #[test]
    fn choosing_a_mention_replaces_it_from_the_at_to_the_caret() {
        let drawer = mentioned("Hi @Bo", 6).expect("Bob matches");
        let row = drawer.highlighted().expect("a row is highlighted");
        assert!(matches!(&row.enter, Accept::Mention { typed, .. } if *typed == (3..6)));
    }
}
