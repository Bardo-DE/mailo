//! Printing: a message or a thread as one self-contained HTML document.
//!
//! The document itself is [`mail_logic::reader::print`], which is pure. This module is the part that
//! reads the store — which messages, their stored bytes — and the part that writes a file.
//! The window prints the same [`document`], as a PDF made by the UI kit (`ui/print/paper.rs`), which
//! adds its named faces ([`document_with`]) and, for a conversation whose remote images the
//! reader consented to, those images ([`Pictures`]).

use crate::message::MessageError;
use mail_logic::html_document::{LABELS, Pictures, Printed};

use crate::error::CoreError;
use crate::error::Logged;
use jiff::Timestamp;
use mail_domain::mime::Parsed;
use mail_domain::{Message, MessageId, ThreadId};
use mail_logic::reader::{Options, Pages, Printable, Remote};
use mail_logic::when::HourCycle;
use mail_store::{Reads, Store};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The messages `id` names, oldest first.
///
/// `id` is tried as a message first and then as a thread, because both print as a uuid and
/// the person should not have to say which one they copied — as `mailo unsubscribe` does.
pub async fn messages(reads: &mut impl Reads, id: uuid::Uuid) -> Result<Vec<Message>, CoreError> {
    if let Some(message) = crate::read::message(reads, MessageId::from_uuid(id)).await? {
        return Ok(vec![message]);
    }
    let thread = crate::read::thread(reads, ThreadId::from_uuid(id))
        .await?
        .ok_or_else(|| CoreError::from(MessageError::NeitherMessageNorThread(id)))?;
    let mut messages: Vec<Message> = Vec::with_capacity(thread.messages.len());
    for id in thread.messages {
        messages.extend(
            crate::read::message(reads, id)
                .await
                .or_log("a message could not be read")
                .flatten(),
        );
    }
    // A conversation reads in the order it was written.
    messages.sort_by_key(|message| message.date);
    if messages.is_empty() {
        return Err(CoreError::from(MessageError::EmptyThread(id)));
    }
    Ok(messages)
}

/// The printable document for a message or thread, dates in `zone` and hours as `clock` writes
/// them.
pub async fn document(
    store: &Store,
    id: uuid::Uuid,
    zone: &jiff::tz::TimeZone,
    now: Timestamp,
    pages: Pages,
    clock: HourCycle,
) -> Result<Printed, CoreError> {
    let messages = messages(&mut store.read().await?, id).await?;
    Ok(of_messages(store, &messages, zone, now, pages, clock).await)
}

/// The document's options for `pages`, with the hours as `clock` writes them: the rest as
/// [`Options::new`] has them.
pub fn options(pages: Pages, clock: HourCycle) -> Options<'static> {
    Options {
        clock,
        ..Options::new(pages, LABELS)
    }
}

/// [`document`] for messages already in hand, in the order given.
///
/// For the window, which holds the open thread's messages already.
pub async fn of_messages(
    store: &Store,
    messages: &[Message],
    zone: &jiff::tz::TimeZone,
    now: Timestamp,
    pages: Pages,
    clock: HourCycle,
) -> Printed {
    of_messages_with(store, messages, zone, now, &options(pages, clock), None).await
}

/// [`of_messages`], made as `options` say, with the consented messages' remote images drawn
/// when `pictures` fetches them. Without `pictures` nothing is fetched and every remote image
/// is named, as [`of_messages`] does. Reads the stored mail, and fetches.
pub async fn of_messages_with(
    store: &Store,
    messages: &[Message],
    zone: &jiff::tz::TimeZone,
    now: Timestamp,
    options: &Options<'_>,
    pictures: Option<&Pictures<'_>>,
) -> Printed {
    let parsed: Vec<Option<Parsed>> = match store
        .read()
        .await
        .or_log("the stored mail could not be read to print")
    {
        Some(mut read) => {
            let mut parsed = Vec::with_capacity(messages.len());
            for message in messages {
                parsed.push(parse_body(&mut read, message).await);
            }
            parsed
        }
        // Without the stored bytes every message prints from its own fields.
        None => messages.iter().map(|_| None).collect(),
    };
    let consented: Vec<bool> = messages
        .iter()
        .map(|message| pictures.is_some_and(|pictures| (pictures.consented)(message.id)))
        .collect();
    let none = BTreeMap::new();
    let fetched = match pictures {
        Some(pictures) if consented.contains(&true) => {
            let wanted =
                mail_logic::reader::remote_images(&documents(messages, &parsed, &consented, &none));
            if wanted.is_empty() {
                none.clone()
            } else {
                (pictures.fetch)(&wanted)
            }
        }
        _ => none,
    };
    Printed {
        subject: messages
            .first()
            .map(|message| message.subject.clone())
            // a conversation with no messages has an empty subject
            .unwrap_or_default(),
        html: mail_logic::reader::print_with(
            &documents(messages, &parsed, &consented, &fetched),
            zone,
            now,
            options,
        ),
    }
}

/// Each message as a document: a consented one's remote images drawn from `fetched`, every other
/// one's named.
fn documents<'a>(
    messages: &'a [Message],
    parsed: &'a [Option<Parsed>],
    consented: &[bool],
    fetched: &'a BTreeMap<String, String>,
) -> Vec<Printable<'a>> {
    messages
        .iter()
        .zip(parsed)
        .zip(consented)
        .map(|((message, parsed), consented)| Printable {
            message,
            parsed: parsed.as_ref(),
            remote: if *consented {
                Remote::Allowed(fetched)
            } else {
                Remote::Blocked
            },
        })
        .collect()
}

/// [`document`], made as [`of_messages_with`] makes it.
pub async fn document_with(
    store: &Store,
    id: uuid::Uuid,
    zone: &jiff::tz::TimeZone,
    now: Timestamp,
    options: &Options<'_>,
    pictures: Option<&Pictures<'_>>,
) -> Result<Printed, CoreError> {
    let messages = messages(&mut store.read().await?, id).await?;
    Ok(of_messages_with(store, &messages, zone, now, options, pictures).await)
}

/// The message's stored bytes, parsed; `None` for the cases the reader also falls back on.
async fn parse_body(reads: &mut impl Reads, message: &Message) -> Option<Parsed> {
    let raw = message.body.raw()?;
    let bytes = mail_store::blob::get(reads, &raw)
        .await
        .or_log("a message's bytes could not be read")??;
    // a message that does not parse has nothing to print
    mail_domain::mime::parse(&bytes).ok()
}

/// The longest subject, in bytes, a file name keeps.
const MAX_STEM: usize = 200;

/// The file name a printout of `subject` gets: the subject, made safe the way an attachment's
/// name is, with `.html` on the end.
///
/// A slash in a subject is punctuation (`Q1/Q2 figures`), not a directory, so it becomes a
/// dash before [`mail_logic::attach::safe_name`] would otherwise keep only what follows it.
pub fn file_name(subject: &str) -> String {
    file_name_with(subject, "html")
}

/// [`file_name`] with `extension` (`html`, `pdf`) on the end instead.
pub fn file_name_with(subject: &str, extension: &str) -> String {
    let flat: String = subject
        .trim()
        .chars()
        .map(|c| if matches!(c, '/' | '\\') { '-' } else { c })
        .collect();
    let stem = flat.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = if stem.is_empty() { "message" } else { stem };
    // Short enough that `.html` and a ` (999)` both still fit in a 255-byte name, so neither
    // is what gets cut.
    let mut short = String::new();
    for c in stem.chars() {
        if short.len() + c.len_utf8() > MAX_STEM {
            break;
        }
        short.push(c);
    }
    mail_logic::attach::safe_name(&format!("{}.{extension}", short.trim_end()))
}

/// Write `printed` into `dir` under its subject's name, never over a file already there.
///
/// `create_new` rather than a check and then a write: the name is only free if claiming it
/// succeeds.
pub fn write_into(dir: &Path, printed: &Printed) -> Result<PathBuf, CoreError> {
    write_file_into(dir, &printed.subject, "html", printed.html.as_bytes())
}

/// [`write_into`] for any printout of `subject`: `bytes`, in a file ending `.{extension}`.
pub fn write_file_into(
    dir: &Path,
    subject: &str,
    extension: &str,
    bytes: &[u8],
) -> Result<PathBuf, CoreError> {
    crate::attach::create_unique(dir, &file_name_with(subject, extension), bytes)
}
