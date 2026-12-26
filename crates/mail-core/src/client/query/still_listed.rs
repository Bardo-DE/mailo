//! Whether one conversation is still among what a query finds: what a list holds a row by when
//! it keeps one open that its own question no longer matches.

use crate::client::{Changed, ClientError, Query, bucket_of};
use jiff::{SignedDuration, Timestamp};
use mail_domain::{DateRange, Filter, ThreadId, ThreadSummary};
use mail_logic::scope::Scope;
use mail_store::Read;

/// The summary of the conversation, if the query finds it among the accounts of the scope: `None` once it does not, or the
/// conversation is gone. `StillListed(None)` asks nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillListed(pub Option<(ThreadId, Scope, mail_domain::Query)>);

impl Query for StillListed {
    fn bucket(&self) -> u64 {
        bucket_of(&self.0.as_ref().map(|(thread, ..)| *thread))
    }

    type Output = Option<ThreadSummary>;

    fn reads(&self, changed: &Changed) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(thread, ..)| changed.topics.threads.contains(thread))
    }

    async fn run(
        &self,
        read: &mut Read,
        now: Timestamp,
    ) -> Result<Option<ThreadSummary>, ClientError> {
        let Some((thread, scope, within)) = &self.0 else {
            return Ok(None);
        };
        let Some(held) = crate::read::summaries_of(read, std::slice::from_ref(thread))
            .await?
            .pop()
        else {
            return Ok(None);
        };
        // Narrowed to the conversation's own moment, so that however long the list is, it is on
        // the first page when it is in it at all.
        let moment = DateRange {
            from: Some(held.last_date),
            to: held
                .last_date
                .checked_add(SignedDuration::from_secs(1))
                .ok(), // There is no end past the last instant there is.
        };
        let query = mail_domain::Query {
            filter: scope.over(Filter::And(vec![
                within.filter.clone(),
                Filter::Date(moment),
            ])),
            ..within.clone()
        };
        let found = crate::read::threads(read, &query, now).await?.items;
        Ok(found.iter().any(|row| row.id == *thread).then_some(held))
    }
}
