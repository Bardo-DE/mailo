//! The watch, set up the one way, for `mailo watch` and for the one the app runs: what announces
//! new mail, what tells it that the accounts have changed, and the run itself.

use mail_core::client::notify::desktop::Desktop;
use mail_core::sync::report::{PassEnd, Watched};
use mail_core::sync::watcher::{Asked, Live};
use mail_core::wanted::Wanted;
use mail_core::{CoreError, Mail, Store, Topics};
use mail_ui_model::settings::{Notices, SettingsFile};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::{self, error::TryRecvError};

/// How often the accounts are looked at, beside each write to the store.
const ACCOUNTS_EVERY: Duration = Duration::from_secs(30);

/// How soon after one look at the accounts the next may be. A sync writes to the store without
/// stopping, each write saying so, and a look reads every account and its settings.
const ACCOUNTS_GAP: Duration = Duration::from_secs(2);

/// Wait until the accounts are worth looking at again: a commit heard on `written`, or `every`
/// with none, but never sooner than `gap` after `looked`, when the last look was. Every commit
/// heard by then is taken as one, so a burst of them is a single look, and the one that ends it
/// is not lost for having come early. Only this process's commits are heard; the accounts are
/// looked at every `every` all the same, which is how another process's changes are found.
async fn wait_to_look(
    written: &mut broadcast::Receiver<Topics>,
    looked: Option<Instant>,
    every: Duration,
    gap: Duration,
) {
    if let Ok(Err(broadcast::error::RecvError::Closed)) =
        tokio::time::timeout(every, written.recv()).await
    {
        // No sender is left to say anything, so the wait is the whole of `every`.
        tokio::time::sleep(every).await;
    }
    if let Some(at) = looked {
        tokio::time::sleep(gap.saturating_sub(at.elapsed())).await;
    }
    while !matches!(
        written.try_recv(),
        Err(TryRecvError::Empty | TryRecvError::Closed)
    ) {}
}

/// How often each account is fetched, and when each last finished a pass: a pass finished in a
/// window that signed an account in is news to a watch that gave up on it.
async fn intervals(
    mail: &mail_core::Mail,
) -> (
    Vec<(mail_domain::AccountId, Duration)>,
    std::collections::BTreeMap<mail_domain::AccountId, Option<jiff::Timestamp>>,
) {
    let every = match mail.roster().await {
        Ok(accounts) => mail_core::sync::due::intervals(&accounts),
        Err(why) => {
            log::warn!("the accounts could not be read: {why}");
            Vec::new()
        }
    };
    (every, mail_core::sync::watcher::finished(mail).await)
}

/// A receiver that moves whenever the accounts that have a server, how often each is fetched,
/// or when each last finished a pass have changed: read again after each commit, this process's
/// or another's, and every [`ACCOUNTS_EVERY`], by a task of its own.
pub fn follow_accounts(store: &Arc<Store>, config: Option<&Path>) -> Asked {
    let (moved, accounts) = tokio::sync::watch::channel(0u64);
    let mut written = store.subscribe();
    let mail = crate::reach::mail(store, config);
    let hearing = store.clone();
    mail_os::process::runtime().spawn(async move {
        let _hearing = hearing.hear_others().await;
        let mut known = intervals(&mail).await;
        let mut looked = Some(Instant::now());
        loop {
            wait_to_look(&mut written, looked, ACCOUNTS_EVERY, ACCOUNTS_GAP).await;
            looked = Some(Instant::now());
            let now = intervals(&mail).await;
            if now != known {
                known = now;
                moved.send_modify(|count| *count = count.wrapping_add(1));
            }
        }
    });
    accounts
}

/// What says new mail on `desktop`. What is said, whose mail, in which mailboxes and with which
/// sound are read from `config`'s settings as each is said, so a watch that has run for days
/// follows Settings from the next pass.
pub fn notices(desktop: Desktop, config: Option<&Path>) -> Arc<Notices> {
    Arc::new(Notices::new(
        Box::new(move |notification, sound| desktop.show_with(notification, sound)),
        config.map(SettingsFile::in_dir),
    ))
}

/// Watch over `mail` for as long as the process runs, saying new mail through `notices` (`None`
/// says nothing) and each other thing to `tell`. `asked` is the watch's door, `accounts` moves
/// when the accounts have ([`follow_accounts`]), and `wanted` is what a window of this process is
/// fetching itself. How the junk filter behaves is read from `config`'s settings as each pass
/// starts.
pub async fn run(
    mail: &Mail,
    config: Option<&Path>,
    notices: Option<Arc<Notices>>,
    tell: Arc<dyn Fn(Watched) + Send + Sync>,
    asked: Asked,
    accounts: Asked,
    wanted: Wanted,
) -> Result<Vec<PassEnd>, CoreError> {
    let notifier = notices
        .clone()
        .map(|notices| notices as Arc<dyn mail_logic::notify::Notifier>);
    let whom = move || {
        notices
            .as_ref()
            .map_or(mail_logic::notify::Whom::Everyone, |notices| notices.whom())
    };
    let kept = config.map(Path::to_path_buf);
    let live = Live {
        whom: Arc::new(whom),
        junk: Arc::new(move || crate::reach::junk(kept.as_deref())),
    };
    mail.sync()
        .watch_until(
            notifier,
            live,
            tell,
            Some(asked),
            Some(accounts),
            mail_core::schedule::End::Never,
            wanted,
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_burst_of_writes_is_one_look_and_looks_keep_their_distance() {
        let (tx, mut written) = broadcast::channel(64);
        let gap = Duration::from_millis(150);
        let every = Duration::from_secs(30);
        let start = Instant::now();
        let mut looked = None;
        let mut looks = 0;
        for _ in 0..3 {
            for _ in 0..50 {
                tx.send(Topics::everything()).unwrap();
            }
            wait_to_look(&mut written, looked, every, gap).await;
            looked = Some(Instant::now());
            looks += 1;
            assert!(written.try_recv().is_err(), "the burst was taken as one");
        }
        assert_eq!(looks, 3);
        // Three looks cannot be nearer than two gaps, however many writes asked for them.
        assert!(start.elapsed() >= gap * 2, "{:?}", start.elapsed());
    }
}
