//! Reading again the mail an older reading got wrong, from its stored bytes: a name or subject
//! with letters lost, or a message with no words kept. After mail is fetched, a batch at a time.
//!
//! Nothing is downloaded for it. Which messages those are is in the store
//! ([`message::to_reread`]), so a run takes up where the last one stopped.

use std::sync::Arc;

use mail_domain::mime::{Parsed, is_stub, may_be_stub};
use mail_domain::{Address, MessageId};
use mail_store::message::{self, Body, Record};
use mail_store::{Reads, Store, StoreError, Write, blob};
use tokio_util::sync::CancellationToken;

use crate::mail::Mail;
use crate::runtime::Logged;

/// How many messages are read between two writes. An open window reads its lists again after
/// each write, and nobody else writes during one.
const BATCH: u32 = 256;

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
            let mut better = Vec::new();
            for held in message::get_many(&mut read, &ids).await? {
                better.extend(better_read(&mut read, &held.record).await?);
            }
            (ids, better)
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

/// Reads `id` again at once if an older reading got it wrong, for a caller about to use its words:
/// [`read_again`] may not have come to it yet.
pub(crate) async fn read_first(write: &mut Write, id: MessageId) -> Result<(), StoreError> {
    let Some(held) = message::get(write, id).await? else {
        return Ok(());
    };
    match better_read(write, &held.record).await? {
        Some(better) => message::reread(write, &[better]).await,
        None => Ok(()),
    }
}

/// `held` as its bytes say it should be kept; `None` when it is right already, or they are gone.
async fn better_read(reads: &mut impl Reads, held: &Record) -> Result<Option<Record>, StoreError> {
    let Some(raw) = held.body.raw().filter(|_| is_wrong(held)) else {
        return Ok(None);
    };
    // Whole: a long text is kept apart from the message around it, as a file is.
    let Some(bytes) = blob::readable(reads, &raw).await? else {
        return Ok(None);
    };
    // What was a message when it was fetched is one still.
    let parsed = mail_domain::mime::parse(&bytes).ok();
    Ok(parsed.and_then(|parsed| mended(held, &parsed)))
}

/// Whether anything kept of `held` is missing or garbled.
fn is_wrong(held: &Record) -> bool {
    let people = [&held.reply_to, &held.to, &held.cc, &held.bcc];
    let mut names = held
        .from
        .iter()
        .chain(people.into_iter().flatten())
        .filter_map(|address| address.name.as_deref());
    lost(&held.subject) > 0
        || held
            .body
            .text()
            .is_none_or(|text| may_be_stub(text) || lost(text) > 0)
        || names.any(|name| lost(name) > 0)
}

/// `held` with what is missing or garbled in it as `parsed` has it; `None` when that is nothing.
/// What reads well stays: it may have been opened from under a seal, which these bytes are not.
fn mended(held: &Record, parsed: &Parsed) -> Option<Record> {
    let mut record = held.clone();
    if reads_better(&parsed.subject, &held.subject) {
        record.subject.clone_from(&parsed.subject);
    }
    if let Body::Whole { text, .. } = &mut record.body
        && let Some(words) = parsed.words()
        && text
            .as_deref()
            .is_none_or(|text| is_stub(text, &words) || reads_better(&words, text))
    {
        *text = Some(words);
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
    let read = parsed.iter().find(|read| read.email == address.email);
    if let (Some(held), Some(name)) = (&address.name, read.and_then(|read| read.name.as_ref()))
        && reads_better(name, held)
    {
        address.name = Some(name.clone());
    }
}

/// Whether `new` is to stand for `held`: it says something where that says nothing, or has lost
/// fewer letters.
fn reads_better(new: &str, held: &str) -> bool {
    !blank(new) && (blank(held) || lost(new) < lost(held))
}

fn blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// How many letters of `text` were lost to a charset its reader did not know.
fn lost(text: &str) -> usize {
    text.matches(char::REPLACEMENT_CHARACTER).count()
}
