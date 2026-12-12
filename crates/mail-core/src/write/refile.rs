//! Where the server says messages are filed: server truth for a protocol that lists a message's
//! mailboxes rather than its addresses (JMAP).

use std::collections::HashMap;

use jiff::Timestamp;
use mail_domain::{
    AccountId, Change, ChangeId, MailboxRole, MessageId, Patch, RemoteRef, ThreadId,
};
use mail_store::{StoreError, Write, message, remote};

use super::ingest::{Done, relayer};

/// Files each message at its address as the server says, and lays the person's unconfirmed
/// changes back over it. An address that maps to no message, and a message already filed so, are
/// left alone; what moved is the patch. The caller commits.
pub async fn refile(
    write: &mut Write,
    account: &AccountId,
    filed: &[(RemoteRef, MailboxRole)],
    now: Timestamp,
) -> Result<Patch, StoreError> {
    let remotes: Vec<RemoteRef> = filed.iter().map(|(remote, _)| remote.clone()).collect();
    let at: HashMap<RemoteRef, MessageId> = remote::held_at(write, account, &remotes)
        .await?
        .into_iter()
        .collect();
    let ids: Vec<MessageId> = at.values().copied().collect();
    let mut held: HashMap<MessageId, (MailboxRole, ThreadId)> = message::get_many(write, &ids)
        .await?
        .into_iter()
        .map(|stored| (stored.record.id, (stored.record.role, stored.record.thread)))
        .collect();
    let mut done = Done::default();
    for (remote, role) in filed {
        let Some(id) = at.get(remote) else { continue };
        let Some((was, thread)) = held.get_mut(id) else {
            continue;
        };
        if *was == *role {
            continue;
        }
        message::set_role(write, &[*id], *role, now).await?;
        *was = *role;
        done.record(Some(*thread), [Change::MessageMailbox(*id, *role)]);
    }
    relayer(write, account, &mut done, now).await?;
    Ok(Patch {
        id: ChangeId::generate(),
        changes: done.changes,
    })
}

#[cfg(test)]
mod tests;
