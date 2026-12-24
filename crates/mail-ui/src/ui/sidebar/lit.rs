//! How a sidebar row shows a dragged conversation: outlined while it could land there, lit
//! while the pointer is over it. Places and folders keep their own record of the drag, but both
//! read it through this one rule.

use ui_components::base::vocab::DropState;

/// Whether the conversation being dragged could be let go on a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Landing {
    Possible,
    Impossible,
}

/// Whether the pointer is over a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Under {
    Yes,
    No,
}

/// The row's drop state: idle unless the drag could land here, then lit if the pointer is over it
/// and only outlined if not.
pub(super) fn lit(landing: Landing, under: Under) -> DropState {
    match (landing, under) {
        (Landing::Impossible, _) => DropState::Idle,
        (Landing::Possible, Under::Yes) => DropState::Target,
        (Landing::Possible, Under::No) => DropState::Accepts,
    }
}
