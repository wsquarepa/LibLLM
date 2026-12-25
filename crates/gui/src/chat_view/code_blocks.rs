//! The code blocks of a message row: copying one from its header or from the message's context
//! menu, and the check a Copy button shows after a copy.

use std::sync::Arc;

use adamantine_core::session::Role;
use gpui::{App, ClipboardItem, Context, WeakEntity, Window};
use gpui_component::menu::{PopupMenu, PopupMenuItem};

use super::ChatView;
use crate::code_block_header::{CodeBlockHeader, code_block_copy_label};
use crate::copy_feedback::{CopyState, confirm};
use crate::markdown::{CodeBlockSource, code_blocks};

/// The context menu entry that copies a message's code, alone or over a submenu of its blocks.
const COPY_CODE_LABEL: &str = "Copy code";

/// What the chat view says when a chosen code block is no longer in its message.
pub const CODE_BLOCK_GONE: &str =
    "That code block is no longer in the message, so nothing was copied.";

/// Which Copy of a row last copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Copied {
    /// The message's own Copy, from its button, its menu or its key.
    Message,
    /// The Copy of the code block that starts at `start` in the row's rendered markdown.
    Block { start: usize },
}

/// The Copy of a row that last copied.
#[derive(PartialEq, Eq)]
pub(super) struct CopyFeedback {
    row: usize,
    copied: Copied,
}

/// The label of the submenu entry for block `number` (from 1) of a message.
fn entry_label(number: usize, block: &CodeBlockSource) -> String {
    let lines = block.code.lines().count();
    let lines = if lines == 1 {
        "1 line".to_owned()
    } else {
        format!("{lines} lines")
    };
    match &block.lang {
        Some(lang) => format!("{number}. {lang}, {lines}"),
        None => format!("{number}. {lines}"),
    }
}

/// The context menu entries that copy `blocks`, each a label and where its block starts in the
/// rendered markdown: a lone "Copy code" for one block, or one numbered entry per block, in
/// order, for the "Copy code" submenu of several.
fn code_copy_choices(blocks: &[CodeBlockSource]) -> Vec<(String, usize)> {
    match blocks {
        [block] => vec![(COPY_CODE_LABEL.to_owned(), block.start)],
        _ => blocks
            .iter()
            .enumerate()
            .map(|(index, block)| (entry_label(index + 1, block), block.start))
            .collect(),
    }
}

impl ChatView {
    /// The markdown row `index` renders, or `None` for a row that shows its text otherwise, as
    /// a Summary and a "File" row do, and for one not drawn yet.
    fn rendered_markdown(&self, index: usize) -> Option<&str> {
        match self.messages().get(index) {
            Some(message) if message.role == Role::Summary || message.is_file_row() => None,
            _ => self
                .open
                .rows
                .get(index)
                .and_then(|row| row.body.as_ref())
                .map(|body| body.markdown.as_str()),
        }
    }

    fn code_blocks(&self, index: usize) -> Vec<CodeBlockSource> {
        self.rendered_markdown(index)
            .map_or_else(Vec::new, code_blocks)
    }

    /// What the Copy button of each code block of row `index` announces, in order.
    pub fn code_block_copy_labels(&self, index: usize) -> Vec<String> {
        self.code_blocks(index)
            .iter()
            .map(|block| code_block_copy_label(block.lang.as_deref()))
            .collect()
    }

    /// The labels of the context menu entries that copy the code blocks of row `index`: a lone
    /// "Copy code" for one block, or the entries of the "Copy code" submenu of several.
    pub fn code_copy_labels(&self, index: usize) -> Vec<String> {
        code_copy_choices(&self.code_blocks(index))
            .into_iter()
            .map(|(label, _)| label)
            .collect()
    }

    /// Adds to a menu the entries that copy the code of row `index`: "Copy code" for one block,
    /// a "Copy code" submenu of every block for several.
    pub(super) fn code_copy_entries(
        &self,
        index: usize,
        cx: &Context<Self>,
    ) -> impl FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let view = cx.weak_entity();
        let choices = code_copy_choices(&self.code_blocks(index));
        move |menu, window, cx| match choices.as_slice() {
            [] => menu,
            [(label, start)] => menu.item(copy_block_item(label, view, index, *start)),
            _ => menu.submenu(COPY_CODE_LABEL, window, cx, move |submenu, _, _| {
                choices.iter().fold(submenu, |submenu, (label, start)| {
                    submenu.item(copy_block_item(label, view.clone(), index, *start))
                })
            }),
        }
    }

    /// The header over each code block of row `index`, whose Copy buttons show as its action
    /// row does.
    pub(super) fn code_block_header(
        &self,
        index: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> CodeBlockHeader {
        let view = cx.weak_entity();
        CodeBlockHeader {
            shown: self.shows_actions(index, window, cx),
            copied: self
                .open
                .copy_feedback
                .as_ref()
                .map(|confirmation| &confirmation.copy)
                .filter(|feedback| feedback.row == index)
                .and_then(|feedback| match feedback.copied {
                    Copied::Block { start } => Some(start),
                    Copied::Message => None,
                }),
            on_copy: Arc::new(move |start, code, _, cx| {
                update_chat(&view, cx, |view, cx| {
                    view.copy_code(index, start, code.into(), cx);
                });
            }),
        }
    }

    /// Copies the code block of row `index` that starts at `start`, as the row's text has it
    /// now, so a block that grew since the menu offering it opened is copied whole. A block the
    /// row no longer has copies nothing, which a note says.
    fn copy_current_code(&mut self, index: usize, start: usize, cx: &mut Context<Self>) {
        match self
            .code_blocks(index)
            .into_iter()
            .find(|block| block.start == start)
        {
            Some(block) => self.copy_code(index, start, block.code, cx),
            None => {
                tracing::warn!(row = index, start, "chat_view.copy_code_block_gone");
                self.show_note(CODE_BLOCK_GONE, cx);
            }
        }
    }

    /// Copies `code`, of the code block of row `index` that starts at `start`.
    fn copy_code(&mut self, index: usize, start: usize, code: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        self.confirm_copy(index, Copied::Block { start }, cx);
    }

    /// Shows the check on the Copy of row `row` that `copied` names.
    pub(super) fn confirm_copy(&mut self, row: usize, copied: Copied, cx: &mut Context<Self>) {
        confirm(
            self,
            |view| &mut view.open.copy_feedback,
            CopyFeedback { row, copied },
            cx,
        );
    }

    /// Whether the message Copy of row `index` is confirming a copy.
    pub(super) fn message_copy_state(&self, index: usize) -> CopyState {
        CopyState::of(
            self.open
                .copy_feedback
                .as_ref()
                .map(|confirmation| &confirmation.copy),
            &CopyFeedback {
                row: index,
                copied: Copied::Message,
            },
        )
    }
}

/// Runs `copy` on the chat view `view`, if it is still there.
fn update_chat(
    view: &WeakEntity<ChatView>,
    cx: &mut App,
    copy: impl FnOnce(&mut ChatView, &mut Context<ChatView>),
) {
    // A chat view that is gone has no message left to copy from.
    view.update(cx, copy).ok();
}

fn copy_block_item(
    label: &str,
    view: WeakEntity<ChatView>,
    index: usize,
    start: usize,
) -> PopupMenuItem {
    PopupMenuItem::new(label.to_owned()).on_click(move |_, _: &mut Window, cx: &mut App| {
        update_chat(&view, cx, |view, cx| {
            view.copy_current_code(index, start, cx)
        });
    })
}

#[cfg(test)]
mod tests {
    use super::{CodeBlockSource, entry_label};

    fn block(lang: Option<&str>, code: &str) -> CodeBlockSource {
        CodeBlockSource {
            start: 0,
            lang: lang.map(str::to_owned),
            code: code.to_owned(),
        }
    }

    #[test]
    fn a_submenu_entry_names_its_block_by_number_language_and_lines() {
        assert_eq!(
            entry_label(1, &block(Some("py"), "a\nb\nc")),
            "1. py, 3 lines"
        );
        assert_eq!(entry_label(2, &block(None, "a")), "2. 1 line");
        assert_eq!(entry_label(3, &block(None, "")), "3. 0 lines");
    }
}
