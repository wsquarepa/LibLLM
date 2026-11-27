//! The composer footer's chips: the per-session switches.
//!
//! Each chip shows the current choice and opens a filterable menu of portraits and names. The
//! view owns what it displays and reports the user's pick as a [`ChipEvent`].
//! [`AppView`](crate::app_view::AppView) stores the change and calls [`ComposerChips::show`]
//! with what is now on record, so a refused change snaps back.

use std::collections::HashMap;
use std::sync::Arc;

use adamantine_app::characters::{CharacterEntry, PersonaEntry};
use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle,
    Focusable as _, Image, InteractiveElement as _, IntoElement, ParentElement, Pixels, Render,
    SharedString, Styled, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::Button;
use gpui_component::command::{Command, CommandItem, CommandState};
use gpui_component::input::Escape;
use gpui_component::popover::Popover;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex,
};

use crate::portrait::portrait;

pub const CHARACTER_CHIP_SELECTOR: &str = "character-chip";
pub const PERSONA_CHIP_SELECTOR: &str = "persona-chip";
/// Names the label of the checked row of the open menu.
pub const CHECKED_CHOICE_SELECTOR: &str = "chip-menu-checked-choice";

const NO_CHOICE: &str = "None";
const CHOOSE_CHARACTER_FIRST: &str = "Choose a character first";
const NO_OPEN_CHAT: &str = "No chat is open";
const CHOICES_UNLISTED: &str = "The characters and personas cannot be listed";
const MENU_WIDTH: Pixels = px(280.);
const MENU_LIST_MAX_HEIGHT: Pixels = px(320.);
const MENU_PORTRAIT_WIDTH: Pixels = px(24.);
const CHIP_PORTRAIT_WIDTH: Pixels = px(14.);

/// Names a character menu entry (`None` for "no character") so headless tests can click it.
pub fn character_option_selector(slug: Option<&str>) -> String {
    format!("character-option-{}", slug.unwrap_or("none"))
}

/// Names a persona menu entry (`None` for "no persona") so headless tests can click it.
pub fn persona_option_selector(slug: Option<&str>) -> String {
    format!("persona-option-{}", slug.unwrap_or("none"))
}

/// Names a chip's chevron, which points up while the chip's menu is open.
pub fn chip_chevron_selector(kind: ChipKind, open: bool) -> String {
    let direction = if open { "up" } else { "down" };
    format!("{}-chevron-{direction}", kind.selector())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipKind {
    Character,
    Persona,
}

impl ChipKind {
    const ALL: [ChipKind; 2] = [ChipKind::Character, ChipKind::Persona];

    fn title(self) -> &'static str {
        match self {
            Self::Character => "Character",
            Self::Persona => "Persona",
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Character => CHARACTER_CHIP_SELECTOR,
            Self::Persona => PERSONA_CHIP_SELECTOR,
        }
    }

    fn nothing_chosen(self) -> &'static str {
        match self {
            Self::Character => "No character",
            Self::Persona => "No persona",
        }
    }

    fn filter_placeholder(self) -> &'static str {
        match self {
            Self::Character => "Filter characters",
            Self::Persona => "Filter personas",
        }
    }

    fn option_selector(self, slug: Option<&str>) -> String {
        match self {
            Self::Character => character_option_selector(slug),
            Self::Persona => persona_option_selector(slug),
        }
    }

    fn event(self, slug: Option<String>) -> ChipEvent {
        match self {
            Self::Character => ChipEvent::Character(slug),
            Self::Persona => ChipEvent::Persona(slug),
        }
    }
}

/// What the user picked. `None` means no character or no persona.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChipEvent {
    Character(Option<String>),
    Persona(Option<String>),
}

/// The character and persona on record for the open session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chosen {
    pub character: Option<String>,
    pub persona: Option<String>,
    /// Whether the session is a group chat, which has characters but no single `character`.
    pub group: bool,
}

impl Chosen {
    fn has_character(&self) -> bool {
        self.group || self.character.is_some()
    }

    fn slug(&self, kind: ChipKind) -> Option<&str> {
        match kind {
            ChipKind::Character => self.character.as_deref(),
            ChipKind::Persona => self.persona.as_deref(),
        }
    }
}

/// The stored pictures of the choices, by slug. A choice without one draws a monogram.
#[derive(Default)]
pub struct RolePictures {
    pub characters: HashMap<String, Arc<Image>>,
    pub personas: HashMap<String, Arc<Image>>,
}

#[derive(Clone)]
struct Choice {
    slug: Option<String>,
    label: SharedString,
    picture: Option<Arc<Image>>,
    /// Why the entry cannot be chosen, when it cannot.
    problem: Option<SharedString>,
}

/// The menu on screen. Each opening gets a new list, so its filter starts empty.
struct OpenMenu {
    kind: ChipKind,
    list: Entity<CommandState>,
}

pub struct ComposerChips {
    character_focus: FocusHandle,
    persona_focus: FocusHandle,
    characters: Vec<CharacterEntry>,
    personas: Vec<PersonaEntry>,
    pictures: RolePictures,
    /// `None` while no session is open, which leaves the chips disabled.
    chosen: Option<Chosen>,
    /// Set when the choices could not be listed, which leaves the chips disabled.
    unavailable: bool,
    error: Option<SharedString>,
    menu: Option<OpenMenu>,
}

impl EventEmitter<ChipEvent> for ComposerChips {}

impl ComposerChips {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            character_focus: cx.focus_handle(),
            persona_focus: cx.focus_handle(),
            characters: Vec::new(),
            personas: Vec::new(),
            pictures: RolePictures::default(),
            chosen: None,
            unavailable: false,
            error: None,
            menu: None,
        }
    }

    pub fn chip_focused(&self, kind: ChipKind, window: &Window) -> bool {
        self.focus(kind).is_focused(window)
    }

    /// The chip whose menu is open.
    pub fn open_menu_kind(&self) -> Option<ChipKind> {
        self.menu.as_ref().map(|menu| menu.kind)
    }

    pub fn characters(&self) -> &[CharacterEntry] {
        &self.characters
    }

    pub fn personas(&self) -> &[PersonaEntry] {
        &self.personas
    }

    pub fn picture(&self, kind: ChipKind, slug: &str) -> Option<&Arc<Image>> {
        match kind {
            ChipKind::Character => self.pictures.characters.get(slug),
            ChipKind::Persona => self.pictures.personas.get(slug),
        }
    }

    /// The character and persona shown as chosen, or `None` when no session is open.
    pub fn chosen(&self) -> Option<&Chosen> {
        self.chosen.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The text on a chip: the choice's name, the stored slug when the card or persona is no
    /// longer stored, or why there is nothing to choose.
    pub fn label(&self, kind: ChipKind) -> SharedString {
        if self.needs_character(kind) {
            return CHOOSE_CHARACTER_FIRST.into();
        }
        match self.chosen.as_ref().and_then(|chosen| chosen.slug(kind)) {
            None => kind.nothing_chosen().into(),
            Some(slug) => self
                .choices(kind)
                .into_iter()
                .find(|choice| choice.slug.as_deref() == Some(slug))
                .map_or_else(|| slug.to_owned().into(), |choice| choice.label),
        }
    }

    /// Replaces the choices on offer and what is chosen for the open session.
    pub fn show(
        &mut self,
        characters: Vec<CharacterEntry>,
        personas: Vec<PersonaEntry>,
        pictures: RolePictures,
        chosen: Option<Chosen>,
        cx: &mut Context<Self>,
    ) {
        self.characters = characters;
        self.personas = personas;
        self.pictures = pictures;
        self.chosen = chosen;
        self.unavailable = false;
        self.error = None;
        self.close_disabled_menu();
        cx.notify();
    }

    /// Shows the open session's choice with the chips disabled and `message` saying why the
    /// choices could not be listed.
    pub fn show_unavailable(
        &mut self,
        chosen: Option<Chosen>,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.characters.clear();
        self.personas.clear();
        self.pictures = RolePictures::default();
        self.chosen = chosen;
        self.unavailable = true;
        self.error = Some(message.into());
        self.close_disabled_menu();
        cx.notify();
    }

    /// Shows why the last change was refused.
    pub fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    /// Puts the keyboard focus on a chip and opens its menu. A disabled chip only takes the
    /// focus, and the error is why it is disabled.
    pub fn open_menu(
        &mut self,
        kind: ChipKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        // Focus moves to the menu's filter once the popover opens, and the popover returns it to
        // what holds it now when it closes.
        window.focus(self.focus(kind), cx);
        if let Some(reason) = self.disabled_reason(kind) {
            return Err(reason);
        }
        self.menu = Some(OpenMenu {
            kind,
            list: new_list(window, cx),
        });
        cx.notify();
        Ok(())
    }

    /// Closes the open menu without moving the keyboard focus.
    pub fn dismiss_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    /// Closes the open menu and returns the keyboard focus to its chip.
    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.take() {
            window.focus(self.focus(menu.kind), cx);
            cx.notify();
        }
    }

    /// Follows the popover opening or closing on its own: a click or key press on the chip, or a
    /// click outside the menu.
    fn menu_toggled(
        &mut self,
        kind: ChipKind,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if open {
            let list = new_list(window, cx);
            list.update(cx, |list, cx| list.focus(window, cx));
            self.menu = Some(OpenMenu { kind, list });
        } else if self.open_menu_kind() == Some(kind) {
            self.menu = None;
        }
        cx.notify();
    }

    fn close_disabled_menu(&mut self) {
        if self
            .open_menu_kind()
            .is_some_and(|kind| self.disabled_reason(kind).is_some())
        {
            self.menu = None;
        }
    }

    fn focus(&self, kind: ChipKind) -> &FocusHandle {
        match kind {
            ChipKind::Character => &self.character_focus,
            ChipKind::Persona => &self.persona_focus,
        }
    }

    /// A persona fills nothing without a character.
    fn needs_character(&self, kind: ChipKind) -> bool {
        kind == ChipKind::Persona
            && self
                .chosen
                .as_ref()
                .is_some_and(|chosen| !chosen.has_character())
    }

    fn disabled_reason(&self, kind: ChipKind) -> Option<&'static str> {
        if self.chosen.is_none() {
            Some(NO_OPEN_CHAT)
        } else if self.unavailable {
            Some(CHOICES_UNLISTED)
        } else if self.needs_character(kind) {
            Some(CHOOSE_CHARACTER_FIRST)
        } else {
            None
        }
    }

    /// "None" first, then one choice per stored character or persona.
    fn choices(&self, kind: ChipKind) -> Vec<Choice> {
        let none = Choice {
            slug: None,
            label: NO_CHOICE.into(),
            picture: None,
            problem: None,
        };
        let stored = |slug: &str, name: &str, problem: Option<&str>| Choice {
            slug: Some(slug.to_owned()),
            label: name.to_owned().into(),
            picture: self.picture(kind, slug).cloned(),
            problem: problem.map(|problem| problem.to_owned().into()),
        };
        let entries: Vec<Choice> = match kind {
            ChipKind::Character => self
                .characters
                .iter()
                .map(|e| stored(&e.slug, &e.name, e.problem.as_deref()))
                .collect(),
            ChipKind::Persona => self
                .personas
                .iter()
                .map(|e| stored(&e.slug, &e.name, e.problem.as_deref()))
                .collect(),
        };
        std::iter::once(none).chain(entries).collect()
    }

    /// Reports the choice in row `row` of the unfiltered menu and closes the menu.
    fn choose(&mut self, kind: ChipKind, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choice) = self.choices(kind).into_iter().nth(row) else {
            return;
        };
        if choice.problem.is_some() {
            return;
        }
        self.close_menu(window, cx);
        cx.emit(kind.event(choice.slug));
    }

    fn chip(&self, kind: ChipKind, cx: &mut Context<Self>) -> AnyElement {
        let menu = self.menu.as_ref().filter(|menu| menu.kind == kind);
        let open = menu.is_some();
        let disabled = self.disabled_reason(kind).is_some();
        let label = self.label(kind);
        let chosen = self
            .chosen
            .as_ref()
            .and_then(|chosen| chosen.slug(kind))
            .filter(|_| !self.needs_character(kind));
        let chevron = if open {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        };
        let button = Button::new(kind.selector())
            .track_focus(self.focus(kind))
            .outline()
            .small()
            .accessibility_label(format!("{}: {label}", kind.title()))
            .aria_expanded(open)
            .disabled(disabled)
            .when_some(chosen, |button, slug| {
                button.child(portrait(
                    &label,
                    self.picture(kind, slug).cloned(),
                    CHIP_PORTRAIT_WIDTH,
                ))
            })
            .child(label.clone())
            .child(
                div()
                    .debug_selector(move || chip_chevron_selector(kind, open))
                    .child(Icon::new(chevron).xsmall()),
            );
        let chip = div().debug_selector(move || kind.selector().to_owned());
        // A popover opens on any press of its trigger, so a disabled chip has none.
        if disabled {
            return chip.child(button).into_any_element();
        }

        let this = cx.entity().downgrade();
        let popover = Popover::new(("composer-chip-menu", kind as usize))
            .anchor(Anchor::BottomLeft)
            .p_0()
            .open(open)
            .on_open_change({
                let this = this.clone();
                move |open, window, cx| {
                    this.update(cx, |chips, cx| {
                        chips.menu_toggled(kind, *open, window, cx);
                    })
                    .ok();
                }
            })
            .trigger(button);
        let Some(menu) = menu else {
            return chip.child(popover).into_any_element();
        };
        let list = menu.list.clone();
        let choices = self.choices(kind);
        let selected = self
            .chosen
            .as_ref()
            .and_then(|chosen| chosen.slug(kind))
            .map(str::to_owned);
        chip.child(
            popover
                .track_focus(&list.focus_handle(cx))
                .content(move |_, _, _| {
                    menu_content(kind, &list, &choices, selected.as_deref(), this.clone())
                }),
        )
        .into_any_element()
    }
}

/// A list with nothing highlighted, so that Enter pressed right after opening a menu changes
/// nothing.
fn new_list(window: &mut Window, cx: &mut App) -> Entity<CommandState> {
    let list = cx.new(|cx| CommandState::new(window, cx));
    list.update(cx, |list, cx| list.set_selected_index(None, window, cx));
    list
}

fn menu_content(
    kind: ChipKind,
    list: &Entity<CommandState>,
    choices: &[Choice],
    selected: Option<&str>,
    chips: WeakEntity<ComposerChips>,
) -> impl IntoElement + use<> {
    let items = choices
        .iter()
        .map(|choice| menu_item(kind, choice.clone(), choice.slug.as_deref() == selected));
    let confirmed = chips.clone();
    div()
        .w(MENU_WIDTH)
        // The filter field and the chat would otherwise take Escape: the first to clear its
        // text, the second to stop the reply.
        .capture_action(move |_: &Escape, window, cx| {
            cx.stop_propagation();
            chips
                .update(cx, |chips, cx| chips.close_menu(window, cx))
                .ok();
        })
        .child(
            Command::new(list)
                .placeholder(kind.filter_placeholder())
                .max_h(MENU_LIST_MAX_HEIGHT)
                .items(items)
                .on_confirm(move |index, window, cx| {
                    confirmed
                        .update(cx, |chips, cx| chips.choose(kind, index.row, window, cx))
                        .ok();
                }),
        )
}

fn menu_item(kind: ChipKind, choice: Choice, checked: bool) -> CommandItem {
    CommandItem::new()
        .label(choice.label.clone())
        .checked(checked)
        .disabled(choice.problem.is_some())
        .child(move |_, cx| {
            let choice = choice.clone();
            let selector = kind.option_selector(choice.slug.as_deref());
            let picture = match &choice.slug {
                Some(_) => portrait(&choice.label, choice.picture, MENU_PORTRAIT_WIDTH),
                None => div().w(MENU_PORTRAIT_WIDTH).flex_shrink_0(),
            };
            h_flex()
                .debug_selector(move || selector)
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(picture)
                .child(
                    v_flex()
                        .min_w_0()
                        .child(
                            div()
                                .when(checked, |name| {
                                    name.debug_selector(|| CHECKED_CHOICE_SELECTOR.to_owned())
                                })
                                .child(choice.label),
                        )
                        .when_some(choice.problem, |entry, problem| {
                            entry.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(SharedString::from(format!("Unreadable: {problem}"))),
                            )
                        }),
                )
        })
}

impl Render for ComposerChips {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chips = ChipKind::ALL.map(|kind| self.chip(kind, cx));
        v_flex()
            .gap_1()
            .child(h_flex().flex_wrap().gap_2().children(chips))
            .when_some(self.error.clone(), |footer, message| {
                footer.child(div().text_xs().text_color(cx.theme().danger).child(message))
            })
    }
}
