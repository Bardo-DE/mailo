//! Which accounts a press of Sync, and the line under the list's title, are about.

use crate::view::Shell;
use mail_domain::AccountId;
use std::collections::BTreeSet;

/// The accounts in the Space's `scope` that have something to fetch.
///
/// Only accounts in `with_links` can be fetched, which leaves out the one that keeps its mail
/// on this computer.
pub(super) fn in_scope(
    with_links: &BTreeSet<AccountId>,
    scope: &crate::space::Scope,
) -> Vec<AccountId> {
    scope.kept(with_links.iter())
}

/// [`in_scope`] for what the window is showing.
pub(super) fn in_view(with_links: &BTreeSet<AccountId>, shell: &Shell) -> Vec<AccountId> {
    in_scope(with_links, shell.shown.space())
}

#[cfg(test)]
mod tests;
