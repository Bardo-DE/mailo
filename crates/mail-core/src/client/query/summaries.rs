//! The summaries of some conversations named by id: what a list holds for rows it was not asked
//! for, such as the matches a server's search found.

use crate::client::{Changed, ClientError, Query};
use jiff::Timestamp;
use mail_domain::{ThreadId, ThreadSummary};
use mail_store::Read;

/// The summaries of `ThreadId`s, in the order asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summaries(pub Vec<ThreadId>);

impl Query for Summaries {
    fn bucket(&self) -> u64 {
        crate::client::live::bucket_of(&self.0)
    }

    /// One for each conversation the store has; one it has not (deleted, or moved into another)
    /// is left out.
    type Output = Vec<ThreadSummary>;

    fn reads(&self, changed: &Changed) -> bool {
        self.0.iter().any(|id| changed.topics.threads.contains(id))
    }

    async fn run(
        &self,
        read: &mut Read,
        _now: Timestamp,
    ) -> Result<Vec<ThreadSummary>, ClientError> {
        Ok(crate::read::summaries_of(read, &self.0).await?)
    }
}
