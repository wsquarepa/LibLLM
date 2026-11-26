//! The inspector's character and persona pickers.
//!
//! Each picker is a button showing the current choice that opens a menu of the choices. The view
//! owns what it displays and reports the user's pick as a [`RoleEvent`].
//! [`AppView`](crate::app_view::AppView) stores the change and calls [`RolePickers::show`]
//! with what is now on record, so a refused change snaps back.

use adamantine_app::characters::{CharacterEntry, PersonaEntry};
use gpui::{
    AnyElement, Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement, Render, SharedString, Styled, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::button::Button;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Disableable as _, StyledExt as _, v_flex};

pub const ROLE_PICKERS_SELECTOR: &str = "role-pickers";
pub const CHARACTER_PICKER_SELECTOR: &str = "character-picker";
pub const PERSONA_PICKER_SELECTOR: &str = "persona-picker";

const NO_CHOICE: &str = "None";

/// Names a character menu entry (`None` for "no character") so headless tests can click it.
pub fn character_option_selector(slug: Option<&str>) -> String {
    format!("character-option-{}", slug.unwrap_or("none"))
}

/// Names a persona menu entry (`None` for "no persona") so headless tests can click it.
pub fn persona_option_selector(slug: Option<&str>) -> String {
    format!("persona-option-{}", slug.unwrap_or("none"))
}

/// What the user picked. `None` means no character or no persona.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoleEvent {
    Character(Option<String>),
    Persona(Option<String>),
}

/// The character and persona on record for the open session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chosen {
    pub character: Option<String>,
    pub persona: Option<String>,
}

/// What one picker shows and what picking an entry does.
struct Picker {
    title: &'static str,
    id: &'static str,
    selector: &'static str,
    focus: FocusHandle,
    choices: Vec<Choice>,
    selected: Option<String>,
    on_choose: fn(&mut RolePickers, Option<String>, &mut Context<RolePickers>),
}

#[derive(Clone)]
struct Choice {
    slug: Option<String>,
    label: SharedString,
    description: SharedString,
    selector: String,
    /// Why the entry cannot be chosen, when it cannot.
    problem: Option<SharedString>,
}

pub struct RolePickers {
    character_focus: FocusHandle,
    persona_focus: FocusHandle,
    characters: Vec<CharacterEntry>,
    personas: Vec<PersonaEntry>,
    /// `None` while no session is open, which leaves the pickers disabled.
    chosen: Option<Chosen>,
    /// Set when the choices could not be listed, which leaves the pickers disabled.
    unavailable: bool,
    error: Option<SharedString>,
}

impl EventEmitter<RoleEvent> for RolePickers {}

impl RolePickers {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            character_focus: cx.focus_handle(),
            persona_focus: cx.focus_handle(),
            characters: Vec::new(),
            personas: Vec::new(),
            chosen: None,
            unavailable: false,
            error: None,
        }
    }

    /// Puts the keyboard focus on the character picker, which Enter then opens.
    pub fn focus_character(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.character_focus, cx);
    }

    /// Puts the keyboard focus on the persona picker, which Enter then opens.
    pub fn focus_persona(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.persona_focus, cx);
    }

    pub fn character_focused(&self, window: &Window) -> bool {
        self.character_focus.is_focused(window)
    }

    pub fn persona_focused(&self, window: &Window) -> bool {
        self.persona_focus.is_focused(window)
    }

    pub fn characters(&self) -> &[CharacterEntry] {
        &self.characters
    }

    pub fn personas(&self) -> &[PersonaEntry] {
        &self.personas
    }

    /// The character and persona shown as chosen, or `None` when no session is open.
    pub fn chosen(&self) -> Option<&Chosen> {
        self.chosen.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Replaces the choices on offer and what is chosen for the open session.
    pub fn show(
        &mut self,
        characters: Vec<CharacterEntry>,
        personas: Vec<PersonaEntry>,
        chosen: Option<Chosen>,
        cx: &mut Context<Self>,
    ) {
        self.characters = characters;
        self.personas = personas;
        self.chosen = chosen;
        self.unavailable = false;
        self.error = None;
        cx.notify();
    }

    /// Shows the open session's choice with the pickers disabled and `message` saying why the
    /// choices could not be listed.
    pub fn show_unavailable(
        &mut self,
        chosen: Option<Chosen>,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.characters.clear();
        self.personas.clear();
        self.chosen = chosen;
        self.unavailable = true;
        self.error = Some(message.into());
        cx.notify();
    }

    /// Shows why the last change was refused.
    pub fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    fn choose_character(&mut self, slug: Option<String>, cx: &mut Context<Self>) {
        cx.emit(RoleEvent::Character(slug));
    }

    fn choose_persona(&mut self, slug: Option<String>, cx: &mut Context<Self>) {
        cx.emit(RoleEvent::Persona(slug));
    }

    fn character_choices(&self) -> Vec<Choice> {
        choices(
            self.characters.iter().map(|e| {
                (
                    e.slug.as_str(),
                    e.name.as_str(),
                    e.description.as_str(),
                    e.problem.as_deref(),
                )
            }),
            character_option_selector,
        )
    }

    fn persona_choices(&self) -> Vec<Choice> {
        choices(
            self.personas.iter().map(|e| {
                (
                    e.slug.as_str(),
                    e.name.as_str(),
                    e.description.as_str(),
                    e.problem.as_deref(),
                )
            }),
            persona_option_selector,
        )
    }

    /// The choice's label, or the stored slug when the card or persona is no longer stored.
    fn shown_label(choices: &[Choice], selected: Option<&str>) -> SharedString {
        match selected {
            None => NO_CHOICE.into(),
            Some(slug) => choices
                .iter()
                .find(|choice| choice.slug.as_deref() == Some(slug))
                .map_or_else(|| slug.to_owned().into(), |choice| choice.label.clone()),
        }
    }

    fn picker(&self, spec: Picker, cx: &mut Context<Self>) -> AnyElement {
        let Picker {
            title,
            id,
            selector,
            focus,
            choices,
            selected,
            on_choose,
        } = spec;
        let this = cx.entity().downgrade();
        let label = Self::shown_label(&choices, selected.as_deref());
        let menu_choices = choices;
        let menu_selected = selected;
        v_flex()
            .gap_1()
            .child(div().text_sm().font_medium().child(title))
            .child(
                div().debug_selector(|| selector.to_owned()).w_full().child(
                    Button::new(id)
                        .track_focus(&focus)
                        .outline()
                        .w_full()
                        .label(label)
                        .accessibility_label(title)
                        .dropdown_caret(true)
                        .disabled(self.chosen.is_none() || self.unavailable)
                        .dropdown_menu(move |menu, _, _| {
                            menu_choices.iter().fold(menu, |menu, choice| {
                                let this = this.clone();
                                let slug = choice.slug.clone();
                                let row = choice.clone();
                                let unreadable = choice.problem.is_some();
                                menu.item(
                                    PopupMenuItem::element(move |_, cx| {
                                        let muted = cx.theme().muted_foreground;
                                        let row = row.clone();
                                        v_flex()
                                            .debug_selector({
                                                let selector = row.selector.clone();
                                                move || selector
                                            })
                                            .child(row.label.clone())
                                            .when(!row.description.is_empty(), |entry| {
                                                entry.child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(muted)
                                                        .child(row.description.clone()),
                                                )
                                            })
                                            .when_some(row.problem.clone(), |entry, problem| {
                                                entry.child(
                                                    div().text_xs().text_color(muted).child(
                                                        SharedString::from(format!(
                                                            "Unreadable: {problem}"
                                                        )),
                                                    ),
                                                )
                                            })
                                    })
                                    .checked(slug == menu_selected)
                                    .disabled(unreadable)
                                    .on_click(
                                        move |_, _, cx| {
                                            if unreadable {
                                                return;
                                            }
                                            let slug = slug.clone();
                                            this.update(cx, |pickers, cx| {
                                                on_choose(pickers, slug, cx)
                                            })
                                            .ok();
                                        },
                                    ),
                                )
                            })
                        }),
                ),
            )
            .into_any_element()
    }
}

/// `None` first, then one choice per `(slug, name, description, problem)`.
fn choices<'a>(
    entries: impl Iterator<Item = (&'a str, &'a str, &'a str, Option<&'a str>)>,
    selector: fn(Option<&str>) -> String,
) -> Vec<Choice> {
    let none = Choice {
        slug: None,
        label: NO_CHOICE.into(),
        description: SharedString::default(),
        selector: selector(None),
        problem: None,
    };
    std::iter::once(none)
        .chain(entries.map(|(slug, name, description, problem)| Choice {
            slug: Some(slug.to_owned()),
            label: name.to_owned().into(),
            description: description.to_owned().into(),
            selector: selector(Some(slug)),
            problem: problem.map(|problem| problem.to_owned().into()),
        }))
        .collect()
}

impl Render for RolePickers {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen.clone().unwrap_or_default();
        let character = Picker {
            title: "Character",
            id: "character-picker-button",
            selector: CHARACTER_PICKER_SELECTOR,
            focus: self.character_focus.clone(),
            choices: self.character_choices(),
            selected: chosen.character,
            on_choose: Self::choose_character,
        };
        let persona = Picker {
            title: "Persona",
            id: "persona-picker-button",
            selector: PERSONA_PICKER_SELECTOR,
            focus: self.persona_focus.clone(),
            choices: self.persona_choices(),
            selected: chosen.persona,
            on_choose: Self::choose_persona,
        };
        let character = self.picker(character, cx);
        let persona = self.picker(persona, cx);
        let pickers = v_flex()
            .debug_selector(|| ROLE_PICKERS_SELECTOR.to_owned())
            .gap_2()
            .child(character)
            .child(persona);
        match &self.error {
            Some(message) => {
                pickers.child(div().text_color(cx.theme().danger).child(message.clone()))
            }
            None => pickers,
        }
    }
}
