//! How fresh each account is judged to be besides its link: when the store last recorded a
//! finished pass of it, and what its server allows between passes.

use crate::client::{ClientError, Query, Topics};
use crate::sync::fresh::pace_of;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_logic::fetch::fresh::Pace;
use mail_store::SqliteStore;

/// The [`Pace`] of each of the accounts asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paces(pub Vec<AccountId>);

impl Query for Paces {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    /// Each account asked, with its pace, in the order asked.
    type Output = Vec<(AccountId, Pace)>;

    /// A pass finished is a write that declares nothing, which publishes every topic.
    const READS: Topics = Topics::ACCOUNTS.union(Topics::CLOCK);

    fn run(
        &self,
        store: &SqliteStore,
        _now: Timestamp,
    ) -> Result<Vec<(AccountId, Pace)>, ClientError> {
        Ok(self
            .0
            .iter()
            .map(|account| (account.clone(), pace_of(store, account.clone())))
            .collect())
    }
}
