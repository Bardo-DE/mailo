//! The sends that have not gone, as the list says them: on the rows of drafts and the
//! conversations they answer, and over the list for those with no draft, which have no row.

use crate::list::css;
use dioxus::prelude::*;
use mail_core::client::query::{Held, HeldSend, Unsent};
use mail_domain::{DraftId, OutboxId, ThreadId};
use mail_ui_kit::common::classed;
use mail_ui_kit::data::PAGE;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;
use ui_components::components::overlays::inline_banner::InlineBanner;
use ui_components::prelude::*;

/// The send of `draft` that has not gone.
pub(super) fn of_draft(sends: &[HeldSend], draft: DraftId) -> Option<&HeldSend> {
    sends
        .iter()
        .find(|send| matches!(&send.what, Held::Draft { draft: held, .. } if *held == draft))
}

/// The reply to `thread` that has not gone: one that needs the person before one still tried.
pub(super) fn of_thread(sends: &[HeldSend], thread: ThreadId) -> Option<&HeldSend> {
    let answers = |send: &&HeldSend| matches!(&send.what, Held::Draft { thread: Some(held), .. } if *held == thread);
    let needs_person = |send: &&HeldSend| matches!(&send.what, Held::Draft { failed: Some(retry), .. } if !retry.tries_again());
    sends
        .iter()
        .filter(answers)
        .find(needs_person)
        .or_else(|| sends.iter().find(answers))
}

/// The line over the list for a send with no draft that has not gone.
fn line(what: &Held) -> Option<String> {
    Some(match what {
        Held::Draft { .. } => return None,
        Held::Answer { title } => copy::status::answer_not_sent(title),
        Held::Proposal { title } => copy::status::proposal_not_sent(title),
        Held::Redirect { to } => copy::status::redirect_not_sent(to),
    })
}

/// The answers, proposals and redirects of the accounts shown that have not gone, said until they
/// go. Putting the line away leaves them queued, and lasts while the window does.
#[component]
pub(super) fn NotSentYet(shell: Signal<Shell>) -> Element {
    let sends = mail_ui_kit::live::use_live(move || Unsent(shell.read().listing(PAGE).scope));
    let mut put_away = use_signal(Vec::<OutboxId>::new);
    let shown: Vec<(OutboxId, String, Option<String>)> = sends
        .read()
        .value()
        .map_or(&[][..], |sends| sends.as_slice())
        .iter()
        .filter(|send| !put_away.read().contains(&send.id))
        .filter_map(|send| line(&send.what).map(|line| (send.id, line, send.why.clone())))
        .collect();
    let Some((_, newest, why)) = shown.first().cloned() else {
        return rsx! {};
    };
    let text = match shown.len() {
        1 => newest,
        count => copy::status::several_not_sent(count),
    };
    let ids: Vec<OutboxId> = shown.iter().map(|(id, ..)| *id).collect();
    rsx! {
        InlineBanner {
            severity: Severity::Danger,
            text,
            detail: why.map(TextLine::from),
            common: classed(css::list_said),
            onclose: move |()| put_away.write().extend(ids.iter().copied()),
        }
    }
}
