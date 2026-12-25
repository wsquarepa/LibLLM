//! The dialogs of the app that are open, and the one rule about them: nothing beneath the dialog on
//! top takes the focus, so that Escape and Enter always reach that one.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use gpui::{App, EntityId, FocusHandle, Global, Subscription, Window, WindowId};
use gpui_component::WindowExt as _;
use gpui_component::dialog::{Dialog, DialogId};

/// Something a window shows that takes the focus as a whole: a dialog, or the main content.
struct Layer {
    window: WindowId,
    /// `None` for the main content, which lies beneath every dialog.
    dialog: Option<DialogId>,
    /// Contains the focus of everything in the layer.
    focus: FocusHandle,
    /// Gone with what the layer shows, however that went, and `false` as soon as it is closed.
    open: Weak<Cell<bool>>,
    /// What had the focus when the layer was last seen to have it.
    last: Option<FocusHandle>,
    /// What asked for the focus while a dialog lay over the layer. It gets it once none does.
    wanted: Option<FocusHandle>,
    _focus_in: Subscription,
}

impl Layer {
    fn is_open(&self) -> bool {
        self.open.upgrade().is_some_and(|open| open.get())
    }
}

/// The open layers of every window, the lowest first.
#[derive(Default)]
struct Layers(Vec<Layer>);

impl Global for Layers {}

impl Layers {
    /// The open layers of `window`, the highest first.
    fn from_the_top(cx: &mut App, window: WindowId) -> impl Iterator<Item = &mut Layer> {
        let Self(layers) = cx.default_global();
        layers.retain(Layer::is_open);
        layers
            .iter_mut()
            .rev()
            .filter(move |layer| layer.window == window)
    }
}

/// The modal whose dialog was built last, or `None` after another dialog. The dialogs of a window
/// are built from the lowest to the highest before any of them is drawn, so while one is drawn this
/// is about the highest.
#[derive(Default)]
struct TopModal(Cell<Option<EntityId>>);

impl Global for TopModal {}

/// Notes that the dialog being built shows the view `modal`.
pub(crate) fn modal_built(modal: EntityId, cx: &App) {
    cx.global::<TopModal>().0.set(Some(modal));
}

/// Whether another dialog lies over the one that shows the view `modal`, asked while that is drawn.
pub(crate) fn is_covered(modal: EntityId, cx: &App) -> bool {
    cx.global::<TopModal>().0.get() != Some(modal)
}

/// Puts what `focus` contains above every layer there is, for as long as `open` lives and is
/// `true`.
fn add_layer(
    dialog: Option<DialogId>,
    focus: FocusHandle,
    open: &Rc<Cell<bool>>,
    window: &mut Window,
    cx: &mut App,
) {
    let layer = Layer {
        window: window.window_handle().window_id(),
        dialog,
        _focus_in: window.on_focus_in(&focus, cx, keep_focus_on_top),
        focus,
        open: Rc::downgrade(open),
        last: None,
        wanted: None,
    };
    cx.default_global::<Layers>().0.push(layer);
}

/// Declares what `focus` contains the main content of `window`, for as long as the returned flag
/// is kept.
pub(crate) fn lies_beneath_dialogs(
    focus: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> Rc<Cell<bool>> {
    let open = Rc::new(Cell::new(true));
    add_layer(None, focus.clone(), &open, window, cx);
    open
}

/// [`WindowExt::open_dialog`], which every dialog of the app opens with. A `build` that sets
/// [`Dialog::on_close`] closes the dialog there with [`close_dialog`].
pub(crate) fn open_dialog(
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
) -> DialogId {
    cx.default_global::<TopModal>();
    let open = Rc::new(Cell::new(true));
    let shown = open.clone();
    let dialog = window.open_dialog(cx, move |dialog, window, cx| {
        // An inactive window tells of no focus that moves, so it is looked at in every frame too.
        window.defer(cx, keep_focus_on_top);
        cx.global::<TopModal>().0.set(None);
        let closed = shown.clone();
        let dialog = dialog.on_close(move |_, window, cx| {
            closed.set(false);
            give_focus_to_the_top(window, cx);
        });
        build(dialog, window, cx)
    });
    // The toolkit focuses what contains the dialog as it opens it.
    if let Some(focus) = window.focused(cx) {
        add_layer(Some(dialog), focus, &open, window, cx);
    }
    dialog
}

/// Whether `dialog` is on screen, on top or beneath another.
pub(crate) fn is_open(dialog: DialogId, window: &Window, cx: &mut App) -> bool {
    Layers::from_the_top(cx, window.window_handle().window_id())
        .any(|layer| layer.dialog == Some(dialog))
}

/// Whether `dialog` is open with no other over it.
pub(crate) fn is_on_top(dialog: DialogId, window: &Window, cx: &mut App) -> bool {
    top_dialog(window, cx) == Some(dialog)
}

/// Whether a dialog is open and `focus`, which the last frame drew, is in none, nor beneath them in
/// the main content.
pub(crate) fn lies_outside_open_dialogs(
    focus: &FocusHandle,
    window: &Window,
    cx: &mut App,
) -> bool {
    top_dialog(window, cx).is_some()
        && !Layers::from_the_top(cx, window.window_handle().window_id())
            .any(|layer| layer.focus.contains(focus, window))
}

fn top_dialog(window: &Window, cx: &mut App) -> Option<DialogId> {
    Layers::from_the_top(cx, window.window_handle().window_id())
        .next()?
        .dialog
}

/// Closes `dialog`, wherever it lies. Does nothing once it is closed.
pub(crate) fn close_dialog(dialog: DialogId, window: &mut Window, cx: &mut App) {
    window.close_dialog_by_id(dialog, cx);
    forget(window, cx, |layer| layer.dialog == Some(dialog));
}

pub(crate) fn close_top_dialog(window: &mut Window, cx: &mut App) {
    if let Some(dialog) = top_dialog(window, cx) {
        close_dialog(dialog, window, cx);
    }
}

pub(crate) fn close_all_dialogs(window: &mut Window, cx: &mut App) {
    window.close_all_dialogs(cx);
    forget(window, cx, |layer| layer.dialog.is_some());
}

/// Drops the layers of closed dialogs, those `closed` picks, and lets the layer now on top have
/// the focus something in it asked for.
fn forget(window: &mut Window, cx: &mut App, closed: impl Fn(&Layer) -> bool) {
    for layer in Layers::from_the_top(cx, window.window_handle().window_id()) {
        if closed(layer)
            && let Some(open) = layer.open.upgrade()
        {
            open.set(false);
        }
    }
    give_focus_to_the_top(window, cx);
}

fn give_focus_to_the_top(window: &mut Window, cx: &mut App) {
    let top = Layers::from_the_top(cx, window.window_handle().window_id()).next();
    if let Some(wanted) = top.and_then(|layer| layer.wanted.take()) {
        window.focus(&wanted, cx);
    }
}

/// Gives the focus back to the dialog on top when something beneath it took it.
fn keep_focus_on_top(window: &mut Window, cx: &mut App) {
    if let Some(back) = focus_taken_from_top(window, cx) {
        window.focus(&back, cx);
    }
}

/// What had the focus in the dialog on top, when something beneath that has it now, which is noted
/// as wanting it.
fn focus_taken_from_top(window: &Window, cx: &mut App) -> Option<FocusHandle> {
    let focused = window.focused(cx)?;
    let mut layers = Layers::from_the_top(cx, window.window_handle().window_id());
    let top = layers.next()?;
    if top.focus.contains(&focused, window) {
        top.last = Some(focused);
        return None;
    }
    let beneath = layers.find(|layer| layer.focus.contains(&focused, window))?;
    beneath.wanted = Some(focused);
    Some(top.last.as_ref().unwrap_or(&top.focus).clone())
}
