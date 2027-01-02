//! Switching Space: where each Space was left.
//!
//! the UI kit's kit switches (`SpacesHandle::switch`): it remembers where the window is for the Space
//! being left, writes `spaces.json`, cross-fades the frame, and hands back where the Space
//! arrived at was left. This is mailo's side of that: what "where" is ([`recall_of`]), and
//! showing it again ([`restore`]). The Space's accounts follow on their own (`App` copies the
//! current Space's scope into the shell whenever the Spaces change).

use mail_ui_kit::space::Recall;
use mail_ui_kit::view::{PageMenu, Shell};

/// Where `shell` is, as the Space it is showing will remember it.
pub(super) fn recall_of(shell: &Shell) -> Recall {
    Recall {
        place: shell
            .places
            .get(shell.selected)
            .map(|place| place.id.clone()),
        open: shell.opened(),
    }
}

/// Show in `shell` where `recall` says a Space was left.
///
/// A place that no longer exists is the first place: a Space can lose a label while you are
/// elsewhere, and coming back must not show a list that cannot exist. The place is found by its
/// id, so a label called Archive comes back as the label and not as the Archive place. The whole Space is shown: a Space is the only narrowing of accounts there is.
pub(super) fn restore(shell: &mut Shell, recall: &Recall) {
    shell.selected = recall
        .place
        .as_ref()
        .and_then(|id| mail_ui_kit::view::find_place(&shell.places, id))
        .unwrap_or(0);
    // As a click opens it, and nothing of what was read in the Space left.
    match recall.open {
        Some(thread) => shell.open(thread),
        None => shell.close(),
    }
    shell.picked = mail_ui_model::selection::Picked::none();
    // A Select All or End still waiting was asked of the list left, and so was the row gone
    // back from.
    shell.wanted = None;
    shell.rested = None;
    shell.search_for(String::new());
    shell.page_menu = PageMenu::Closed;
    shell.further = None;
}

#[cfg(test)]
mod tests;
