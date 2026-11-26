//! The command palette's rows: one per entry of `adamantine_core::commands::COMMANDS`, in its
//! order, so the palette lists exactly the commands the composer's autocomplete does.

use adamantine_core::commands::{COMMANDS, CommandInfo};
use gpui::{ParentElement as _, Styled as _, div};
use gpui_component::command::CommandItem;
use gpui_component::{ActiveTheme as _, IndexPath, h_flex};

/// What the palette's search matches besides the name: the aliases and the description.
fn keywords(command: &CommandInfo) -> Vec<&'static str> {
    command
        .aliases
        .iter()
        .copied()
        .chain([command.description])
        .collect()
}

fn item(command: &'static CommandInfo) -> CommandItem {
    CommandItem::new()
        .label(command.name)
        .keywords(keywords(command))
        .child(move |_, cx| {
            let muted = cx.theme().muted_foreground;
            h_flex()
                .gap_3()
                .child(div().child(command.name))
                .child(div().text_color(muted).child(command.description))
        })
}

pub fn items() -> Vec<CommandItem> {
    COMMANDS.iter().map(item).collect()
}

/// The command behind a confirmed row of the palette built from [`items`].
pub fn command_at(index: IndexPath) -> Option<&'static CommandInfo> {
    COMMANDS.get(index.row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_found_by_its_aliases_and_description() {
        let clear = adamantine_core::commands::find("/clear").expect("a command");
        assert_eq!(keywords(clear), ["/new", "Start a new, empty chat"]);
    }

    #[test]
    fn rows_map_back_to_commands_in_order() {
        assert_eq!(items().len(), COMMANDS.len());
        for (row, command) in COMMANDS.iter().enumerate() {
            assert_eq!(command_at(IndexPath::default().row(row)), Some(command));
        }
        assert_eq!(command_at(IndexPath::default().row(COMMANDS.len())), None);
    }
}
