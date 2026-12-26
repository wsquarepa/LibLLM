//! Theme colour fields, their groups, and the filter that searches across them.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use adamantine_app::theme_store::APP_COLOUR_PREFIX;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Pixels, Role, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use serde_json::{Map, Value};

use super::colour_field::{ColourField, ColourFieldEvent, ColourKey};
use super::toolkit_colour::resolved_colour;
use crate::dialog_controls::search_field;
use crate::theme::app_colours::{DefaultColour, app_colour_defaults};
use crate::theme::toolkit_colour_keys;

pub const THEME_COLOUR_FILTER_SELECTOR: &str = "theme-colour-filter";

const FILTER: &str = "Filter colours";
const GENERAL: &str = "General";
const APP_GROUP: &str = "App colours";
const COLORS_KEY: &str = "colors";
/// The toolkit's groups for widgets the app never draws. The form leaves their colours out; a
/// theme file keeps the ones it sets.
const UNDRAWN_GROUPS: [&str; 6] = [
    "accordion",
    "chart",
    "description_list",
    "group_box",
    "skeleton",
    "status_bar",
];
const MORE_GROUP: &str = "More colours";
/// The room of a heading's arrow, which a filter leaves empty.
const ARROW_SIZE: Pixels = px(14.);

static TOOLKIT_LABELS: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    #[expect(
        clippy::expect_used,
        reason = "The toolkit's default colour schema serializes only a struct of optional strings"
    )]
    let keys = toolkit_colour_keys().expect("the toolkit's colour keys serialize");
    keys.into_iter()
        .map(|(key, _)| {
            let label = display_label(&key);
            (key, label)
        })
        .collect()
});

/// Each app colour's key, label and default, in the order the theme editor lists them.
static APP_LABELS: LazyLock<Vec<(&str, String, DefaultColour)>> = LazyLock::new(|| {
    app_colour_defaults()
        .map(|(key, resolved)| {
            // The group's heading already says these are the app's.
            let name = key.strip_prefix(APP_COLOUR_PREFIX).unwrap_or(key);
            (key, display_label(name), resolved)
        })
        .collect()
});

struct ColourGroup {
    name: &'static str,
    fields: Vec<Entity<ColourField>>,
    expanded: bool,
}

pub(super) struct ThemeColours {
    base: Vec<Entity<ColourField>>,
    groups: Vec<ColourGroup>,
    app: Vec<Entity<ColourField>>,
    filter: Entity<InputState>,
    reset: bool,
    _subscriptions: Vec<Subscription>,
}

/// A draft colour changed through its text input or picker.
pub(super) struct ColourChanged;

impl EventEmitter<ColourChanged> for ThemeColours {}

impl ThemeColours {
    pub(super) fn new(
        theme: &Map<String, Value>,
        base: &[(&'static str, &'static str)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = |key: &'static str, label: &'static str, resolved: DefaultColour| {
            let value = stored_colour(theme, key)
                .and_then(Value::as_str)
                .unwrap_or_default();
            let colour = ColourKey {
                key,
                label,
                resolved,
            };
            cx.new(|cx| ColourField::new(colour, value, window, cx))
        };
        let base_fields = base
            .iter()
            .map(|&(key, label)| field(key, label, resolved_colour(key)))
            .collect();
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for (key, label) in TOOLKIT_LABELS.iter() {
            if base.iter().any(|(base, _)| base == key) {
                continue;
            }
            let group = key.split_once('.').map_or(GENERAL, |(prefix, _)| prefix);
            if UNDRAWN_GROUPS.contains(&group) {
                continue;
            }
            groups
                .entry(group)
                .or_default()
                .push(field(key, label, resolved_colour(key)));
        }
        let app = APP_LABELS
            .iter()
            .map(|(key, label, resolved)| field(key, label, *resolved))
            .collect();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(FILTER));
        let filter_changed = cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify());
        let mut colours = Self {
            base: base_fields,
            groups: groups
                .into_iter()
                .map(|(name, fields)| ColourGroup {
                    name,
                    fields,
                    expanded: false,
                })
                .collect(),
            app,
            filter,
            reset: false,
            _subscriptions: vec![filter_changed],
        };
        let field_changes: Vec<_> = colours
            .fields()
            .map(|field| {
                cx.subscribe(field, |_, _, event: &ColourFieldEvent, cx| {
                    if matches!(event, ColourFieldEvent::Changed) {
                        cx.emit(ColourChanged);
                    }
                    cx.notify();
                })
            })
            .collect();
        colours._subscriptions.extend(field_changes);
        colours
    }

    fn fields(&self) -> impl Iterator<Item = &Entity<ColourField>> {
        self.base
            .iter()
            .chain(self.groups.iter().flat_map(|group| &group.fields))
            .chain(&self.app)
    }

    pub(super) fn changes(
        &self,
        theme: &Map<String, Value>,
        cx: &App,
    ) -> Vec<(String, Option<String>)> {
        self.fields()
            .filter_map(|field| {
                let field = field.read(cx);
                let value = field.value(cx);
                let stored = stored_colour(theme, field.key());
                let changed = value != stored.and_then(Value::as_str).unwrap_or_default();
                // Reset also removes explicit nulls, which the editor shows as derived.
                let removed = self.reset && value.is_empty() && stored.is_some();
                (changed || removed).then(|| colour_entry(field.key(), value))
            })
            .collect()
    }

    /// Every colour the form shows, base, toolkit and app alike, as the draft has it, whether or
    /// not it changed.
    pub(super) fn all_values(&self, cx: &App) -> Vec<(String, Option<String>)> {
        self.fields()
            .map(|field| {
                let field = field.read(cx);
                colour_entry(field.key(), field.value(cx))
            })
            .collect()
    }

    pub(super) fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset = true;
        for field in self.fields() {
            field.update(cx, |field, cx| field.clear(window, cx));
        }
        cx.notify();
    }

    pub(super) fn is_valid(&self, cx: &App) -> bool {
        self.fields().all(|field| field.read(cx).is_valid(cx))
    }

    pub(super) fn invalid_count(&self, cx: &App) -> usize {
        self.fields()
            .filter(|field| !field.read(cx).is_valid(cx))
            .count()
    }

    /// Has each field say why it cannot be read, if it cannot.
    pub(super) fn check(&self, cx: &mut App) {
        for field in self.fields() {
            field.update(cx, |field, cx| field.check(cx));
        }
    }
}

impl Render for ThemeColours {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let filtering = !query.is_empty();
        let visible = |fields: &[Entity<ColourField>]| -> Vec<_> {
            fields
                .iter()
                .filter(|field| {
                    let field = field.read(cx);
                    !filtering
                        || field.key().to_lowercase().contains(&query)
                        || field.label().to_lowercase().contains(&query)
                        || !field.is_valid(cx)
                        || field.is_focused(window, cx)
                })
                .cloned()
                .collect()
        };
        let base = visible(&self.base);
        let app = visible(&self.app);
        let groups: Vec<_> = self
            .groups
            .iter()
            .enumerate()
            .filter_map(|(index, group)| {
                let fields = visible(&group.fields);
                if filtering && fields.is_empty() {
                    return None;
                }
                let label = display_label(group.name);
                let forced_open =
                    filtering || fields.iter().any(|field| !field.read(cx).is_valid(cx));
                // Keep a repaired input mounted until the user finishes typing.
                let expanded = group.expanded
                    || forced_open
                    || fields
                        .iter()
                        .any(|field| field.read(cx).is_focused(window, cx));
                let selector = colour_group_selector(group.name);
                let arrow = (!forced_open).then_some(if expanded {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                });
                let heading = group_heading(&selector, arrow, label.clone().into());
                let mut panel = v_flex().gap_2();
                if forced_open {
                    let name = format!("{selector}-heading");
                    panel = panel.child(
                        h_flex()
                            .debug_selector(move || name)
                            .h_6()
                            .px_2()
                            .child(heading),
                    );
                } else {
                    let name = format!("{selector}-heading");
                    panel = panel.child(
                        div().debug_selector(move || name).child(
                            Button::new(SharedString::from(selector.clone()))
                                .debug_selector(move || selector)
                                .ghost()
                                .small()
                                .w_full()
                                .accessibility_label(label)
                                .child(heading)
                                .aria_expanded(expanded)
                                .on_click(cx.listener(move |colours, _, _, cx| {
                                    let group = &mut colours.groups[index];
                                    group.expanded = !group.expanded;
                                    cx.notify();
                                })),
                        ),
                    );
                }
                Some(panel.when(expanded, |panel| panel.children(fields)))
            })
            .collect();
        let no_matches = base.is_empty() && groups.is_empty() && app.is_empty();
        v_flex()
            .flex_shrink_0()
            .gap_3()
            .child(
                div()
                    .debug_selector(|| THEME_COLOUR_FILTER_SELECTOR.to_owned())
                    .child(search_field(&self.filter, FILTER, cx)),
            )
            .when(!base.is_empty(), |form| {
                form.child(section("Base colours").children(base))
            })
            .when(!groups.is_empty(), |form| {
                form.child(section(MORE_GROUP).children(groups))
            })
            .when(!app.is_empty(), |form| {
                form.child(section(APP_GROUP).children(app))
            })
            .when(no_matches, |form| {
                form.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("No matches"),
                )
            })
    }
}

/// What a draft writes under `key` for `value`: the colour, or `None` to remove the key of a
/// derived one.
fn colour_entry(key: &str, value: String) -> (String, Option<String>) {
    (key.to_owned(), (!value.is_empty()).then_some(value))
}

/// The arrow, if it has one, and the name of the group `selector`, from the left of its row,
/// which the name keeps without the arrow.
fn group_heading(selector: &str, arrow: Option<IconName>, label: SharedString) -> gpui::Div {
    let name = format!("{selector}-label");
    h_flex()
        .w_full()
        .gap_2()
        .text_sm()
        .child(
            div()
                .size(ARROW_SIZE)
                .flex_shrink_0()
                .children(arrow.map(|arrow| Icon::new(arrow).with_size(ARROW_SIZE))),
        )
        .child(div().debug_selector(move || name).child(label))
}

/// Names the group or section of colours called `name` so headless tests can find it.
pub fn colour_group_selector(name: &str) -> String {
    format!("theme-colour-group-{name}")
}

fn section(label: &'static str) -> gpui::Stateful<gpui::Div> {
    v_flex()
        .id(label)
        .debug_selector(move || colour_group_selector(label))
        .role(Role::Group)
        .aria_label(label)
        .gap_2()
        .child(div().text_sm().child(label))
}

fn display_label(key: &str) -> String {
    let mut label = key.replace(['.', '_'], " ");
    if let Some(first) = label.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    label
}

fn stored_colour<'a>(theme: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    theme.get(COLORS_KEY).and_then(|colors| colors.get(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_colour_is_labelled_without_the_apps_name() {
        let labels: Vec<&str> = APP_LABELS
            .iter()
            .map(|(_, label, _)| label.as_str())
            .collect();

        assert!(labels.contains(&"Speaker 1"), "{labels:?}");
        assert!(labels.contains(&"Search hit"), "{labels:?}");
    }
}
