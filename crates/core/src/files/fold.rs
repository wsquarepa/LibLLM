//! Grouping a branch's file snapshots with the user message they belong to (ADR-0030), shared by
//! the chat view and the conversation export so both show the same rows.

/// One row of a branch with its file snapshots folded out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldedRow<T, F> {
    /// The row's message, or for a "File" row the last file snapshot of its run.
    pub item: T,
    /// The file snapshots right above `item`, in order. For a "File" row, the whole run.
    pub files: Vec<F>,
    /// Whether this is a "File" row: a run of file snapshots with no user message after it,
    /// which only an import can produce.
    pub file_row: bool,
}

/// `items`, a branch in order, with each run of file snapshots taken out of it: a run belongs to
/// the user message right after it, or else becomes a "File" row standing where its last
/// snapshot was. `file_of` returns the file an item is the snapshot of, or `None` for any other
/// item; `is_user` tells a user message.
pub fn fold_file_snapshots<T, F>(
    items: Vec<T>,
    file_of: impl Fn(&T) -> Option<F>,
    is_user: impl Fn(&T) -> bool,
) -> Vec<FoldedRow<T, F>> {
    let mut rows = Vec::with_capacity(items.len());
    let mut run: Vec<F> = Vec::new();
    let mut last_snapshot: Option<T> = None;
    for item in items {
        if let Some(file) = file_of(&item) {
            run.push(file);
            last_snapshot = Some(item);
            continue;
        }
        if let Some(snapshot) = last_snapshot.take() {
            let files = std::mem::take(&mut run);
            if is_user(&item) {
                rows.push(FoldedRow {
                    item,
                    files,
                    file_row: false,
                });
                continue;
            }
            rows.push(FoldedRow {
                item: snapshot,
                files,
                file_row: true,
            });
        }
        rows.push(FoldedRow {
            item,
            files: Vec::new(),
            file_row: false,
        });
    }
    if let Some(snapshot) = last_snapshot {
        rows.push(FoldedRow {
            item: snapshot,
            files: run,
            file_row: true,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "f" is a file snapshot, "u" a user message and anything else another message.
    fn fold(items: &str) -> Vec<(char, usize, bool)> {
        fold_file_snapshots(
            items.chars().collect(),
            |c| (*c == 'f').then_some(()),
            |c| *c == 'u',
        )
        .into_iter()
        .map(|row| (row.item, row.files.len(), row.file_row))
        .collect()
    }

    #[test]
    fn a_run_belongs_to_the_user_message_after_it() {
        assert_eq!(fold("ffua"), [('u', 2, false), ('a', 0, false)]);
    }

    #[test]
    fn a_run_before_another_message_or_the_end_is_a_file_row() {
        assert_eq!(
            fold("fafu f"),
            [
                ('f', 1, true),
                ('a', 0, false),
                ('u', 1, false),
                (' ', 0, false),
                ('f', 1, true),
            ]
        );
        assert_eq!(fold("uff"), [('u', 0, false), ('f', 2, true)]);
    }
}
