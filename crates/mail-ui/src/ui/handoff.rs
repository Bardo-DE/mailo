//! The window's end of the handoff: reading what the running window is asked.
//!
//! What answers from outside is `mail_os::handoff`, and the queue it fills is `crate::handoff`'s;
//! `mailo open` and the intent provider hand a conversation to the window through the same and
//! have no window of their own. This is only the part that draws: it reads the queue on the thread
//! that draws and shows each ask as a click on its row would.

use dioxus::prelude::*;
use mail_ui_kit::space::Handle;
use mail_ui_kit::view::Shell;

/// The queue of asks this window reads, held from the moment the window opens ([`use_queue`]):
/// one closed before it read any, at the damaged settings' question, gives the queue back as it
/// goes, and the next ask opens a window again.
#[derive(Clone)]
struct Queue(std::rc::Rc<std::cell::RefCell<Option<crate::handoff::Reading>>>);

/// Take the queue for this window, where nothing above has, and hear the Dock icon. For the
/// window's root, above anything the person may close it at.
pub(in crate::ui) fn use_queue() {
    use_hook(taken);
}

fn taken() -> Queue {
    if let Some(queue) = try_consume_context::<Queue>() {
        return queue;
    }
    let requests = try_consume_context::<crate::handoff::Requests>();
    // On macOS the Dock icon clicked again reaches the queue through the application delegate. It
    // can only be set on the main thread once winit has made `NSApplication`, which is by the
    // time the window first draws. (URLs the system opens are heard earlier, in `serve`.)
    if let Some(requests) = &requests
        && !requests.hear_reopen()
    {
        log::warn!("the Dock icon is not heard: no application delegate");
    }
    let queue = requests.and_then(|requests| requests.take());
    provide_context(Queue(std::rc::Rc::new(std::cell::RefCell::new(queue))))
}

/// Read what the running window is asked, on the thread that draws: show each ask in this
/// window (`shell`, as a click on its row would), in a Space that shows its account (`spaces`
/// switches to it), do what it asks there, and raise the window with the ask's activation token.
/// Called once, from `App`; a window with no [`Requests`] reads nothing.
///
/// [`Requests`]: crate::handoff::Requests
pub(in crate::ui) fn use_handoff(shell: Signal<Shell>, spaces: Handle) {
    use crate::ui::ask::{self, Window};
    use mail_ui_model::ask::ActivationToken;

    let queue = use_hook(taken);
    let window = ui_blitz::use_window_handle();
    use_future(move || {
        let queue = queue.0.take();
        let window = window.clone();
        async move {
            let Some(mut queue) = queue else {
                return;
            };
            while let Some(open) = queue.recv().await {
                let here = Window { shell, spaces };
                if ask::arrives_first(&*open.ask) {
                    here.arrive(&*open.ask).await;
                }
                ask::run(&*open.ask, here).await;
                if let Some(window) = &window {
                    window.focus_with_token(open.token.map(ActivationToken::into_string));
                }
            }
        }
    });
}
