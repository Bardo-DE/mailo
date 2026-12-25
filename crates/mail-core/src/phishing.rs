//! Report Phishing, and what the warnings over a message are judged against.
//!
//! A report is the person's own: it moves the conversation to Junk and teaches the filter as
//! Mark as Spam does, marks what was received as reported here, and puts `$Phishing` on it for
//! the server and other clients. Nothing is sent to anybody else.

use crate::act::{perform_with, refused};
use crate::error::CoreError;
use crate::notify::own_addresses;
use jiff::Timestamp;
use mail_domain::{MessageId, Op, Target, ThreadId, report_phishing};
use mail_logic::contact::Origin;
use mail_logic::trust::warnings::{Correspondent, Known};
use mail_logic::undo::Undo;
use mail_store::{Reads, Store, StoreError};

/// Report `thread` as phishing. Returns what takes it back, in the order it was done: the mark,
/// then the move to Junk. Empty when the conversation is gone.
pub async fn report(store: &Store, thread: ThreadId) -> Result<Vec<Undo>, CoreError> {
    let accounts = crate::gather::acting_accounts_of(store).await;
    let mut write = store.write().await?;
    let Some(view) = crate::gather::thread_view(&mut write, thread).await? else {
        return Ok(Vec::new());
    };
    let Some(account) = view.messages.first().map(|m| m.account.clone()) else {
        return Ok(Vec::new());
    };
    let ids: Vec<MessageId> = view.messages.iter().map(|m| m.id).collect();
    let already = mail_store::message::reported(&mut write, &ids).await?;
    let applied = report_phishing(&view.messages, &already);
    let mut done = Vec::new();
    if applied.remote.is_some() {
        done.push(Undo {
            thread: Some(thread),
            account: account.clone(),
            forward: applied.forward.clone(),
            inverse: applied.inverse.clone(),
            remote: applied.remote.clone(),
            resend: None,
        });
        // Before the move, so the keyword travels with the message.
        let commit = applied.into_commit(
            account.clone(),
            Timestamp::now(),
            accounts.has_server(&account),
        );
        crate::write::commit(&mut write, &commit)
            .await
            .map_err(refused)?;
    }
    let whole = Target::Threads(vec![thread]);
    done.extend(perform_with(&mut write, &accounts, thread, whole, Op::Spam).await?);
    write.commit().await?;
    Ok(done)
}

/// Those of `ids` that are reported as phishing.
pub async fn reported(store: &Store, ids: &[MessageId]) -> Result<Vec<MessageId>, CoreError> {
    let mut read = store.read().await?;
    Ok(mail_store::message::reported(&mut read, ids).await?)
}

/// Who the person is and whom they know: their own addresses, and everyone they wrote to or
/// entered. Someone only received from is left out.
pub async fn known(reads: &mut impl Reads) -> Result<Known, StoreError> {
    let own = own_addresses(reads).await?.addresses().to_vec();
    let correspondents = mail_store::contact::list(reads)
        .await?
        .into_iter()
        .filter(|contact| contact.origin != Origin::History || contact.written.count > 0)
        .filter_map(|contact| {
            // A contact entry that is no address can be imitated by nobody.
            let address = contact.address.parse().ok()?;
            Some(Correspondent {
                address,
                name: contact.name,
            })
        })
        .collect();
    Ok(Known {
        own,
        correspondents,
    })
}
