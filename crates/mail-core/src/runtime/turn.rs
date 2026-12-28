//! One sender at a time for an account's outbox, across every process that has the store open.
//!
//! The window, a background `mailo watch` and a `mailo sync` typed in a terminal each empty the
//! outbox, and an entry stays in it until the server has answered. Without a turn, a second one
//! that looks meanwhile sends the same message again.
//!
//! A turn is for one entry: taken before the entry is looked at again, and given back once what
//! the server did is written down. So whoever waits, waits for one message and then finds it gone.
//!
//! It is an advisory lock on an empty file beside the database, which the system gives back when a
//! process ends in any way. The file is never deleted: one made anew at the same path would be
//! another lock.

use crate::runtime::{Logged, RuntimeError};
use mail_domain::AccountId;
use mail_store::Store;
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

/// The right to send an entry of one account's outbox, until it is dropped.
#[derive(Debug)]
pub(crate) struct Turn(std::fs::File);

impl Drop for Turn {
    /// Unlocked by name, not left to the file closing: the lock belongs to the open file, and a
    /// child process being started at this moment holds a copy of it until its own program runs.
    fn drop(&mut self) {
        self.0
            .unlock()
            .or_log("an outbox's turn was not given back");
    }
}

/// Wait for `account`'s turn. `None` when the system gives no lock (a file system that keeps none),
/// which is logged: mail that may be sent twice is better than mail that is never sent.
///
/// # Errors
///
/// [`RuntimeError::Cancelled`] when `cancel` is asked for first.
pub(crate) async fn turn(
    store: &Store,
    account: &AccountId,
    cancel: &CancellationToken,
) -> Result<Option<Turn>, RuntimeError> {
    let path = path(store, account);
    // The wait is the system's, so it has a thread that may block. Left waiting by a cancel, it
    // gives its turn back as soon as it has it.
    let waiting = tokio::task::spawn_blocking(move || {
        let file = open(path)?;
        file.lock()?;
        Ok::<_, std::io::Error>(Turn(file))
    });
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(RuntimeError::Cancelled),
        taken = waiting => Ok(taken
            .unwrap_or_else(|stopped| Err(std::io::Error::other(stopped)))
            .or_log("an outbox's turn could not be taken")),
    }
}

/// `account`'s turn if nobody has it, without waiting for it: for what may only be done while no
/// one is sending. `None` when it is held, and when the system gives no lock, which is logged.
pub(crate) fn free_turn(store: &Store, account: &AccountId) -> Option<Turn> {
    let file = open(path(store, account)).or_log("an outbox's turn could not be opened")?;
    match file.try_lock() {
        Ok(()) => Some(Turn(file)),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(why)) => {
            log::warn!("an outbox's turn could not be taken: {why}");
            None
        }
    }
}

/// The lock file at `path`, made if there is none.
fn open(path: PathBuf) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

/// The database's own name first, so it is plain whose file it is. An account id is safe in a file
/// name ([`AccountId`]).
fn path(store: &Store, account: &AccountId) -> PathBuf {
    let mut path = store.path().as_os_str().to_owned();
    path.push(format!("-sending-{account}"));
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_turn_is_one_senders_until_it_is_given_back_and_each_account_has_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("mail.db")).await.unwrap();
        let (one, other) = (
            AccountId::parse("one").unwrap(),
            AccountId::parse("other").unwrap(),
        );
        let cancel = CancellationToken::new();
        let held = turn(&store, &one, &cancel).await.unwrap();
        assert!(held.is_some());
        assert!(turn(&store, &other, &cancel).await.unwrap().is_some());

        let mut second = std::pin::pin!(turn(&store, &one, &cancel));
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut second)
                .await
                .is_err()
        );
        drop(held);
        assert!(second.await.unwrap().is_some());

        let _held = turn(&store, &one, &cancel).await.unwrap();
        cancel.cancel();
        assert!(matches!(
            turn(&store, &one, &cancel).await,
            Err(RuntimeError::Cancelled)
        ));
    }

    #[tokio::test]
    async fn a_turn_that_is_held_is_not_free() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("mail.db")).await.unwrap();
        let one = AccountId::parse("one").unwrap();
        let held = turn(&store, &one, &CancellationToken::new()).await.unwrap();
        assert!(free_turn(&store, &one).is_none());
        drop(held);
        assert!(free_turn(&store, &one).is_some());
    }
}
