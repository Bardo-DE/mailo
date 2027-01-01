//! Reading again the mail an older reading got wrong, from its stored bytes: a name or subject
//! with letters lost, or a message with no words kept. After mail is fetched, a batch at a time.
//!
//! Nothing is downloaded for it. Which messages those are is in the store
//! ([`message::to_reread`]), so a run takes up where the last one stopped.

use std::sync::Arc;

use mail_domain::mime::Parsed;
use mail_domain::{Address, MessageId};
use mail_store::message::{self, Body, Record};
use mail_store::{Store, StoreError, blob};
use tokio_util::sync::CancellationToken;

use crate::mail::Mail;
use crate::runtime::Logged;

/// How many messages are read between two writes. An open window reads its lists again after
/// each write, and nobody else writes during one.
const BATCH: u32 = 256;

/// The most bytes read of one message: its headers and text come before the files cut out of it.
const MOST: usize = 8 * 1024 * 1024;

/// Reads again what is to be, behind the operation that asked.
pub(crate) fn read_later(mail: &Mail) {
    let store = Arc::clone(mail.store());
    mail.background().start(mail.runtime(), async move |stop| {
        read_again(&store, &stop)
            .await
            .or_log("mail an older reading got wrong could not be read again");
    });
}

/// Reads again every message that is to be, ending after the batch it is at when told to `stop`,
/// and says how many it dealt with. One whose bytes are gone stays as it is.
pub async fn read_again(store: &Store, stop: &CancellationToken) -> Result<usize, StoreError> {
    let mut after = None;
    let mut dealt = 0;
    while !stop.is_cancelled() {
        let (ids, better) = {
            let mut read = store.read().await?;
            let ids = message::to_reread(&mut read, after, BATCH).await?;
            (ids.clone(), better_read(&mut read, &ids).await?)
        };
        let Some(last) = ids.last() else { break };
        after = Some(*last);
        dealt += ids.len();
        let mut write = store.write().await?;
        message::reread(&mut write, &better).await?;
        message::reread_done(&mut write, &ids).await?;
        write.commit().await?;
    }
    Ok(dealt)
}

/// Those of `ids` that their bytes say more of than is kept, as they should be kept.
async fn better_read(
    read: &mut mail_store::Read,
    ids: &[MessageId],
) -> Result<Vec<Record>, StoreError> {
    let mut better = Vec::new();
    for stored in message::get_many(read, ids).await? {
        let Some(raw) = stored.record.body.raw() else {
            continue;
        };
        let bytes = blob::before_cuts(read, &raw, MOST)
            .await
            .or_log("a message's bytes could not be read")
            .flatten();
        // What was a message when it was fetched is one still.
        let parsed = bytes.and_then(|bytes| mail_domain::mime::parse(&bytes).ok());
        better.extend(parsed.and_then(|parsed| mended(&stored.record, &parsed)));
    }
    Ok(better)
}

/// `held` with what is missing or garbled in it as `parsed` has it; `None` when that is nothing.
/// What reads well stays: it may have been opened from under a seal, which these bytes are not.
fn mended(held: &Record, parsed: &Parsed) -> Option<Record> {
    let mut record = held.clone();
    if garbled(&held.subject) {
        record.subject.clone_from(&parsed.subject);
    }
    if let Body::Whole { text, .. } = &mut record.body
        && text
            .as_deref()
            .is_none_or(|text| text.trim().is_empty() || garbled(text))
    {
        *text = parsed.words().or_else(|| text.take());
    }
    for (held, parsed) in [
        (&mut record.reply_to, &parsed.reply_to),
        (&mut record.to, &parsed.to),
        (&mut record.cc, &parsed.cc),
        (&mut record.bcc, &parsed.bcc),
    ] {
        for address in held {
            name_again(address, parsed);
        }
    }
    if let Some(from) = &mut record.from {
        name_again(from, parsed.from.as_slice());
    }
    (record != *held).then_some(record)
}

/// Gives `address` the name `parsed` has for it, where the one it has is garbled.
fn name_again(address: &mut Address, parsed: &[Address]) {
    if address.name.as_deref().is_some_and(garbled)
        && let Some(read) = parsed.iter().find(|read| read.email == address.email)
    {
        address.name.clone_from(&read.name);
    }
}

/// Whether `text` has lost letters to a charset its reader did not know.
fn garbled(text: &str) -> bool {
    text.contains(char::REPLACEMENT_CHARACTER)
}
