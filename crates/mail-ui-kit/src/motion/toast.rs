//! The window's toast host: what its buttons do.
//!
//! Every toast is the UI kit's, through the window root's host: an undo, plain words, and the one
//! action that is not an undo (leaving a mailing list offers to archive what it already sent;
//! blocking a sender offers to take the block back; a sign-in in the browser that did not work
//! offers to try again; a rule or a key deleted in Settings offers to put it back). The handlers belong to the scope that made
//! them and must outlive the toast, which is why this component, mounted as long as the list,
//! makes them.

use super::{Follow, Toasts, motion, undo_by};
use crate::view::Shell;
use dioxus::prelude::*;
use mail_logic::undo::UndoHandle;
use ui_components::prelude::*;
use ui_components::stack::toast_hub::UndoToken;

#[component]
pub fn Toast(shell: Signal<Shell>) -> Element {
    let Some(state) = motion() else {
        return rsx! {};
    };
    let hub = use_toasts();
    use_hook(move || {
        let client = crate::live::client();
        let on_undo = EventHandler::new(move |token: UndoToken| {
            let client = client.clone();
            spawn(async move {
                undo_by(&client, shell, Some(state), UndoHandle(token.0)).await;
            });
        });
        let on_deed = EventHandler::new(move |()| {
            let mut said = state.toast;
            let offered = said.peek().clone();
            said.set(None);
            if let Some(Follow::Do(deed)) = offered.map(|said| said.follow) {
                let client = crate::live::client();
                deed.press(&client, shell);
            }
        });
        let on_restore = EventHandler::new(move |()| {
            let mut said = state.toast;
            let offered = said.peek().clone();
            said.set(None);
            if let Some(Follow::Restore(restore)) = offered.map(|said| said.follow) {
                let client = crate::live::client();
                spawn(async move {
                    if let Err(why) = restore.put_back(&client).await {
                        super::tell(why, Follow::Nothing);
                    }
                });
            }
        });
        let on_unblock = EventHandler::new(move |()| {
            let mut said = state.toast;
            let offered = said.peek().clone();
            said.set(None);
            if let Some(Follow::Unblock { rule, undo }) = offered.map(|said| said.follow) {
                let client = crate::live::client();
                spawn(async move {
                    if let Some(rule) = rule
                        && let Err(why) = client.rules_manage().delete(&rule).await
                    {
                        super::tell(super::not_put_back(why), Follow::Nothing);
                        return;
                    }
                    if let Some(handle) = undo {
                        undo_by(&client, shell, Some(state), handle).await;
                    }
                });
            }
        });
        let mut toasts = state.toasts;
        toasts.set(Some(Toasts {
            hub,
            on_undo,
            on_deed,
            on_restore,
            on_unblock,
        }));
    });
    rsx! {}
}
