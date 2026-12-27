//! Reading whether the mail already held came through a mailing list, from its stored bytes:
//! after mail is fetched, a batch at a time.
//!
//! Nothing is downloaded for it. What has been read is in the store, so a run takes up where the
//! last one stopped. Mail held by its headers alone says nothing until its body arrives, which
//! the ingest reads.

use std::sync::Arc;

use mail_domain::{Via, mailing_list};
use mail_store::{Store, StoreError, blob, message};
use tokio_util::sync::CancellationToken;

use crate::mail::Mail;
use crate::runtime::Logged;

/// How many messages are read between two writes.
/// An open window reads its lists again
/// after each write, so there are few.
const BATCH: usize = 512;

/// Reads what has not been read behind the operation that brought it.
pub(crate) fn read_later(mail: &Mail) {
    let store = Arc::clone(mail.store());
    mail.background().start(mail.runtime(), async move |stop| {
        read_held(&store, usize::MAX, &stop)
            .await
            .or_log("which mail came through a list could not be read");
    });
}

/// Reads at most `most` messages not yet read, ending after the batch it is at when told to
/// `stop`, and says how many it dealt with. One whose bytes are gone is passed over.
pub async fn read_held(
    store: &Store,
    most: usize,
    stop: &CancellationToken,
) -> Result<usize, StoreError> {
    let mut after = None;
    let mut dealt = 0;
    while dealt < most && !stop.is_cancelled() {
        let mut found = Vec::new();
        {
            let mut read = store.read().await?;
            // BATCH fits any integer.
            let wanted = u32::try_from(BATCH.min(most - dealt)).unwrap_or(u32::MAX);
            let batch = message::via_unread(&mut read, after, wanted).await?;
            let Some((last, _)) = batch.last() else {
                break;
            };
            after = Some(*last);
            dealt += batch.len();
            for (id, raw) in batch {
                let head = blob::before_cuts(&mut read, &raw, mailing_list::HEAD)
                    .await
                    .or_log("a message's bytes could not be read")
                    .flatten();
                found.extend(head.map(|head| (id, Via::of_message(&head))));
            }
        }
        let mut write = store.write().await?;
        for (id, via) in found {
            message::set_via(&mut write, id, via).await?;
        }
        write.commit().await?;
    }
    Ok(dealt)
}
