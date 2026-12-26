//! Reading the words of the attached files held here, for search: after mail is fetched, one
//! file at a time, on the runtime's blocking pool.
//!
//! Nothing is downloaded for it. What has been read is in the store
//! ([`mail_store::search::attachments`]), so a run takes up where the last one stopped, and
//! mail already held is worked through, newest first.

use std::sync::Arc;
use std::time::Duration;

use mail_domain::{Filter, ThreadId};
use mail_logic::attachment_text::{self, Kind, Limits};
use mail_store::message::Content;
use mail_store::search::attachments::{self, Unread};
use mail_store::{Reads, Store, StoreError};
use tokio_util::sync::CancellationToken;

use crate::mail::Mail;
use crate::runtime::Logged;

/// How many parts are asked for at once.
const BATCH: usize = 64;

/// The largest message opened to take a part out of it.
const RAW_MOST: u64 = 64 * 1024 * 1024;

/// The pause after a file, in which a fetch or the window gets the writer and the processor.
const REST: Duration = Duration::from_millis(20);

/// The conversations of `window` that a word of `filter` was found for only in an attached
/// file, each with the file's name as it would be saved, not as the sender claims it; empty for a
/// file with none.
pub async fn found_in(
    reads: &mut impl Reads,
    filter: &Filter,
    window: &[ThreadId],
) -> Result<Vec<(ThreadId, String)>, StoreError> {
    let found = attachments::found_in(reads, filter, window).await?;
    Ok(found
        .into_iter()
        .map(|(thread, name)| {
            let name = if name.is_empty() {
                name
            } else {
                mail_logic::attach::safe_name(&name)
            };
            (thread, name)
        })
        .collect())
}

/// Reads what has not been read behind the operation that brought it.
pub(crate) fn read_later(mail: &Mail) {
    let store = Arc::clone(mail.store());
    mail.background().start(mail.runtime(), async move |stop| {
        read_held(&store, &Limits::default(), usize::MAX, &stop)
            .await
            .or_log("the words of attached files could not be read");
    });
}

/// Reads the words of at most `most` parts not yet read, ending after the one it is at when told to
/// `stop`, and says how many it dealt with. Zero
/// when there are none left, or while another caller of this process is at it.
///
/// A file whose words cannot be had, for its kind, its limits or its state, is recorded as dealt
/// with and not asked for again.
pub async fn read_held(
    store: &Store,
    limits: &Limits,
    most: usize,
    stop: &CancellationToken,
) -> Result<usize, StoreError> {
    let Some(_turn) = store.attachment_turn() else {
        return Ok(0);
    };
    let mut dealt = 0;
    while dealt < most {
        let wanted = BATCH.min(most - dealt);
        let batch = {
            let mut read = store.read().await?;
            // BATCH fits any integer.
            attachments::unread(&mut read, u32::try_from(wanted).unwrap_or(u32::MAX)).await?
        };
        if batch.is_empty() {
            break;
        }
        let mut unreadable = Vec::new();
        for part in batch {
            if stop.is_cancelled() {
                return Ok(dealt);
            }
            dealt += 1;
            let kind = attachment_text::kind_of(part.name.as_deref().unwrap_or(""), &part.mime) // no name: the type alone says
                .filter(|_| part.size <= limits.input);
            match kind {
                Some(kind) => {
                    read_one(store, limits, &part, kind).await?;
                    tokio::time::sleep(REST).await;
                }
                None => unreadable.push(part),
            }
        }
        // Those never opened are set aside together: most are pictures.
        if !unreadable.is_empty() {
            let mut write = store.write().await?;
            for part in &unreadable {
                attachments::begin(&mut write, part).await?;
                attachments::finish(&mut write, part, None).await?;
            }
            write.commit().await?;
        }
    }
    Ok(dealt)
}

async fn read_one(
    store: &Store,
    limits: &Limits,
    part: &Unread,
    kind: Kind,
) -> Result<(), StoreError> {
    // Counted before the file is opened, so one that takes the process down is not tried for ever.
    let mut write = store.write().await?;
    attachments::begin(&mut write, part).await?;
    write.commit().await?;

    let text = match held_bytes(store, part).await? {
        Some(held) => {
            let (limits, name, size) = (limits.clone(), part.name.clone(), part.size);
            let place = match part.content {
                Content::InRaw(place) => Some(place),
                Content::Held(_) | Content::Remote(_) => None,
            };
            tokio::task::spawn_blocking(move || -> Option<String> {
                let bytes = match place {
                    Some(place) => inside(&held, place, name.as_deref(), size)?,
                    None => held,
                };
                attachment_text::text_of(kind, &bytes, &limits)
                    .or_log("an attached file was not read")
            })
            .await
            // A parser that panicked ends here, with this file.
            .or_log("an attached file could not be read")
            .flatten()
        }
        None => None,
    };

    let mut write = store.write().await?;
    attachments::finish(&mut write, part, text.as_deref()).await?;
    write.commit().await?;
    Ok(())
}

/// The stored bytes `part` is read from: its own, or those of the message it is inside. `None`
/// where they are gone, or the message is too large to open.
async fn held_bytes(store: &Store, part: &Unread) -> Result<Option<Vec<u8>>, StoreError> {
    let mut read = store.read().await?;
    let hash = match part.content {
        Content::Held(hash) => hash,
        Content::InRaw(_) => {
            let Some(raw) = part.raw else {
                return Ok(None);
            };
            let size = mail_store::blob::size(&mut read, &raw).await?;
            if size.is_none_or(|size| size > RAW_MOST) {
                return Ok(None);
            }
            raw
        }
        Content::Remote(_) => return Ok(None),
    };
    mail_store::blob::get(&mut read, &hash).await
}

/// The part called `name` of `size` bytes in the message `raw`: at `place` if it is still there,
/// as [`crate::attach::blob_of`] looks for it.
fn inside(raw: &[u8], place: u32, name: Option<&str>, size: u64) -> Option<Vec<u8>> {
    let mut parsed = mail_domain::mime::parse(raw).or_log("a message could not be opened")?;
    let same = |part: &mail_domain::mime::ParsedPart| {
        // a part kept with no name was parsed with an empty one
        part.name == name.unwrap_or("") && u64::try_from(part.bytes.len()).ok() == Some(size) // too long to count is not this one
    };
    let place = usize::try_from(place).ok(); // past any list is not found there
    let at = place
        .filter(|at| parsed.attachments.get(*at).is_some_and(same))
        .or_else(|| parsed.attachments.iter().position(same))?;
    Some(parsed.attachments.swap_remove(at).bytes)
}
