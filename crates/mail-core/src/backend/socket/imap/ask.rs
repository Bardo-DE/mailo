//! Asking an IMAP server for more than its mail: what a search finds, and how much storage is
//! used. Each on a connection of its own, signed in as every operation is.

use super::Imap;
use crate::backend::socket::drive::drive;
use crate::backend::{Answer, Bytes, Error, Hits, Message, Quota, Search};
use mail_domain::{AccountCaps, Filter, Folder, LabelId, RemoteRef};
use mail_proto::Storage;
use mail_proto::backend::{Found, ImapBackend};
use mail_proto::search::Asked;
use mail_proto::search::imap::{ImapCtx, translate};
use tokio_util::sync::CancellationToken;

impl Quota for Imap<ImapBackend> {
    fn quota(&self) -> Answer<'_, Result<Option<Storage>, Error>> {
        Box::pin(self.walk(|backend, line| {
            Box::pin(
                async move { drive(&mut backend.quota(), line, &CancellationToken::new()).await },
            )
        }))
    }
}

/// Searching the folders an account is known to have: a query names mailboxes, and IMAP is asked
/// of one at a time.
pub(crate) struct Within<'a> {
    pub server: &'a Imap<ImapBackend>,
    pub folders: &'a [Folder],
    pub caps: &'a AccountCaps,
}

impl Search for Within<'_> {
    fn search<'a>(
        &'a self,
        filter: &'a Filter,
        labels: &'a [(LabelId, String)],
        most: usize,
    ) -> Answer<'a, Result<Hits, Error>> {
        Box::pin(async move {
            let ctx = ImapCtx {
                account: self.server.account.clone(),
                folders: self.folders,
                roles: &self.caps.folders,
                labels: self.caps.labels,
                labels_named: labels,
            };
            let plan = match translate(filter, &ctx) {
                Err(unsaid) => return Ok(Hits::Unsaid(unsaid)),
                Ok(Asked::Nothing) => return Ok(first(Vec::new(), most)),
                Ok(Asked::Ask(plan)) => plan,
            };
            let found = self.server.walk(|backend, line| {
                let plan = plan.clone();
                Box::pin(async move {
                    drive(
                        &mut backend.searching(plan),
                        line,
                        &CancellationToken::new(),
                    )
                    .await
                })
            });
            Ok(first(found.await?, most))
        })
    }
}

/// The first `most` of what was found, each mailbox's newest first.
fn first(mailboxes: Vec<Found>, most: usize) -> Hits {
    let total = mailboxes.iter().map(|found| found.count).sum();
    let found = mailboxes
        .into_iter()
        .flat_map(|found| {
            // UIDs count up as mail arrives: the highest are the newest.
            found
                .uids
                .into_iter()
                .rev()
                .map(move |uid| RemoteRef::Imap {
                    mailbox: found.mailbox.clone(),
                    uidvalidity: found.uidvalidity,
                    uid,
                })
        })
        .take(most)
        .map(|remote| Message {
            remote,
            bytes: Bytes::None,
            seen: None,
            size: None,
        })
        .collect();
    Hits::Found { found, total }
}
