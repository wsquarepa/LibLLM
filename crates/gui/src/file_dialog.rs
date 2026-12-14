//! What the platform's file dialogs answered: a choice, a cancel, or a failure to open.

use std::future::Future;

use gpui::{Context, Window};

/// The answer of the file dialog behind `dialog`: what was chosen, `None` when the user closed it,
/// and an error when it could not open or its answer never arrived.
pub(crate) async fn answer<T, E>(
    dialog: impl Future<Output = Result<anyhow::Result<Option<T>>, E>>,
) -> anyhow::Result<Option<T>>
where
    anyhow::Error: From<E>,
{
    dialog.await?
}

/// Waits for the file dialog behind `dialog`, then runs `chosen` on the view with what was
/// chosen, or `failed` with why the dialog gave no answer. A dialog the user closed does nothing,
/// as does one that answers after the window is gone.
pub(crate) fn after_dialog<V: 'static, T: 'static, E: 'static>(
    dialog: impl Future<Output = Result<anyhow::Result<Option<T>>, E>> + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
    failed: impl FnOnce(&mut V, anyhow::Error, &mut Window, &mut Context<V>) + 'static,
    chosen: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) where
    anyhow::Error: From<E>,
{
    cx.spawn_in(window, async move |this, cx| {
        let answered = answer(dialog).await;
        this.update_in(cx, |view, window, cx| match answered {
            Ok(Some(value)) => chosen(view, value, window, cx),
            Ok(None) => {}
            Err(error) => failed(view, error, window, cx),
        })
        .ok();
    })
    .detach();
}
