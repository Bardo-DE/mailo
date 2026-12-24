//! What `mailo watch` does as the session's member, beyond fetching: it keeps the unread count on
//! the launcher, with the window open or closed.
//!
//! The count is every account's unread conversations (`launcher::unread` over no scope, in the
//! places `notifications.badge` says), the same question the window asks for the Space it shows.
//! The window, where there is a watch running, leaves the launcher to this task
//! (`ui::launch::native`), because a dock forgets a count when its sender leaves the bus: a
//! window that closed would take the badge with it while the mail stayed unread.
//!
//! Read when the store is written to. The store is shared by the watch, the window and the command
//! line, and what changes the count is any of them reading or archiving a message, each of which
//! is a commit; the store says when this process commits one (`Store::subscribe`), so the count
//! is read then, at most once every [`EVERY`], and not at all while nothing is written. A write
//! made by another process is not heard: its effect is read at the next [`REPEAT`]. The count is
//! read and said again every [`REPEAT`] even when nothing was written, so a dock that started
//! after mailo, or restarted, learns it within that time.

use jiff::Timestamp;
use mail_core::client::query::Counts;
use mail_core::client::{ClientError, Query as _};
use mail_core::{Store, Topics};
use mail_logic::scope::Scope;
use mail_os::launcher::{Badge, Unread};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::{self, error::TryRecvError};

/// How often the count is read at most.
pub const EVERY: Duration = Duration::from_secs(2);

/// How long a count that has not changed goes unsaid, and the longest the store is left unread.
pub const REPEAT: Duration = Duration::from_secs(60);

/// Whether a count read now is worth saying.
#[derive(Debug, Default)]
pub struct Beat {
    said: Option<(Unread, Instant)>,
}

impl Beat {
    /// Yes when it differs from the last said, or the last said is [`REPEAT`] old. Remembers that
    /// it was said when it answers yes.
    pub fn due(&mut self, now: Instant, count: Unread) -> bool {
        let due = match self.said {
            Some((last, at)) => last != count || now.duration_since(at) >= REPEAT,
            None => true,
        };
        if due {
            self.said = Some((count, now));
        }
        due
    }
}

/// Keep this platform's launcher showing the unread count, for as long as the process runs. `None`
/// when the platform has no launcher to tell. For `mailo watch`, which has no window of its own.
///
/// `None` on macOS too: the Dock tile is mailo.app's own, which no other process can badge, and
/// the app keeps its count itself while it runs, with a window open or not (`ui::launch::native`).
pub fn keep_the_launchers_badge(store: Arc<Store>) -> Option<tokio::task::JoinHandle<()>> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let launcher = mail_os::launcher::platform(mail_os::process::runtime().handle())?;
    Some(keep_the_badge(store, launcher.0, EVERY))
}

/// Wait until a commit is heard on `written`, or `within` passes, and take every commit heard by
/// then as one. A receiver that fell behind has heard of a write too.
async fn wait_for_write(written: &mut broadcast::Receiver<Topics>, within: Duration) {
    if let Ok(Err(broadcast::error::RecvError::Closed)) =
        tokio::time::timeout(within, written.recv()).await
    {
        // No sender is left to say anything, so the wait is the whole of `within`.
        tokio::time::sleep(within).await;
    }
    while !matches!(
        written.try_recv(),
        Err(TryRecvError::Empty | TryRecvError::Closed)
    ) {}
}

/// Read the count when `store` has been written to, by this process or another, at most every
/// `every`, and tell
/// `badge` when it is due, on a task of the process's runtime, for as long as the process runs.
/// With nothing written, read it every [`REPEAT`]. A read that fails (the database is busy, or
/// gone) is skipped: the next one says it.
pub fn keep_the_badge(
    store: Arc<Store>,
    badge: Arc<dyn Badge>,
    every: Duration,
) -> tokio::task::JoinHandle<()> {
    let mut written = store.subscribe();
    mail_os::process::runtime().spawn(async move {
        let _hearing = store.hear_others().await;
        let mut beat = Beat::default();
        loop {
            if let Ok(count) = unread(
                &store,
                &Scope::All,
                jiff::Timestamp::now(),
                mail_ui_model::settings::badge_places(),
            )
            .await
                && beat.due(Instant::now(), count)
            {
                badge.show(count);
            }
            tokio::time::sleep(every).await;
            // A write heard while sleeping is here already. Writes heard together are one read.
            wait_for_write(&mut written, REPEAT.saturating_sub(every)).await;
        }
    })
}

/// [`keep_the_badge`] for a badge already found, over the store the app opened: what the macOS
/// app keeps its Dock tile with.
pub fn keep_the_badge_over(store: Arc<Store>, badge: Arc<dyn Badge>) {
    drop(keep_the_badge(store, badge, EVERY));
}

/// The filter the launcher counts with: [`mail_os::launcher::filter_over`] over the mailboxes
/// the accounts' servers list as followed, when `places` counts them.
pub async fn filter(
    store: &Store,
    scope: &Scope,
    now: Timestamp,
    places: mail_logic::notify::Places,
) -> Result<mail_domain::Filter, ClientError> {
    let followed = match places {
        mail_logic::notify::Places::Inbox => Vec::new(),
        mail_logic::notify::Places::Followed => followed_folders(store, now).await?,
    };
    Ok(mail_os::launcher::filter_over(&followed, scope, places))
}

/// The mailboxes the accounts' servers list as followed ([`mail_logic::accounts::followed`]).
async fn followed_folders(
    store: &Store,
    now: Timestamp,
) -> Result<Vec<mail_domain::MailboxRef>, ClientError> {
    use mail_core::client::query::{Accounts, Mailboxes};
    let mut read = store.read().await?;
    let accounts = Accounts.run(&mut read, now).await?;
    let folders: Vec<mail_domain::Folder> = accounts
        .into_iter()
        .flat_map(|account| match account.mailboxes {
            Mailboxes::Many { folders, .. } => folders,
            Mailboxes::One { .. } => Vec::new(),
        })
        .collect();
    Ok(mail_logic::accounts::followed(&folders))
}

/// Count them, as `places` says. One indexed query, made off the thread that draws.
pub async fn unread(
    store: &Store,
    scope: &Scope,
    now: Timestamp,
    places: mail_logic::notify::Places,
) -> Result<Unread, ClientError> {
    let wanted = filter(store, scope, now, places).await?;
    let mut read = store.read().await?;
    let counted = Counts(vec![wanted.clone()]).run(&mut read, now).await?;
    Counts::of(&counted, &wanted).map(Unread).ok_or_else(|| {
        ClientError::Store("the unread conversations could not be counted".to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_is_said_when_it_changes_and_now_and_then_when_it_does_not() {
        let t0 = Instant::now();
        let mut beat = Beat::default();
        let after = |s: u64| t0 + Duration::from_secs(s);
        let steps: &[(&str, u64, u64, bool)] = &[
            ("the first count", 0, 3, true),
            ("the same count soon after", 2, 3, false),
            ("a change", 4, 4, true),
            ("the same, still within the repeat", 62, 4, false),
            ("the same, past the repeat", 64, 4, true),
            ("down to none", 66, 0, true),
        ];
        for &(name, at, count, expect) in steps {
            assert_eq!(beat.due(after(at), Unread(count)), expect, "{name}");
        }
    }
}
