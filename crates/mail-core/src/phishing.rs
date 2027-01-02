//! Report Phishing, and what the warnings over a message are judged against.
//!
//! A report is the person's own: it moves the conversation to Junk and teaches the filter as
//! Mark as Spam does, marks what was received as reported here, and puts `$Phishing` on it for
//! the server and other clients. Nothing is sent to anybody else.

use crate::act::{perform_in, refused};
use crate::error::CoreError;
use crate::notify::own_addresses;
use jiff::Timestamp;
use mail_domain::{MailboxRole, MessageId, On, Op, ThreadId, report_phishing, withdraw_report};
use mail_logic::act::Refused;
use mail_logic::contact::Origin;
use mail_logic::trust::warnings::{Correspondent, Known};
use mail_logic::undo::Undo;
use mail_store::{Reads, Store, StoreError};

/// Report `thread` as phishing. Returns what takes it back, in the order it was done: the mark,
/// then the move to Junk. Refused where Mark as Spam is, as for the person's own mail.
pub async fn report(store: &Store, thread: ThreadId) -> Result<Vec<Undo>, CoreError> {
    let mut write = store.write().await?;
    let accounts = crate::gather::acting_accounts(&mut write).await?;
    let view = crate::gather::thread_view(&mut write, thread)
        .await?
        .ok_or(Refused::Gone)?;
    let account = view.thread.summary.account.clone();
    let ids: Vec<MessageId> = view.messages.iter().map(|m| m.id).collect();
    let already = mail_store::message::reported(&mut write, &ids).await?;
    let applied = report_phishing(&view.messages, &already);
    let now = Timestamp::now();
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
        let commit = applied.into_commit(account.clone(), now, accounts.has_server(&account));
        crate::write::commit(&mut write, &commit)
            .await
            .map_err(refused)?;
    }
    match perform_in(&mut write, On::Conversation(thread), Op::Spam, now).await {
        Ok(moved) => done.push(moved),
        // In Spam already: the report is all there is to do.
        Err(CoreError::Act(Refused::Already)) if !done.is_empty() => {}
        Err(why) => return Err(why),
    }
    write.commit().await?;
    Ok(done)
}

/// Take back the report of `thread` as phishing: the mark and `$Phishing` go, and what of it is
/// in Spam comes back as Not Spam brings it, which teaches the filter so. What the provider was
/// told when it was reported stays told, and a sender blocked then stays blocked. Returns what
/// undoes this, in the order it was done. [`Refused::Already`] when nothing of it is reported.
pub async fn withdraw(store: &Store, thread: ThreadId) -> Result<Vec<Undo>, CoreError> {
    let mut write = store.write().await?;
    let accounts = crate::gather::acting_accounts(&mut write).await?;
    let view = crate::gather::thread_view(&mut write, thread)
        .await?
        .ok_or(Refused::Gone)?;
    let account = view.thread.summary.account.clone();
    let ids: Vec<MessageId> = view.messages.iter().map(|m| m.id).collect();
    let reported = mail_store::message::reported(&mut write, &ids).await?;
    if reported.is_empty() {
        return Err(Refused::Already.into());
    }
    let applied = withdraw_report(&view.messages, &reported);
    let now = Timestamp::now();
    let mut done = vec![Undo {
        thread: Some(thread),
        account: account.clone(),
        forward: applied.forward.clone(),
        inverse: applied.inverse.clone(),
        remote: applied.remote.clone(),
        resend: None,
    }];
    // Before the move, so the keyword travels with the message.
    let commit = applied.into_commit(account.clone(), now, accounts.has_server(&account));
    crate::write::commit(&mut write, &commit)
        .await
        .map_err(refused)?;
    if view.messages.iter().any(|m| m.mailbox == MailboxRole::Spam) {
        let back = Op::RestoreFrom(MailboxRole::Spam);
        done.push(perform_in(&mut write, On::Conversation(thread), back, now).await?);
    }
    write.commit().await?;
    Ok(done)
}

/// Those of `ids` that are reported as phishing.
pub async fn reported(store: &Store, ids: &[MessageId]) -> Result<Vec<MessageId>, CoreError> {
    let mut read = store.read().await?;
    Ok(mail_store::message::reported(&mut read, ids).await?)
}

/// Who the person is and whom they know: their own addresses, everyone they wrote to or entered,
/// and what their mail outside Spam and Trash has brought. Someone only received from is no
/// correspondent.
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
    let heard = mail_store::message::heard(reads).await?;
    Ok(Known::new(own, correspondents, &heard))
}
