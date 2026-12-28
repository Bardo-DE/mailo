//! Mail on its way out, for a program about to end: what has not left, letting it leave now, and
//! how each message came out.

use crate::client::{CallError, Client};
use jiff::Timestamp;
use mail_domain::{AccountId, DraftId, SendState};
use mail_logic::fetch::Link;
use mail_store::account::Syncing;
use std::collections::BTreeSet;

/// Where a message handed to the outbox stands, to one waiting for it to leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Departure {
    /// Due, or in its Undo wait: not yet being sent.
    Due,
    /// Being sent now.
    Sending,
    /// Nothing more is to leave: it was sent, taken back or deleted.
    Left,
    /// It will not leave as things are: it failed, or its account cannot reach its server.
    Stuck,
}

/// Whether an account at `link` is waiting out a failure or for the person, so that what waits
/// in its outbox does not go now.
fn held_up(link: &Link) -> bool {
    match link {
        Link::Syncing { after, .. } => held_up(after),
        Link::Waiting { .. }
        | Link::NeedsSignIn { .. }
        | Link::NeedsAllow { .. }
        | Link::Broken { .. } => true,
        Link::Fresh | Link::Current { .. } => false,
    }
}

/// Where a draft in `state` stands (`None`: there is no draft), its account `held` or not.
fn departure(state: Option<&SendState>, held: bool) -> Departure {
    match state {
        Some(SendState::Queued) if held => Departure::Stuck,
        Some(SendState::Queued) => Departure::Due,
        Some(SendState::Sending) => Departure::Sending,
        Some(SendState::Failed { .. }) => Departure::Stuck,
        // One held for a later time is not waiting to leave now.
        None | Some(SendState::Editing | SendState::Scheduled { .. } | SendState::Sent { .. }) => {
            Departure::Left
        }
    }
}

impl Client {
    /// The accounts whose outbox does not go now. None before this client fetches.
    fn held_up_accounts(&self) -> BTreeSet<AccountId> {
        self.fetched().map_or_else(BTreeSet::new, |fetched| {
            fetched
                .borrow()
                .links
                .iter()
                .filter(|(_, link)| held_up(link))
                .map(|(account, _)| account.clone())
                .collect()
        })
    }

    /// The drafts of every account that are on their way out now: in their Undo wait, due, or
    /// being sent. Not those held for later, those waiting to be tried again, or those of a paused
    /// account or one that cannot reach its server.
    pub async fn leaving(&self) -> Result<Vec<DraftId>, CallError> {
        let held = self.held_up_accounts();
        self.on_runtime(async move |client| {
            let mut read = client.store().read().await?;
            let mut leaving = Vec::new();
            for account in mail_store::account::list(&mut read).await? {
                if account.syncing == Syncing::Paused {
                    continue;
                }
                let held = held.contains(&account.id);
                for draft in crate::read::drafts(&mut read, &account.id).await? {
                    if matches!(
                        departure(Some(&draft.state), held),
                        Departure::Due | Departure::Sending
                    ) {
                        leaving.push(draft.id);
                    }
                }
            }
            Ok(leaving)
        })
        .await
    }

    /// Where each of `drafts` stands now.
    pub async fn departures(&self, drafts: &[DraftId]) -> Result<Vec<Departure>, CallError> {
        let held = self.held_up_accounts();
        let drafts = drafts.to_vec();
        self.on_runtime(async move |client| {
            let mut read = client.store().read().await?;
            let mut stand = Vec::with_capacity(drafts.len());
            for id in drafts {
                let draft = crate::read::draft(&mut read, id).await?;
                let held = draft
                    .as_ref()
                    .is_some_and(|draft| held.contains(&draft.account));
                stand.push(departure(draft.as_ref().map(|draft| &draft.state), held));
            }
            Ok(stand)
        })
        .await
    }

    /// End the Undo wait of each of `drafts`: its submission is due at `now`.
    pub async fn leave_now(&self, drafts: &[DraftId], now: Timestamp) -> Result<(), CallError> {
        let drafts = drafts.to_vec();
        self.on_runtime(async move |client| {
            let mut write = client.store().write().await?;
            for draft in drafts {
                mail_store::outbox::hasten_send(&mut write, draft, now).await?;
            }
            write.commit().await?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_logic::fetch::{First, Live};

    #[test]
    fn only_what_goes_now_is_leaving() {
        let at = Timestamp::from_second(1_000).unwrap();
        // (state, its account held up, where it stands)
        let cases = [
            (Some(SendState::Queued), false, Departure::Due),
            (Some(SendState::Sending), false, Departure::Sending),
            // Already on the wire, whatever the last pass said.
            (Some(SendState::Sending), true, Departure::Sending),
            // Offline, or waiting for a sign-in.
            (Some(SendState::Queued), true, Departure::Stuck),
            (Some(SendState::Scheduled { at }), false, Departure::Left),
            (Some(SendState::Editing), false, Departure::Left),
            (None, false, Departure::Left),
        ];
        for (state, held, want) in cases {
            assert_eq!(departure(state.as_ref(), held), want, "{state:?} {held}");
        }
    }

    #[test]
    fn an_account_retrying_after_a_failure_is_still_held_up() {
        let fine = Link::Current {
            at: Timestamp::from_second(1_000).unwrap(),
            trouble: Vec::new(),
            live: Live::Polling,
        };
        let refused = Link::NeedsSignIn {
            why: "no".to_owned(),
            first: First::No,
        };
        assert!(!held_up(&fine));
        assert!(!held_up(&Link::Fresh));
        assert!(held_up(&refused));
    }
}
