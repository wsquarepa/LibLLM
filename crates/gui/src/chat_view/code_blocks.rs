//! The code blocks of a message row: copying one from its header or from the message's context
//! menu, and the check a Copy button shows after a copy.

use std::sync::Arc;

use adamantine_core::session::Role;
use gpui::{App, ClipboardItem, Context, SharedString, Task, WeakEntity, Window};
use gpui_component::menu::{PopupMenu, PopupMenuItem};

use super::ChatView;
use crate::copy_feedback::COPIED_FOR;
use crate::markdown::{CodeBlockHeader, CodeBlockSource, code_block_copy_label, code_blocks};

/// The context menu entry that copies a message's code, alone or over a submenu of its blocks.
const COPY_CODE_LABEL: &str = "Copy code";

/// What a message's context menu offers for copying its code blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeCopy {
    /// "Copy code", for a message with one code block.
    One,
    /// A "Copy code" submenu of one entry per code block, in order, with these labels.
    Each(Vec<String>),
}

/// Which Copy of a row last copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Copied {
    /// The message's own Copy, from its button, its menu or its key.
    Message,
    /// The Copy of the code block that starts at `start` in the row's rendered markdown.
    Block { start: usize },
}

/// The Copy button that shows a check, until the task clears it.
pub(super) struct CopyFeedback {
    row: usize,
    copied: Copied,
    _clears: Task<()>,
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
        Some(lang) => format!("{number} · {lang} · {lines}"),
        None => format!("{number} · {lines}"),
    }
}

/// What the context menu of a message with `blocks` offers for them.
fn offered_code_copy(blocks: &[CodeBlockSource]) -> Option<CodeCopy> {
    match blocks {
        [] => None,
        [_] => Some(CodeCopy::One),
        _ => Some(CodeCopy::Each(
            blocks
                .iter()
                .enumerate()
                .map(|(index, block)| entry_label(index + 1, block))
                .collect(),
        )),
    }
}

impl ChatView {
    /// The markdown row `index` renders, or `None` for a row that shows its text otherwise, as
    /// a Summary and a "File" row do.
    fn rendered_markdown(&self, index: usize) -> Option<&str> {
        match self.messages().get(index) {
            Some(message) if message.role == Role::Summary || message.is_file_row() => None,
            Some(_) => self.bodies.get(index).map(|body| body.markdown.as_str()),
            None if index == self.messages().len() && self.draft_shown.is_some() => {
                Some(&self.draft_body.markdown)
            }
            None => None,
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

    /// What the context menu of row `index` offers for copying its code blocks.
    pub fn code_copy(&self, index: usize) -> Option<CodeCopy> {
        offered_code_copy(&self.code_blocks(index))
    }

    /// Adds to a menu the entries that copy the code of row `index`: "Copy code" for one block,
    /// a "Copy code" submenu of every block for several.
    pub(super) fn code_copy_entries(
        &self,
        index: usize,
        cx: &Context<Self>,
    ) -> impl FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let view = cx.weak_entity();
        let blocks = self.code_blocks(index);
        let offered = offered_code_copy(&blocks);
        move |menu, window, cx| match offered {
            None => menu,
            Some(CodeCopy::One) => blocks.iter().fold(menu, |menu, block| {
                menu.item(copy_block_item(
                    COPY_CODE_LABEL.to_owned(),
                    view.clone(),
                    index,
                    block,
                ))
            }),
            Some(CodeCopy::Each(labels)) => {
                menu.submenu(COPY_CODE_LABEL, window, cx, move |submenu, _, _| {
                    labels
                        .iter()
                        .zip(&blocks)
                        .fold(submenu, |submenu, (label, block)| {
                            submenu.item(copy_block_item(label.clone(), view.clone(), index, block))
                        })
                })
            }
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
                .copy_feedback
                .as_ref()
                .filter(|feedback| feedback.row == index)
                .and_then(|feedback| match feedback.copied {
                    Copied::Block { start } => Some(start),
                    Copied::Message => None,
                }),
            on_copy: Arc::new(move |start, code, _, cx| {
                // A chat view that is gone has no message left to copy from.
                view.update(cx, |view, cx| view.copy_code(index, start, code, cx))
                    .ok();
            }),
        }
    }

    /// Copies `code`, of the code block of row `index` that starts at `start`.
    fn copy_code(
        &mut self,
        index: usize,
        start: usize,
        code: SharedString,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(code.into()));
        self.confirm_copy(index, Copied::Block { start }, cx);
    }

    /// Shows the check on the Copy of row `index` that `copied` names, for [`COPIED_FOR`].
    pub(super) fn confirm_copy(&mut self, row: usize, copied: Copied, cx: &mut Context<Self>) {
        let clears = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            // A chat view that is gone shows no check.
            view.update(cx, |view, cx| {
                view.copy_feedback = None;
                cx.notify();
            })
            .ok();
        });
        self.copy_feedback = Some(CopyFeedback {
            row,
            copied,
            _clears: clears,
        });
        cx.notify();
    }

    /// Whether the message Copy of row `index` shows its check.
    pub(super) fn message_copy_confirmed(&self, index: usize) -> bool {
        self.copy_feedback
            .as_ref()
            .is_some_and(|feedback| feedback.row == index && feedback.copied == Copied::Message)
    }
}

fn copy_block_item(
    label: String,
    view: WeakEntity<ChatView>,
    index: usize,
    block: &CodeBlockSource,
) -> PopupMenuItem {
    let start = block.start;
    let code = SharedString::from(block.code.clone());
    PopupMenuItem::new(label).on_click(move |_, _: &mut Window, cx: &mut App| {
        // A chat view that is gone has no message left to copy from.
        view.update(cx, |view, cx| {
            view.copy_code(index, start, code.clone(), cx)
        })
        .ok();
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
            "1 · py · 3 lines"
        );
        assert_eq!(entry_label(2, &block(None, "a")), "2 · 1 line");
        assert_eq!(entry_label(3, &block(None, "")), "3 · 0 lines");
    }
}
