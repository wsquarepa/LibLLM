//! Step 2: the personas as a single-choice list, with the config's default marked and
//! preselected.

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::PersonaEntry;
use gpui::{
    Context, FocusHandle, Image, Pixels, Role, ScrollHandle, SharedString, div, prelude::*, px,
};
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};

use super::{NewChatWizard, new_chat_persona_selector};
use crate::keyboard::{
    CursorDirection, NEW_CHAT_PERSONAS_CONTEXT, NextItem, PreviousItem, cursor_index,
};
use crate::portrait::portrait;
use crate::theme;

const PORTRAIT_WIDTH: Pixels = px(24.);
const MARK_WIDTH: Pixels = px(16.);
const WITHOUT_LABEL: &str = "No persona";

/// The persona chosen for the new chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersonaPick {
    /// Nothing yet: the personas are still being read, or the default one cannot be used.
    Undecided,
    /// The chat has no persona.
    Without,
    /// The persona with this slug.
    Persona(String),
}

/// What to say when the config's `default_persona` names no stored persona.
pub(crate) fn missing_default_persona(slug: &str) -> String {
    format!(
        "default_persona \"{slug}\" in config.toml names no stored persona; \
         import it or change the setting"
    )
}

/// What the step starts on: the default persona, or none without a default. A default that is
/// missing or unreadable leaves the choice open and says why.
fn preselected(default: Option<&str>, personas: &[PersonaEntry]) -> (PersonaPick, Option<String>) {
    let Some(slug) = default else {
        return (PersonaPick::Without, None);
    };
    match personas.iter().find(|persona| persona.slug == slug) {
        None => (PersonaPick::Undecided, Some(missing_default_persona(slug))),
        Some(PersonaEntry {
            name,
            problem: Some(problem),
            ..
        }) => (
            PersonaPick::Undecided,
            Some(format!(
                "The default persona \"{name}\" cannot be read: {problem}"
            )),
        ),
        Some(_) => (PersonaPick::Persona(slug.to_owned()), None),
    }
}

/// The choices a cursor can reach, in list order: no persona, then each readable one.
fn choices(personas: &[PersonaEntry]) -> Vec<PersonaPick> {
    let readable = personas
        .iter()
        .filter(|persona| persona.problem.is_none())
        .map(|persona| PersonaPick::Persona(persona.slug.clone()));
    std::iter::once(PersonaPick::Without)
        .chain(readable)
        .collect()
}

/// A row of the list. Rows are plain elements, not a virtual list, so every stored persona is
/// laid out; switch to `v_virtual_list` if that ever measures slow.
struct Row<'a> {
    pick: PersonaPick,
    slug: Option<&'a str>,
    name: &'a str,
    problem: Option<&'a str>,
    default: bool,
}

impl Row<'_> {
    fn label(&self) -> String {
        let mut label = self.name.to_owned();
        if self.default {
            label.push_str(", default");
        }
        if self.problem.is_some() {
            label.push_str(", unreadable");
        }
        label
    }
}

pub(super) struct PersonaStep {
    default: Option<String>,
    pick: PersonaPick,
    /// Why the default persona is not preselected, until another choice is made.
    problem: Option<SharedString>,
    pictures: HashMap<String, Arc<Image>>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl PersonaStep {
    pub(super) fn new(default: Option<String>, cx: &mut Context<NewChatWizard>) -> Self {
        Self {
            default,
            pick: PersonaPick::Undecided,
            problem: None,
            pictures: HashMap::new(),
            // GPUI reads the Tab order from a tracked handle, not from the element.
            focus: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn load(
        &mut self,
        personas: &[PersonaEntry],
        pictures: HashMap<String, Arc<Image>>,
    ) {
        let (pick, problem) = preselected(self.default.as_deref(), personas);
        self.pick = pick;
        self.problem = problem.map(Into::into);
        self.pictures = pictures;
    }

    pub(super) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    pub(super) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// The name of the chosen persona, or `None` without one.
    pub(super) fn chosen_name<'a>(&self, personas: &'a [PersonaEntry]) -> Option<&'a str> {
        let PersonaPick::Persona(chosen) = &self.pick else {
            return None;
        };
        personas
            .iter()
            .find(|persona| persona.slug == *chosen)
            .map(|persona| persona.name.as_str())
    }

    fn choose(&mut self, pick: PersonaPick) {
        self.pick = pick;
        self.problem = None;
    }

    fn rows<'a>(&self, personas: &'a [PersonaEntry]) -> Vec<Row<'a>> {
        let without = Row {
            pick: PersonaPick::Without,
            slug: None,
            name: WITHOUT_LABEL,
            problem: None,
            default: false,
        };
        let stored = personas.iter().map(|persona| Row {
            pick: PersonaPick::Persona(persona.slug.clone()),
            slug: Some(&persona.slug),
            name: &persona.name,
            problem: persona.problem.as_deref(),
            default: self.default.as_deref() == Some(persona.slug.as_str()),
        });
        std::iter::once(without).chain(stored).collect()
    }
}

impl NewChatWizard {
    pub fn persona(&self) -> &PersonaPick {
        &self.persona.pick
    }

    /// The picture the persona's row shows. A persona without one draws a monogram.
    pub fn persona_picture(&self, slug: &str) -> Option<&Arc<Image>> {
        self.persona.pictures.get(slug)
    }

    /// The accessible labels of the persona rows, in order.
    pub fn persona_labels(&self) -> Vec<String> {
        self.persona
            .rows(self.personas())
            .iter()
            .map(Row::label)
            .collect()
    }

    /// Moves the choice to the neighbouring row, as arrows do in a radio group.
    fn move_persona(&mut self, direction: CursorDirection, cx: &mut Context<Self>) {
        let choices = choices(self.personas());
        let current = choices.iter().position(|pick| pick == self.persona());
        let Some(index) = cursor_index(current, choices.len(), direction) else {
            return;
        };
        let pick = choices[index].clone();
        let row = self
            .persona
            .rows(self.personas())
            .iter()
            .position(|row| row.pick == pick);
        if let Some(row) = row {
            self.persona.scroll.scroll_to_item(row);
        }
        self.persona.choose(pick);
        cx.notify();
    }

    pub(super) fn persona_body(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rows: Vec<_> = self
            .persona
            .rows(self.personas())
            .into_iter()
            .map(|row| self.persona_row(row, cx))
            .collect();
        v_flex()
            .id("new-chat-personas")
            .key_context(NEW_CHAT_PERSONAS_CONTEXT)
            .track_focus(&self.persona.focus)
            .role(Role::ListBox)
            .aria_label("Persona")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.persona.scroll)
            .gap_1()
            .map(|list| theme::focus_ring(list, false, cx))
            .focus(|style| theme::focus_ring(style, true, cx))
            .on_action(cx.listener(|wizard, _: &PreviousItem, _, cx| {
                wizard.move_persona(CursorDirection::Previous, cx);
            }))
            .on_action(cx.listener(|wizard, _: &NextItem, _, cx| {
                wizard.move_persona(CursorDirection::Next, cx);
            }))
            .children(rows)
    }

    fn persona_row(&self, row: Row<'_>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let selector = new_chat_persona_selector(row.slug);
        let label = row.label();
        let chosen = row.pick == *self.persona();
        let unreadable = row.problem.is_some();
        let picture = row.slug.map(|slug| {
            let picture = self.persona.pictures.get(slug).cloned();
            portrait(row.name, picture, PORTRAIT_WIDTH)
        });
        let muted = cx.theme().muted_foreground;
        let pick = row.pick;
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(chosen)
            .flex_shrink_0()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .when(chosen, |element| element.bg(cx.theme().accent))
            .child(
                div()
                    .w(MARK_WIDTH)
                    .flex_shrink_0()
                    .when(chosen, |mark| mark.child(Icon::new(IconName::Check))),
            )
            .child(div().w(PORTRAIT_WIDTH).flex_shrink_0().children(picture))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(row.name.to_owned()))
                    .children(row.problem.map(|problem| {
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("Cannot be read: {problem}"))
                    })),
            )
            .when(row.default, |element| {
                element.child(div().text_xs().text_color(muted).child("Default"))
            })
            .when(!unreadable, |element| {
                element
                    .cursor_pointer()
                    .hover(|element| element.bg(cx.theme().accent))
                    .on_click(cx.listener(move |wizard, _, window, cx| {
                        wizard.persona.choose(pick.clone());
                        window.focus(&wizard.persona.focus, cx);
                        cx.notify();
                    }))
            })
    }
}

#[cfg(test)]
mod tests {
    use adamantine_app::characters::PersonaEntry;

    use super::{PersonaPick, choices, preselected};

    fn persona(slug: &str, problem: Option<&str>) -> PersonaEntry {
        PersonaEntry {
            slug: slug.to_owned(),
            name: slug.to_uppercase(),
            problem: problem.map(str::to_owned),
        }
    }

    #[test]
    fn only_a_readable_default_is_preselected_and_any_other_default_says_why() {
        let personas = [persona("ada", None), persona("bob", Some("bad text"))];

        assert_eq!(preselected(None, &personas), (PersonaPick::Without, None));
        assert_eq!(
            preselected(Some("ada"), &personas),
            (PersonaPick::Persona("ada".to_owned()), None)
        );
        let (pick, problem) = preselected(Some("bob"), &personas);
        assert_eq!(pick, PersonaPick::Undecided);
        assert_eq!(
            problem.as_deref(),
            Some("The default persona \"BOB\" cannot be read: bad text")
        );
        let (pick, problem) = preselected(Some("ghost"), &personas);
        assert_eq!(pick, PersonaPick::Undecided);
        assert!(problem.is_some_and(|problem| problem.contains("\"ghost\"")));
    }

    #[test]
    fn the_cursor_skips_a_persona_that_cannot_be_read() {
        let personas = [persona("ada", Some("bad text")), persona("bob", None)];

        assert_eq!(
            choices(&personas),
            [PersonaPick::Without, PersonaPick::Persona("bob".to_owned())]
        );
    }
}
