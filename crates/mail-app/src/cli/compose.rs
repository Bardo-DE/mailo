//! What the compose commands say: the draft they left behind and the command that finishes it.
//!
//! The rules live in [`mail_core::compose`], which hands back the draft and what was queued;
//! the words, and the `mailo` commands they point at, are this front-end's.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use mail_core::compose::{AttachedFile, Composed, Scheduled, SignatureChange};
use mail_domain::{Address, Draft, Mode, ReceiptRequest, SendState};
use mail_logic::when::HourCycle;

fn addresses(list: &[Address]) -> String {
    Address::join(list)
}

/// A new message, as `mailo compose` reports it.
pub fn composed(composed: &Composed) -> String {
    let draft = &composed.draft;
    let mut out = format!("draft {}\n", draft.id);
    putln!(out, "  to      {}", addresses(&draft.to));
    if !draft.cc.is_empty() {
        putln!(out, "  cc      {}", addresses(&draft.cc));
    }
    if !draft.bcc.is_empty() {
        putln!(out, "  bcc     {}", addresses(&draft.bcc));
    }
    putln!(
        out,
        "  subject {}",
        if draft.subject.is_empty() {
            "(none)"
        } else {
            &draft.subject
        }
    );
    if draft.receipt == ReceiptRequest::Requested {
        putln!(out, "  asks for a read receipt");
    }
    protection(&mut out, draft);
    if let Some(why) = &composed.refused {
        putln!(
            out,
            "  but it can't be sent that way yet: {}",
            super::remedy::told(why)
        );
    }
    putln!(out, "\nsend it with: mailo send {}", draft.id);
    out
}

/// What is done to `draft` when it is sent, a line for each scheme that does something.
fn protection(out: &mut String, draft: &Draft) {
    match draft.openpgp {
        None => {}
        Some(Mode::Sign) => {
            putln!(out, "  signed with OpenPGP when it is sent");
        }
        Some(Mode::Encrypt) => {
            putln!(out, "  encrypted with OpenPGP when it is sent");
        }
        Some(Mode::SignAndEncrypt) => {
            putln!(out, "  signed and encrypted with OpenPGP when it is sent");
        }
    }
    match draft.smime {
        None => {}
        Some(Mode::Sign) => {
            putln!(out, "  signed with S/MIME when it is sent");
        }
        Some(Mode::Encrypt) => {
            putln!(out, "  encrypted with S/MIME when it is sent");
        }
        Some(Mode::SignAndEncrypt) => {
            putln!(out, "  signed and encrypted with S/MIME when it is sent");
        }
    }
}

/// A reply, as `mailo reply` reports it.
pub fn replied(draft: &Draft) -> String {
    let mut out = format!("draft {}\n", draft.id);
    putln!(out, "  to      {}", addresses(&draft.to));
    if !draft.cc.is_empty() {
        putln!(out, "  cc      {}", addresses(&draft.cc));
    }
    putln!(out, "  subject {}", draft.subject);
    protection(&mut out, draft);
    if draft.to.is_empty() && draft.cc.is_empty() {
        // `Draft::reply_to` drops your own address from the recipients, which is right — a reply
        // to something you sent has nobody left to go to. Saying "send it with: …" anyway meant
        // the next command failed with "cannot build a message with no recipients", and the CLI
        // has no way to add one, so the advice was not merely useless but unfollowable.
        putln!(
            out,
            "\nnobody to send this to: the only address on the original was your own. \
             Open it in the composer to add a recipient."
        );
    } else {
        putln!(out, "\nsend it with: mailo send {}", draft.id);
    }
    out
}

/// A forward, as `mailo forward` reports it.
pub fn forwarded(draft: &Draft) -> String {
    let mut out = format!("draft {}\n", draft.id);
    putln!(out, "  to      {}", addresses(&draft.to));
    putln!(out, "  subject {}", draft.subject);
    for attachment in &draft.attachments {
        putln!(out, "  attached {}", attachment.name);
    }
    putln!(out, "\nsend it with: mailo send {}", draft.id);
    out
}

/// A send that was queued, as `mailo send` reports it.
pub fn queued(draft: &Draft, post: &mail_domain::mime::Posting) -> String {
    let mut out = format!("queued {} for delivery\n", draft.id);
    putln!(out, "  from    {}", post.mail_from);
    putln!(out, "  to      {}", post.rcpt_to.join(", "));
    putln!(out, "  subject {}", draft.subject);
    putln!(out, "\ndeliver it with: mailo sync");
    out
}

/// A send held for later, as `mailo send --at` reports it, the time written in `zone` as the
/// window writes it, against `now`.
pub fn scheduled(
    held: &Scheduled,
    now: Timestamp,
    zone: &jiff::tz::TimeZone,
    clock: HourCycle,
) -> String {
    let Scheduled { draft, post, at } = held;
    let when = mail_logic::when::upcoming(*at, now, zone, clock);
    let mut out = format!("{} will leave at {when}\n", draft.id);
    putln!(out, "  from    {}", post.mail_from);
    putln!(out, "  to      {}", post.rcpt_to.join(", "));
    putln!(out, "  subject {}", draft.subject);
    putln!(
        out,
        "\nit is sent with the first `mailo sync` after then, or on the minute from a running \
         `mailo watch`.\ntake it back before then with: mailo unsend {}",
        draft.id
    );
    out
}

/// A send taken back, as `mailo unsend` reports it.
pub fn unsent(back: &Draft) -> String {
    format!(
        "{} is a draft again and will not be sent.\nsend it with: mailo send {}\n",
        back.id, back.id
    )
}

/// Every draft and where it got to, as `mailo drafts` lists them.
pub fn drafts(drafts: &[Draft], now: Timestamp, clock: HourCycle) -> String {
    drafts_in(drafts, now, &TimeZone::system(), clock)
}

/// The same, with the zone a scheduled send's time is written in named.
pub fn drafts_in(
    drafts: &[Draft],
    now: Timestamp,
    zone: &jiff::tz::TimeZone,
    clock: HourCycle,
) -> String {
    let mut out = String::new();
    for draft in drafts {
        put!(
            out,
            "{}  {:<9}  {}",
            draft.id,
            draft.state.word(),
            mail_domain::subject_or_none(&draft.subject)
        );
        if let SendState::Scheduled { at } = draft.state {
            put!(
                out,
                "  (leaves {})",
                mail_logic::when::upcoming(at, now, zone, clock)
            );
        }
        out.push('\n');
    }
    if out.is_empty() {
        out.push_str("no drafts.\n");
    }
    out
}

/// What a draft is carrying, as `mailo attached` lists it.
pub fn attached(files: &[AttachedFile]) -> String {
    if files.is_empty() {
        return "nothing attached to that draft\n".to_owned();
    }
    let mut out = String::new();
    for (index, file) in files.iter().enumerate() {
        let size = file
            .size
            .map(mail_domain::human_size)
            .unwrap_or_else(|| "missing".to_owned());
        putln!(out, "  {index}  {:>9}  {}  {}", size, file.mime, file.name);
    }
    out
}

/// A signature set or cleared, as `mailo signature` reports it.
pub fn signature(change: &SignatureChange) -> String {
    if change.set {
        format!("signature set for {}\n", change.email)
    } else {
        format!("signature cleared for {}\n", change.email)
    }
}
