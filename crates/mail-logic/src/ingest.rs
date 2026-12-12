//! How a batch of what a server said is split to be written: in runs small enough that a write
//! queued behind it does not wait for the mailbox.

use mail_domain::{Ingest, UidValidity};

/// How many entries of an [`Ingest`] one transaction writes: messages, flags, label lists and
/// removals, counted alike.
///
/// A few hundred, the size of the fetch batches the scale tests time in milliseconds, so a
/// write queued behind an ingest waits that long and not for the mailbox.
pub const CHUNK: usize = 200;

/// `ingest` as a run of ingests of at most `size` entries, each written in its own transaction.
///
/// The entries keep their order — messages, then flags, then label lists, then removals — so a
/// flag still lands after the message it sits on, and a removal after the arrival it removes.
/// What may be split is what the batch was already made of: every entry is about one message,
/// and writing one is idempotent (a message is found by its key, an address is an upsert, the
/// address book counts a message once), so a crash between chunks leaves mail that the next pass
/// writes again rather than mail half-written. Each chunk refreshes the summaries and re-layers
/// the pending changes of the threads it touched before it commits, so a reader between chunks
/// sees whole threads with the user's changes on top, as it would between two ingests.
///
/// What is about the mailbox rather than a message goes where it has to:
/// - the `UIDVALIDITY` reset and the label definitions in the first chunk, before anything that
///   is addressed by a uid or names a label;
/// - the cursor in the last, so the place the next pass resumes from is never ahead of what is
///   stored. A pass that stops halfway resumes from the old cursor and refetches the rest.
pub fn chunks(ingest: Ingest, size: usize) -> Vec<Ingest> {
    let Ingest {
        mailbox,
        validity,
        cursor,
        messages,
        flags,
        labels,
        label_names,
        flag_colors,
        provider_threads,
        gone,
    } = ingest;
    let size = size.max(1);
    let entries = messages.len()
        + flags.len()
        + label_names.len()
        + flag_colors.len()
        + provider_threads.len()
        + gone.len();
    let count = entries.div_ceil(size).max(1);
    let mut out: Vec<Ingest> = (0..count)
        .map(|_| Ingest {
            mailbox: mailbox.clone(),
            validity: UidValidity::Same,
            cursor: None,
            messages: Vec::new(),
            flags: Vec::new(),
            labels: Vec::new(),
            label_names: Vec::new(),
            flag_colors: Vec::new(),
            provider_threads: Vec::new(),
            gone: Vec::new(),
        })
        .collect();
    // The n-th entry of the batch, across all four lists in order, goes in chunk n / size.
    let mut n = 0;
    let mut next = || {
        let at = n / size;
        n += 1;
        at
    };
    for message in messages {
        out[next()].messages.push(message);
    }
    for flag in flags {
        out[next()].flags.push(flag);
    }
    for named in label_names {
        out[next()].label_names.push(named);
    }
    for colour in flag_colors {
        out[next()].flag_colors.push(colour);
    }
    for thread in provider_threads {
        out[next()].provider_threads.push(thread);
    }
    for remote in gone {
        out[next()].gone.push(remote);
    }
    out[0].validity = validity;
    out[0].labels = labels;
    out[count - 1].cursor = cursor;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::{MailboxRef, RemoteRef};

    fn removals(count: usize, validity: UidValidity) -> Ingest {
        Ingest {
            mailbox: MailboxRef {
                account: mail_domain::testing::account(),
                path: "INBOX".to_owned(),
            },
            validity,
            cursor: None,
            messages: Vec::new(),
            flags: Vec::new(),
            labels: Vec::new(),
            label_names: Vec::new(),
            flag_colors: Vec::new(),
            provider_threads: Vec::new(),
            gone: (0..count)
                .map(|n| RemoteRef::Pop {
                    uidl: n.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_batch_is_split_in_runs_of_at_most_the_size_and_none_is_lost() {
        let chunks = chunks(removals(2 * CHUNK + 50, UidValidity::Reset), CHUNK);
        let sizes: Vec<usize> = chunks.iter().map(|c| c.gone.len()).collect();
        assert_eq!(sizes, [CHUNK, CHUNK, 50]);
        // The reset goes first, before anything addressed by a uid.
        assert_eq!(chunks[0].validity, UidValidity::Reset);
        assert!(chunks[1..].iter().all(|c| c.validity == UidValidity::Same));
    }

    #[test]
    fn a_small_or_empty_batch_is_one_run() {
        assert_eq!(chunks(removals(0, UidValidity::Same), CHUNK).len(), 1);
        assert_eq!(chunks(removals(CHUNK, UidValidity::Same), CHUNK).len(), 1);
        assert_eq!(
            chunks(removals(CHUNK + 1, UidValidity::Same), CHUNK).len(),
            2
        );
    }
}
