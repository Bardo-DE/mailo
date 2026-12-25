//! Which accounts a timed pass in the window syncs.
//!
//! The window wakes at the shortest interval any account asks for, [`mail_logic::accounts::Accounts::poll_interval`]. A
//! wake syncs only the accounts whose own interval has passed: one Graph account polls every
//! fifteen seconds, and the IMAP accounts beside it want a pass every five minutes. A pass the user asks for is
//! not a wake and still syncs them all, through [`SyncOps::run`](crate::SyncOps).
//!
//! Each account's interval is the one its server asks for unless the person chose another on
//! the account's page ([`mail_logic::offline::Every`]). One checked manually is still an account with
//! a server, so a person's Sync reaches it; its interval is [`MANUALLY`], which no timer reaches
//! and the scheduler starts no pass at, the first one included.

use crate::error::CoreError;
use std::time::Duration;

use mail_domain::AccountId;
use mail_domain::WatchMode;
use mail_logic::accounts::Accounts;
use mail_logic::offline::Every;

pub use crate::schedule::MANUALLY;

use mail_logic::accounts::every;

/// How often one account is checked, given what the person chose: the server's own interval on
/// [`Every::Automatic`], the minutes chosen, or [`MANUALLY`].
pub fn chosen(watch: &WatchMode, chose: Every) -> Duration {
    match chose {
        Every::Automatic => every(watch),
        // Never under a minute, whatever a hand-edited file says: a zero would be a pass at every
        // turn of the loop.
        Every::Minutes(minutes) => Duration::from_secs(60 * u64::from(minutes.max(1))),
        Every::Manually => MANUALLY,
    }
}

/// Each account with a server, and how often it wants a pass, as the person chose.
///
/// An account that keeps its mail here is left out: it has nothing to fetch, so it is never due.
/// Nor is one whose syncing is paused, or one nothing has connected for yet.
pub fn intervals(accounts: &Accounts) -> Vec<(AccountId, Duration)> {
    accounts
        .syncing()
        .filter_map(|account| {
            let caps = account.caps.as_ref()?;
            Some((account.id.clone(), chosen(&caps.watch, account.prefs.every)))
        })
        .collect()
}

impl crate::mail::SyncOps<'_> {
    /// One pass over the accounts in `due` and no others, as [`SyncOps::run`](crate::SyncOps) does
    /// it for all of them.
    pub async fn run_due(
        &self,
        due: &[AccountId],
        hooks: super::report::Hooks,
    ) -> Result<Vec<super::report::PassEnd>, CoreError> {
        let mail = self.0;
        let registry = mail.clients()?;
        let accounts = super::pick(&mail.roster().await?, &|account| due.contains(&account));
        let ends = super::pass_over(
            mail.store(),
            mail.vault(),
            &registry,
            mail.now(),
            super::Mode::Once,
            accounts,
            hooks,
        )
        .await?;
        // What the pass brought is read for search behind it. Only here: the callers of this
        // one go on running, where a command's run over every account ends with the process.
        crate::attachment_words::read_later(mail.store());
        Ok(ends)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::id::account_id_from_uuid;
    use mail_logic::accounts::IDLE;
    use mail_store::Store;

    fn acct_imap() -> AccountId {
        account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000e2"))
    }
    fn acct_new() -> AccountId {
        account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000e4"))
    }

    /// What the account page offers, as the interval the scheduler is handed.
    #[test]
    fn each_choice_is_the_interval_it_says() {
        let poll = WatchMode::Poll { every: secs(60) };
        let table: [(&WatchMode, Every, Duration); 9] = [
            (&poll, Every::Automatic, secs(60)),
            (&WatchMode::Idle, Every::Automatic, IDLE),
            (&WatchMode::Idle, Every::Minutes(1), secs(60)),
            (&poll, Every::Minutes(5), secs(300)),
            (&poll, Every::Minutes(15), secs(900)),
            (&poll, Every::Minutes(30), secs(1800)),
            (&WatchMode::Idle, Every::Minutes(60), secs(3600)),
            (&poll, Every::Minutes(0), secs(60)),
            (&WatchMode::Idle, Every::Manually, MANUALLY),
        ];
        for (watch, chose, want) in table {
            assert_eq!(chosen(watch, chose), want, "{watch:?}, {chose:?}");
        }
    }

    #[tokio::test]
    async fn a_paused_account_is_never_due() {
        let (_dir, store) = mail_store::testing::open().await;
        for (id, address) in [
            (acct_imap(), "ada@example.test"),
            (acct_new(), "bo@example.test"),
        ] {
            mail_store::testing::add(&store, &id, address).await;
        }
        let at = async |store: &Store| {
            intervals(
                &crate::gather::accounts(store, &Default::default())
                    .await
                    .unwrap(),
            )
        };
        let set = async |syncing| {
            let mut write = store.write().await.unwrap();
            mail_store::account::set_syncing(&mut write, &acct_imap(), syncing)
                .await
                .unwrap();
            write.commit().await.unwrap();
        };
        set(mail_store::account::Syncing::Paused).await;
        let listed: Vec<AccountId> = at(&store).await.into_iter().map(|(id, _)| id).collect();
        assert_eq!(
            listed,
            [acct_new()],
            "the paused account is not on the timetable"
        );
        set(mail_store::account::Syncing::On).await;
        assert_eq!(at(&store).await.len(), 2, "and is again once it syncs");
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }
}
