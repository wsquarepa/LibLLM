//! Theme colour fields, their groups, and the filter that searches across them.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use adamantine_app::theme_store::APP_COLOURS;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Hsla, Role, SharedString, Subscription,
    Window, div, prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, ThemeColor, v_flex};
use serde_json::{Map, Value};

use super::colour_field::{ColourField, ColourFieldEvent, ColourKey};
use super::toolkit_colour::resolved_colour;
use crate::theme::install::toolkit_colour_keys;

pub const THEME_COLOUR_FILTER_SELECTOR: &str = "theme-colour-filter";

const FILTER: &str = "Filter colours";
const GENERAL: &str = "General";
const APP_GROUP: &str = "App colours";
const COLORS_KEY: &str = "colors";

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

static APP_LABELS: LazyLock<BTreeMap<&str, String>> = LazyLock::new(|| {
    APP_COLOURS
        .iter()
        .map(|&key| (key, display_label(key)))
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
        base: &[ColourKey],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = |colour: &ColourKey| {
            let value = stored_colour(theme, colour.key)
                .and_then(Value::as_str)
                .unwrap_or_default();
            cx.new(|cx| ColourField::new(colour, value, window, cx))
        };
        let base_fields = base.iter().map(&mut field).collect();
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for (key, label) in TOOLKIT_LABELS.iter() {
            if base.iter().any(|colour| colour.key == key) {
                continue;
            }
            let group = key.split_once('.').map_or(GENERAL, |(prefix, _)| prefix);
            groups.entry(group).or_default().push(field(&ColourKey {
                key,
                label,
                resolved: resolved_colour(key),
            }));
        }
        let app = APP_LABELS
            .iter()
            .map(|(&key, label)| {
                field(&ColourKey {
                    key,
                    label,
                    resolved: resolved_app_colour(key),
                })
            })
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

    pub(super) fn invalid_count(&self, cx: &mut App) -> usize {
        self.fields()
            .filter(|field| !field.update(cx, |field, cx| field.check(cx)))
            .count()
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
                let mut panel = v_flex().gap_2();
                if forced_open {
                    panel = panel.child(div().text_sm().child(label));
                } else {
                    let selector = format!("theme-colour-group-{}", group.name);
                    panel = panel.child(
                        Button::new(SharedString::from(selector.clone()))
                            .debug_selector(move || selector)
                            .ghost()
                            .small()
                            .icon(if expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .label(label)
                            .aria_expanded(expanded)
                            .on_click(cx.listener(move |colours, _, _, cx| {
                                let group = &mut colours.groups[index];
                                group.expanded = !group.expanded;
                                cx.notify();
                            })),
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
                    .child(Input::new(&self.filter).cleanable(true).aria_label(FILTER)),
            )
            .when(!base.is_empty(), |form| {
                form.child(section("Base colours").children(base))
            })
            .when(!groups.is_empty(), |form| {
                form.child(section("All colours").children(groups))
            })
            .when(!app.is_empty(), |form| {
                form.child(section(APP_GROUP).children(app))
            })
            .when(no_matches, |form| {
                form.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("No matching colours"),
                )
            })
    }
}

/// What a draft writes under `key` for `value`: the colour, or `None` to remove the key of a
/// derived one.
fn colour_entry(key: &str, value: String) -> (String, Option<String>) {
    (key.to_owned(), (!value.is_empty()).then_some(value))
}

fn section(label: &'static str) -> gpui::Stateful<gpui::Div> {
    v_flex()
        .id(label)
        .debug_selector(move || format!("theme-colour-group-{label}"))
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

/// Every registered app colour needs an accessor for its resolved value.
fn resolved_app_colour(key: &str) -> fn(&ThemeColor) -> Hsla {
    panic!("App colour {key:?} has no resolved colour accessor");
}
