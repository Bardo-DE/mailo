//! When the outbox is looked at: something in it comes due with nothing else to start a pass, a
//! send queued for later or held for Undo above all.
//!
//! The scheduler looks ([`Scheduler::look_at_outbox`]) and says when the next thing it found comes
//! due; [`knock`] asks it to look again then, and whenever the outbox changes, in this process or
//! in another one that is heard ([`Store::hear_others`]). So a window and a `mailo watch` send at
//! the same moment, whatever each account's interval and whether or not its server pushes.

use super::{MANUALLY, Note, Scheduler, tell};
use crate::runtime::Logged as _;
use crate::runtime::fetch::{Event, Link, Trigger};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_net::time::Clock;
use mail_store::{Areas, Store, StoreError, Topics};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;

/// The longest the outbox is left unread while nothing in it is due.
const AT_MOST: Duration = Duration::from_secs(60);

/// How soon what came due while its account was fetching is asked for again: that pass began
/// before it was due, so it may have gone by the outbox already.
const AGAIN: Duration = Duration::from_secs(1);

/// What the scheduler remembers of the outbox.
pub(super) struct Outbox {
    /// Per account, the moment up to which what is due has been asked for.
    asked: BTreeMap<AccountId, Timestamp>,
    /// When to look next.
    next: watch::Sender<Timestamp>,
}

impl Outbox {
    pub fn new(now: Timestamp) -> Self {
        Outbox {
            asked: BTreeMap::new(),
            next: watch::Sender::new(now),
        }
    }

    /// When to look next, as it moves.
    pub fn next(&self) -> watch::Receiver<Timestamp> {
        self.next.subscribe()
    }

    /// The account is gone.
    pub fn forget(&mut self, account: &AccountId) {
        self.asked.remove(account);
    }
}

/// Ask for a look when `next` comes and each time the outbox changes. Never ends by itself.
pub(super) async fn knock(
    clock: Clock,
    mut changes: broadcast::Receiver<Topics>,
    mut next: watch::Receiver<Timestamp>,
    tx: UnboundedSender<Note>,
) {
    loop {
        let at = *next.borrow_and_update();
        tokio::select! {
            () = clock.sleep_until(at) => {}
            () = outbox_changed(&mut changes) => {}
            moved = next.changed() => match moved {
                Ok(()) => continue,
                // The scheduler ended.
                Err(_) => return,
            },
        }
        tell(&tx, Note::Outbox);
        // One look for each ask: when to look after it is what that look says, not the past.
        if next.changed().await.is_err() {
            return;
        }
    }
}

/// Resolves once a commit has touched the outbox, or may have.
async fn outbox_changed(changes: &mut broadcast::Receiver<Topics>) {
    loop {
        match changes.recv().await {
            Ok(topics) if topics.areas.contains(Areas::OUTBOX) => return,
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => return,
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}

impl Scheduler {
    /// Ask each account with something in its outbox that has come due for a pass, and settle
    /// when to look next. First, what a process that ended mid-send left is settled, whichever
    /// account it is of and whether or not that account is fetched now.
    ///
    /// What was due before an account was first seen goes with the pass every account begins with;
    /// one checked only by hand has no such pass, and is asked for one here.
    pub(super) async fn look_at_outbox(&mut self) {
        let now = self.host.clock().now();
        crate::runtime::sending::recover(&self.store, now)
            .await
            .or_log("what an earlier run was sending could not be settled");
        let mut wake = now + AT_MOST;
        let known: Vec<AccountId> = self.links.keys().cloned().collect();
        for account in known {
            // An outbox that cannot be read now is said, and read again on the next look.
            let next = self
                .came_due(&account, now)
                .await
                .or_log("the outbox could not be read")
                .flatten();
            wake = next.map_or(wake, |at| wake.min(at));
        }
        self.outbox.next.send_replace(wake);
    }

    /// Ask `account` for a pass when something of its has come due by `now` that was not asked
    /// for, and say when to look at it next, if anything is waiting.
    async fn came_due(
        &mut self,
        account: &AccountId,
        now: Timestamp,
    ) -> Result<Option<Timestamp>, StoreError> {
        let Some(after) = self.outbox.asked.get(account).copied() else {
            let waiting =
                self.every(account) == MANUALLY && any_due(&self.store, account, now).await?;
            self.outbox.asked.insert(account.clone(), now);
            if waiting {
                self.handle(account.clone(), Event::Start(Trigger::Due));
            }
            return next_fresh(&self.store, account, now).await;
        };
        match next_fresh(&self.store, account, after).await? {
            Some(due) if due <= now => {
                if self.links.get(account).is_none_or(Link::is_busy) {
                    return Ok(Some(now + AGAIN));
                }
                self.outbox.asked.insert(account.clone(), due);
                self.handle(account.clone(), Event::Start(Trigger::Due));
                next_fresh(&self.store, account, due).await
            }
            later => Ok(later),
        }
    }
}

/// When the first entry of `account` never yet tried comes due after `after`.
async fn next_fresh(
    store: &Store,
    account: &AccountId,
    after: Timestamp,
) -> Result<Option<Timestamp>, StoreError> {
    let mut read = store.read().await?;
    mail_store::outbox::next_fresh(&mut read, account, after).await
}

/// Whether anything of `account`'s waits to go by `now`, tried before or not.
async fn any_due(store: &Store, account: &AccountId, now: Timestamp) -> Result<bool, StoreError> {
    let mut read = store.read().await?;
    Ok(!mail_store::outbox::due(&mut read, account, now)
        .await?
        .is_empty())
}
