//! How fresh each account is judged to be besides its link: when the store last recorded a
//! finished pass of it, and what its server allows between passes.

use crate::client::{Changed, ClientError, Query, Watch};
use crate::sync::fresh::pace_of;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_logic::fetch::fresh::Pace;
use mail_store::Read;

/// The [`Pace`] of each of the accounts asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paces(pub Vec<AccountId>);

impl Query for Paces {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    /// Each account asked, with its pace, in the order asked.
    type Output = Vec<(AccountId, Pace)>;

    /// A pass finished is a write that touches its account.
    fn reads(&self, changed: &Changed) -> bool {
        self.0.iter().any(|id| changed.topics.accounts.contains(id))
            || changed.touches(Watch::CLOCK)
    }

    async fn run(
        &self,
        read: &mut Read,
        _now: Timestamp,
    ) -> Result<Vec<(AccountId, Pace)>, ClientError> {
        let mut paces = Vec::with_capacity(self.0.len());
        for account in &self.0 {
            paces.push((account.clone(), pace_of(read, account).await));
        }
        Ok(paces)
    }
}
