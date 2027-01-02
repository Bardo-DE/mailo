//! What composing decides with no store: how large a message is against what its server takes, what
//! a reply answers and quotes, how a stored draft opens as a document, what a file is called by its
//! name. Keeping a draft, queueing a send and reading the account it leaves from are `mail-core`'s.

pub mod addresses;
pub mod doc;
mod passed_on;
pub mod weight;

use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    Attachment, DraftId, Inline, PartContent, PendingAttachment, ReplyScope, Section,
};
use weight::{HEADERS, Measure, Said, SendLimit};

pub use passed_on::{fitting, passed_on};

/// Where a message puts the address it leaves from, for a copy to come back to its sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Myself {
    Cc,
    Bcc,
}

/// What the person chose about the messages they start, which every way of starting one is given.
///
/// There is no default: a caller has read the person's settings, or says that what it starts is
/// nobody's ([`Writing::PLAIN`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Writing {
    /// The address, an account's own or an alias, a new message leaves from when nothing about it
    /// says; `None` for no choice.
    pub from: Option<String>,
    /// Whether, and where, a message starts with the address it leaves from.
    pub copy_myself: Option<Myself>,
    /// Where a reply's signature goes.
    pub signature: crate::signature::Placement,
    /// How a forwarded message that has formatting is passed on.
    pub forwards: Forwards,
    /// What a message is written as, by the person's setting. It decides whether a message
    /// started with a signature that holds pictures has the HTML to show them in.
    pub format: Written,
    /// Whether a reply is written as the message it answers was, whatever `format` says.
    pub replies: Replies,
}

/// What a reply's format follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replies {
    /// The message it answers, where that can be read; else [`Writing::format`].
    AsOriginal,
    /// [`Writing::format`], as any other message.
    AsChosen,
}

/// How a forward passes on a message that was sent with HTML. One of plain text alone goes as
/// text either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forwards {
    /// Its formatting, links and pictures go under what is written, as they were.
    AsItWas,
    /// Its text goes under what is written, for a person who writes plain text.
    AsText,
}

impl Writing {
    /// A message a program starts, by a rule say: no choice of the person's applies.
    pub const PLAIN: Writing = Writing {
        from: None,
        copy_myself: None,
        signature: crate::signature::Placement::BelowQuote,
        forwards: Forwards::AsItWas,
        format: Written::Rich,
        replies: Replies::AsChosen,
    };
}

/// The most a single message may carry, before base64 expands it, where its account's server
/// has said no limit.
///
/// Encoding inflates by four bytes for every three, so this is about 27 MiB on the wire, which
/// is over the 25 MB Gmail and most of the rest refuse at. The check is here rather than at send
/// because the answer has to arrive while the file is being attached: a refusal at Send is one
/// that comes after the message is written, and there is nothing useful to do with it then.
pub const ATTACHMENT_BUDGET: u64 = 20 * 1024 * 1024;

/// The most the files of a message may come to, in their own bytes, on an account whose limit
/// is `limit`: what is passed on with a forward. What the server said, less what base64 and its
/// line breaks add where the limit counts the message as it goes; [`ATTACHMENT_BUDGET`] where
/// nothing was said.
pub fn carry_budget(limit: SendLimit) -> u64 {
    match (limit.said, limit.measure) {
        (Said::Usual, _) => ATTACHMENT_BUDGET,
        (Said::Server | Said::Graph, Measure::Content) => limit.octets,
        // 57 bytes go as 76 characters and a line break (RFC 2045 §6.8).
        (Said::Server | Said::Graph, Measure::Wire) => {
            limit.octets.saturating_sub(HEADERS) / 78 * 57
        }
    }
}

/// The most the files a person attaches may come to: [`carry_budget`] where the server takes
/// more than [`ATTACHMENT_BUDGET`]. A server that takes less refuses nothing here, as pictures
/// can still be sent smaller: the composer warns before Send ([`weight::fit`]).
pub fn attach_cap(limit: SendLimit) -> u64 {
    carry_budget(limit).max(ATTACHMENT_BUDGET)
}

/// The sections of `attachments`, still on the server, that a forward within `budget` is worth
/// downloading: the files first, then the pictures the message's HTML may draw. A part on the
/// server states its encoded size, so half of it counts: never more than the file will be, and
/// one that turns out too large is left behind when it is here.
pub fn forward_fetches(attachments: &[Attachment], budget: u64) -> Vec<Section> {
    let files = attachments.iter().filter(|a| a.inline == Inline::Attached);
    let pictures = attachments.iter().filter(|a| a.inline != Inline::Attached);
    let mut total = 0u64;
    let mut wanted = Vec::new();
    for a in files.chain(pictures) {
        let (size, section) = match &a.content {
            PartContent::Remote { section } => (a.size / 2, Some(section)),
            PartContent::Held(_) | PartContent::Inside { .. } => (a.size, None),
        };
        let with = total.saturating_add(size);
        if with <= budget {
            total = with;
            wanted.extend(section.cloned());
        }
    }
    wanted
}

/// The names of the parts of a message, its `original` ones, that a forward does not pass on, in
/// the message's order: a file not among those it is `carrying`, and, where it passes the
/// message's HTML on (`passed`, with the pictures that go with it), a picture that HTML names and
/// does not have. A picture no HTML passed on names is not a file.
pub fn left_behind(
    original: &[Attachment],
    carrying: &[PendingAttachment],
    passed: Option<(&str, &[PendingAttachment])>,
) -> Vec<String> {
    let mut carried: Vec<&str> = carrying
        .iter()
        .filter(|a| a.cid.is_none())
        .map(|a| a.name.as_str())
        .collect();
    original
        .iter()
        .filter(|a| match &a.inline {
            Inline::Attached => match carried.iter().position(|name| *name == a.name) {
                Some(at) => {
                    carried.remove(at);
                    false
                }
                None => true,
            },
            Inline::Embedded { cid } => passed.is_some_and(|(html, pictures)| {
                mail_domain::mime::names_cid(html, cid.as_str())
                    && !pictures.iter().any(|kept| kept.cid.as_ref() == Some(cid))
            }),
        })
        .map(|a| a.name.clone())
        .collect()
}

/// What to call the content of a file, from its name.
///
/// `mime_guess`'s table and `application/octet-stream` for everything else, rather than a
/// dependency that sniffs content. The receiving client re-sniffs anyway, the honest fallback is
/// never wrong — it says "bytes", which they are — and a `Mime` is a well-formed media type by
/// construction, so a wrong guess here cannot forge a header. A saved message (`.eml`) is `message/rfc822`, which the recipient's client shows as the message
/// it is and `mail_domain::mime::build` sends under an encoding RFC 2046 allows.
pub fn media_type_of(name: &str) -> mime::Mime {
    mime_guess::from_path(name).first_or_octet_stream()
}

/// Whether a file named `name` is a picture the body can show (`attach_inline` takes it): by
/// its name, as everything here that types a file does.
pub fn shows_inline(name: &str) -> bool {
    mail_domain::embeddable(&media_type_of(name)).is_some()
}

/// When a queued message may leave the outbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaves {
    /// As soon as a pass drains the outbox.
    Now,
    /// Not before this instant. The draft shows [`SendState::Scheduled`] until it goes.
    At(Timestamp),
}

/// The media type an attached message goes as.
pub const ENCLOSED: &str = "message/rfc822";

/// Whom an answer goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// A reply to the sender, or to everyone, as [`Draft::reply_to`] addresses it.
    Scope(ReplyScope),
    /// A reply to the list the message came through, at the address its `List-Post` names
    /// (RFC 2369 §3.4), and to nobody else: the person who wrote to the list reads it there.
    List,
}

/// What an answer quotes beneath its attribution line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quote<'a> {
    /// The original's whole text part.
    Whole,
    /// Only this, the text the person had selected in the original when they asked to reply.
    /// Blank is [`Quote::Whole`]: a selection of nothing but space is a click, not a choice.
    Selection(&'a str),
}

/// A redirect that is queued: whom it goes to, and what it takes to withdraw it
/// ([`withdraw_redirect`]) while its grace period runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirected {
    /// The addresses of the envelope, blind ones too.
    pub to: Vec<String>,
    pub account: AccountId,
    /// The id its outbox entry is keyed by. No draft has it.
    pub draft: DraftId,
    /// When it was redirected.
    pub at: Timestamp,
}

/// What a message's body was written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// It has an HTML part: formatting, with or without a plain copy beside it.
    Rich,
    /// Plain text alone.
    Plain,
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::BlobHash;

    const MB: u64 = 1024 * 1024;

    fn part(name: &str, size: u64, content: PartContent) -> Attachment {
        Attachment {
            name: name.to_owned(),
            mime: media_type_of(name),
            size,
            content,
            inline: Inline::Attached,
        }
    }

    fn here() -> PartContent {
        PartContent::Held(BlobHash::of(b"part"))
    }

    fn there(section: &str) -> PartContent {
        PartContent::Remote {
            section: section.parse().unwrap(),
        }
    }

    #[test]
    fn a_said_limit_takes_the_place_of_the_budget() {
        let server = |octets| SendLimit {
            octets,
            measure: Measure::Wire,
            said: Said::Server,
        };
        let graph = SendLimit {
            octets: 150 * MB,
            measure: Measure::Content,
            said: Said::Graph,
        };
        // (limit, what a forward carries, what a person may attach)
        let cases = [
            (SendLimit::USUAL, ATTACHMENT_BUDGET, ATTACHMENT_BUDGET),
            (graph, 150 * MB, 150 * MB),
            (server(78_000 + HEADERS), 57_000, ATTACHMENT_BUDGET),
            (server(78 * MB + HEADERS), 57 * MB, 57 * MB),
            (server(0), 0, ATTACHMENT_BUDGET),
        ];
        for (limit, carried, attached) in cases {
            assert_eq!(carry_budget(limit), carried, "{limit:?}");
            assert_eq!(attach_cap(limit), attached, "{limit:?}");
        }
        // What fits the budget goes within the limit once encoded.
        let limit = server(30 * MB);
        assert!(mail_domain::mime::base64_len(carry_budget(limit)) + HEADERS <= limit.octets);
    }

    #[test]
    fn only_parts_that_could_go_are_downloaded() {
        let parts = [
            part("here.bin", 40, here()),
            part("small.bin", 60, there("2")),
            part("huge.bin", 900, there("3")),
            part("last.bin", 40, there("4")),
        ];
        let wanted: Vec<Section> = vec!["2".parse().unwrap(), "4".parse().unwrap()];
        assert_eq!(forward_fetches(&parts, 100), wanted);
    }

    #[test]
    fn what_a_forward_does_not_carry_is_named() {
        let pending = |name: &str| PendingAttachment {
            name: name.to_owned(),
            mime: media_type_of(name),
            blob: BlobHash::of(b"part"),
            cid: None,
        };
        let mut drawn = part("logo.png", 1, here());
        drawn.inline = Inline::Embedded {
            cid: mail_domain::ContentId::parse("logo@example.test").unwrap(),
        };
        let original = [
            part("a.pdf", 1, here()),
            part("a.pdf", 1, there("3")),
            drawn,
            part("film.mov", 1, there("4")),
        ];
        assert_eq!(
            left_behind(&original, &[pending("a.pdf")], None),
            ["a.pdf", "film.mov"]
        );
        let all = [pending("a.pdf"), pending("a.pdf"), pending("film.mov")];
        assert!(left_behind(&original, &all, None).is_empty());
        // HTML passed on that names the picture and does not have it.
        let html = "<img src=\"cid:logo@example.test\">";
        assert_eq!(
            left_behind(&original, &all, Some((html, &[]))),
            ["logo.png"]
        );
        let mut kept = pending("logo.png");
        kept.cid = mail_domain::ContentId::parse("logo@example.test");
        assert!(left_behind(&original, &all, Some((html, &[kept]))).is_empty());
        assert!(left_behind(&original, &all, Some(("<p>no picture</p>", &[]))).is_empty());
    }
}
