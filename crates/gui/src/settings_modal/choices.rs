//! The selects of Settings and the new-chat wizard: a list of titled values with one chosen.

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, SharedString, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::searchable_list::SearchableListItem;
use gpui_component::select::{SelectEvent, SelectState};

/// With the padding the toolkit puts around an option's content, this makes the option's row
/// 31 px high with its label 8 px in, as the design draws it.
const OPTION_CONTENT_HEIGHT: Pixels = px(24.);
const OPTION_CONTENT_INSET: Pixels = px(1.);

/// Names the title inside the option that `option_selector` names, so headless tests can
/// measure it.
pub fn option_title_selector(option_selector: &str) -> String {
    format!("{option_selector}-title")
}

/// One option of a select. Its row in the open list carries `selector` so headless tests can
/// pick it.
#[derive(Clone)]
pub(crate) struct Choice<V> {
    value: V,
    title: SharedString,
    selector: SharedString,
    /// Drawn in the danger colour: the option overwrites or throws away stored data.
    danger: bool,
}

impl<V> Choice<V> {
    pub(crate) fn new(
        value: V,
        title: impl Into<SharedString>,
        selector: impl Into<SharedString>,
    ) -> Self {
        Self {
            value,
            title: title.into(),
            selector: selector.into(),
            danger: false,
        }
    }

    /// Marks the option as one that overwrites or throws away stored data.
    pub(crate) fn danger(self) -> Self {
        Self {
            danger: true,
            ..self
        }
    }
}

impl<V: Clone + PartialEq + 'static> SearchableListItem for Choice<V> {
    type Value = V;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &V {
        &self.value
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let selector = self.selector.to_string();
        let title_selector = option_title_selector(&selector);
        let danger = self.danger.then(|| cx.theme().danger);
        div()
            .flex()
            .items_center()
            .w_full()
            .h(OPTION_CONTENT_HEIGHT)
            .px(OPTION_CONTENT_INSET)
            .text_base()
            .debug_selector(move || selector)
            .when_some(danger, |option, color| option.text_color(color))
            .child(
                div()
                    .debug_selector(move || title_selector)
                    .min_w_0()
                    .truncate()
                    .child(self.title.clone()),
            )
    }
}

pub(crate) type ChoiceSelect<V> = Entity<SelectState<Vec<Choice<V>>>>;

/// A select over `choices` that reports each value the user confirms to `on_chosen`.
pub(crate) fn choice_select<T: 'static, V: Clone + PartialEq + 'static>(
    choices: Vec<Choice<V>>,
    window: &mut Window,
    cx: &mut Context<T>,
    on_chosen: impl Fn(&mut T, V, &mut Window, &mut Context<T>) + 'static,
) -> (ChoiceSelect<V>, Subscription) {
    let select = cx.new(|cx| SelectState::new(choices, None, window, cx));
    let subscription = cx.subscribe_in(
        &select,
        window,
        move |view, _, event: &SelectEvent<Vec<Choice<V>>>, window, cx| {
            let SelectEvent::Confirm(value) = event;
            if let Some(value) = value {
                on_chosen(view, value.clone(), window, cx);
            }
        },
    );
    (select, subscription)
}

/// Shows `value` as the chosen one, without reporting it as the user's choice.
pub(crate) fn show_choice<V: Clone + PartialEq + 'static>(
    select: &ChoiceSelect<V>,
    value: &V,
    window: &mut Window,
    cx: &mut App,
) {
    select.update(cx, |select, cx| {
        select.set_selected_value(value, window, cx)
    });
}
