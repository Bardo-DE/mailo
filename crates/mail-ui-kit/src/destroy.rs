//! Delete Forever and Empty Trash in the window: the alert that asks, and what opens it.
//!
//! Empty Trash is offered while Trash or Spam is the place shown (`crate::bin`); Delete
//! Forever wherever a conversation already in one of them is. Every way in (a row's menu, the
//! selection bar, the list bar's Empty button, ⌘K) opens the same alert, which names how many
//! messages go and says it cannot be undone; only its button deletes. Nothing here is on the undo
//! stack, and the toast carries no Undo.

use crate::bin::{Bin, Destroying, Reach, bin_shown, doomed, offered, words};
use crate::motion::destroy_all;
use crate::press::on_primary;
use crate::view::Shell;
use dioxus::prelude::*;
use mail_core::client::{Client, Watch};
use mail_domain::*;
use mail_ui_model::copy;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// How many conversations one page of the Empty count reads.
const PAGE: u32 = 500;

/// Ask about `threads`: those of them with mail in the bin shown or, with no bin shown (a
/// search), in the bin the first of them is in. Nothing opens when none of them has mail there.
///
/// The conversations are read off the thread that draws, and the alert opens when they are.
pub(crate) fn ask_chosen(client: &Client, shell: Signal<Shell>, threads: &[ThreadId]) {
    let shown = bin_shown(&shell.peek());
    let client = client.clone();
    let threads = threads.to_vec();
    opened(
        shell,
        async move { chosen_in(&client, shown, &threads).await },
    );
}

/// What [`ask_chosen`] asks, once read.
async fn chosen_in(
    client: &Client,
    shown: Option<Bin>,
    threads: &[ThreadId],
) -> Option<Destroying> {
    let bin = match shown {
        Some(bin) => bin,
        None => {
            // A conversation that cannot be read has no bin to name.
            let first = client.stored().thread(*threads.first()?).await.ok()?;
            [Bin::Trash, Bin::Spam]
                .into_iter()
                .find(|bin| offered(Some(*bin), &first.summary))?
        }
    };
    let mut chosen: Vec<ThreadId> = Vec::with_capacity(threads.len());
    for thread in threads {
        let loaded = client.stored().thread(*thread).await;
        if loaded.is_ok_and(|loaded| offered(Some(bin), &loaded.summary)) {
            chosen.push(*thread);
        }
    }
    Some(counted(client, bin, Reach::Chosen, chosen).await)
}

/// Ask about everything the bin shown holds, in the accounts in view: Empty Trash.
///
/// The bin is paged through off the thread that draws, and the alert opens when it has been.
pub fn ask_everything(client: &Client, shell: Signal<Shell>) {
    let Some(bin) = bin_shown(&shell.peek()) else {
        return;
    };
    // The whole bin, whatever the quick filter shows of it.
    let (scope, query) = (shell.peek().listed_scope(), shell.peek().whole_query(PAGE));
    let client = client.clone();
    opened(shell, async move {
        everything_in(&client, bin, &scope, query).await
    });
}

/// What [`ask_everything`] asks, once read.
async fn everything_in(
    client: &Client,
    bin: Bin,
    scope: &mail_logic::scope::Scope,
    mut query: Query,
) -> Option<Destroying> {
    let mut threads = Vec::new();
    while let Ok(page) = client
        .stored()
        .threads(scope, &query, jiff::Timestamp::now())
        .await
    {
        threads.extend(page.items.iter().map(|summary| summary.id));
        match page.next {
            Some(next) if !page.items.is_empty() => query.page.after = Some(next),
            _ => break,
        }
    }
    Some(counted(client, bin, Reach::Everything, threads).await)
}

/// Read what `ask` makes of the store, then open the alert on it. An empty bin has nothing to
/// ask about, so nothing opens.
fn opened(mut shell: Signal<Shell>, ask: impl Future<Output = Option<Destroying>> + 'static) {
    spawn(async move {
        if let Some(asking) = ask.await
            && asking.messages > 0
        {
            shell.write().destroying = Some(asking);
        }
    });
}

/// `threads` with the messages each holds in `bin` counted.
async fn counted(client: &Client, bin: Bin, reach: Reach, threads: Vec<ThreadId>) -> Destroying {
    let mut messages = 0;
    for thread in &threads {
        // A conversation that cannot be read holds nothing to count.
        if let Ok(loaded) = client.stored().thread(*thread).await {
            let held = crate::ops::messages_of(client, &loaded.messages).await;
            messages += doomed(&held, bin);
        }
    }
    Destroying {
        bin,
        reach,
        threads,
        messages,
    }
}

/// Close the alert, deleting nothing.
pub fn close(mut shell: Signal<Shell>) {
    shell.write().destroying = None;
}

/// The alert's own button: delete what it named, then close.
fn confirm(shell: Signal<Shell>) {
    let Some(asked) = shell.peek().destroying.clone() else {
        return;
    };
    close(shell);
    let client = crate::live::client();
    destroy_all(&client, shell, &asked.threads);
}

/// The confirmation, the UI kit's critical alert over the window while it is open: its Cancel answers
/// Escape and only its destructive button deletes.
#[component]
pub fn DestroyAlert(shell: Signal<Shell>) -> Element {
    let Some(asked) = shell.read().destroying.clone() else {
        return rsx! {};
    };
    let said = words(&asked);
    rsx! {
        Alert {
            title: said.title,
            message: Some(TextLine::from(said.body)),
            style: AlertStyle::Critical,
            buttons: vec![
                AlertButton::new(
                    said.confirm.clone(),
                    AlertRole::Destructive,
                    EventHandler::new(move |()| confirm(shell)),
                )
                .with_common(Common {
                    aria_label: Some(said.confirm),
                    ..Common::default()
                }),
                AlertButton::new(
                    copy::controls::CANCEL,
                    AlertRole::Cancel,
                    EventHandler::new(move |()| close(shell)),
                ),
            ],
        }
    }
}

/// The list bar's Empty Trash or Empty Spam, while that place is shown; disabled while it holds
/// nothing.
#[component]
pub fn EmptyButton(shell: Signal<Shell>) -> Element {
    // Everything the bin shown holds, a conversation of which is enough to know.
    let all = use_memo(move || {
        let shell = shell.read();
        bin_shown(&shell).map(|_| (shell.listed_scope(), shell.whole_query(1)))
    });
    let holds = use_resource(move || {
        let _ = crate::live::moved_for(Watch::THREADS);
        let all = all();
        let client = crate::live::client();
        async move {
            let (scope, query) = all?;
            let page = client
                .stored()
                .threads(&scope, &query, jiff::Timestamp::now())
                .await;
            // A bin that cannot be read leaves the button to be pressed, which reads it again.
            Some(match page {
                Ok(page) => !page.items.is_empty(),
                Err(_) => true,
            })
        }
    });
    let empty = *holds.read() == Some(Some(false));
    let Some(bin) = bin_shown(&shell.read()) else {
        return rsx! {};
    };
    let name = format!("Empty {}", bin.name());
    rsx! {
        // A plain toolbar icon beside the others; its name is its tip, and it asks before it acts.
        Button {
            bezel: Bezel::Toolbar,
            size: ControlSize::Large,
            image: ImagePosition::Only,
            label: name.clone(),
            icon: Icon::Trash,
            availability: if empty { Availability::Disabled } else { Availability::Enabled },
            title: Some(name.clone()),
            common: Common {
                aria_label: Some(name.clone()),
                ..Common::default()
            },
            onclick: on_primary(move || {
                let client = crate::live::client();
                ask_everything(&client, shell);
            }),
        }
    }
}
