//! Composing from the command line: reply, send, and what is waiting.
//!
//! Split from [`crate::cli`] because these three are the only commands that *write* mail, and
//! because the interesting part is not the parsing — it is that "send" means "freeze the bytes
//! and queue them", never "open a connection". A send that depended on the network being up at
//! the moment the user pressed the key would lose the message on a train.

use crate::account::AccountError;
use crate::attach::AttachError;
use crate::error::{CoreError, Logged};
use crate::write::CommitError;
use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::compose::doc::doc_of;
use mail_logic::draft_copy::Wanted;
use mail_logic::editor::{FORWARDED, apply, plain_to_flowed, to_html};
use mail_logic::picture::PictureSize;
use mail_logic::signature::{Placement, pictures_of as pictures_of_signature, swap};
use mail_logic::snooze::TimeError;
use mail_store::{Reads, Store, StoreError, Write};

/// The recipient box's two directions: [`mail_logic::compose::addresses`], with the error a
/// caller of the core shows.
pub mod addresses {
    use crate::error::CoreError;
    use mail_domain::Address;

    /// Parse a recipient box into addresses. See [`Address::parse_list`] for what it accepts.
    pub fn parse_addresses(input: &str) -> Result<Vec<Address>, CoreError> {
        Ok(mail_logic::compose::addresses::parse_addresses(input)?)
    }
}
mod enclosed;
mod error;
mod format;
pub mod freeze;
mod modes;
mod pictures;
mod submit;
mod weight;
pub use enclosed::{Carry, draft_forward_attached, eml_name, rebuilt};
pub use error::DraftError;
pub use format::written_as;
use mail_logic::compose::{
    Answer, Forwards, Leaves, Myself, Quote, Replies, Writing, Written, media_type_of,
};
pub(crate) use modes::draft_auto_reply;
pub use modes::{
    Saying, draft_again, draft_answer, draft_answer_in, list_post, redirect, withdraw_redirect,
};
pub use pictures::sized;
pub use weight::{
    attach_cap, can_ask_delivery_report, carry_budget, forward_fetches, left_behind, send_limit,
    weigh,
};

use crate::signature;

/// The message `id`, or the [`StoreError::NotFound`] that says there is none.
pub(crate) async fn message_of(
    reads: &mut impl Reads,
    id: MessageId,
) -> Result<Message, StoreError> {
    crate::read::message(reads, id)
        .await?
        .ok_or(StoreError::NotFound { what: "message" })
}

/// [`message_of`] for quoting: one an older reading found no words in is read again first.
async fn quotable(write: &mut Write, id: MessageId) -> Result<Message, StoreError> {
    crate::reread::read_first(write, id).await?;
    message_of(write, id).await
}

/// The draft `id`, or the [`StoreError::NotFound`] that says there is none.
pub(crate) async fn draft_of(reads: &mut impl Reads, id: DraftId) -> Result<Draft, StoreError> {
    crate::read::draft(reads, id)
        .await?
        .ok_or(StoreError::NotFound { what: "draft" })
}

/// What a refused commit means to a caller that made its decision in one transaction, over
/// what that transaction read: nothing can have changed it, so [`CommitError::Stale`] says the
/// draft is changing under it, and a commit that placed nothing says the same of the queue.
pub(crate) fn committed(error: CommitError) -> CoreError {
    match error {
        CommitError::Stale => CoreError::from(DraftError::Changing),
        CommitError::NotQueued => CoreError::from(DraftError::NotQueued),
        CommitError::Store(error) => CoreError::from(error),
    }
}

/// Read one identity, or the account's default, out of the `identities` table.
///
/// The table rather than `AccountPlan.identities`, and that choice matters: a draft's
/// `identity` column is a foreign key into this table, so any draft that exists at all has a
/// row here. The plan's copy is written at account creation and can go stale — an account added
/// before identities were created at setup has neither, but one restored from a plan alone
/// would have a list the table does not back. Reading the side the constraint enforces means
/// the lookup cannot disagree with the row that let the draft be saved.
pub async fn identity_of(
    reads: &mut impl Reads,
    account: AccountId,
    wanted: Option<IdentityId>,
) -> Result<Identity, CoreError> {
    // The default first, and the id breaks the tie so an account with two alternates picks the
    // same one every time.
    let found = match wanted {
        Some(id) => mail_store::account::identity(reads, id).await?,
        None => mail_store::account::identities(reads, &account)
            .await?
            .into_iter()
            .next(),
    };
    found.ok_or_else(|| match wanted {
        Some(id) => CoreError::from(DraftError::IdentityGone { id }),
        None => CoreError::from(DraftError::NoIdentityToSendAs),
    })
}

/// Create and persist a reply to `message`, returning the draft.
///
/// The shared half of replying: the CLI formats the result as text and the shell opens a
/// composer on it. Both go through here, so the draft a window produces and the draft a command
/// produces are the same draft — including the quoting, which is the part most easily done two
/// different ways.
pub async fn draft_reply(
    write: &mut Write,
    message: MessageId,
    scope: ReplyScope,
    body: &str,
    now: Timestamp,
    writing: &Writing,
) -> Result<Draft, CoreError> {
    draft_reply_in(
        write,
        message,
        scope,
        body,
        now,
        &jiff::tz::TimeZone::system(),
        writing,
    )
    .await
}

/// The same, with the zone the attribution line is written in named.
///
/// Named rather than read from the machine, because the attribution line leaves this machine:
/// a test that let `Local` decide would assert whatever zone the test runner happens to be in,
/// and on a runner set to UTC that is the bug passing.
pub async fn draft_reply_in(
    write: &mut Write,
    message: MessageId,
    scope: ReplyScope,
    body: &str,
    now: Timestamp,
    zone: &jiff::tz::TimeZone,
    writing: &Writing,
) -> Result<Draft, CoreError> {
    draft_answer_in(
        write,
        message,
        Saying {
            to: Answer::Scope(scope),
            quote: Quote::Whole,
            body,
        },
        now,
        zone,
        writing,
    )
    .await
}

/// Create and persist a forward of `message`, addressed to `to`.
///
/// `Draft::forward_of` in `mail-domain` gives the shape; this supplies the half
/// `Draft::reply_to` also leaves to the caller, the rendering of the message being carried.
///
/// Recipients are a parameter rather than derived: a forward is *to* someone, and there is no
/// answer in the original that is not a guess. `Draft::forward_of` leaves them empty for that
/// reason and this fills them in from what the user said.
pub async fn draft_forward(
    write: &mut Write,
    message: MessageId,
    to: &[Address],
    body: &str,
    now: Timestamp,
    writing: &Writing,
) -> Result<Draft, CoreError> {
    let zone = jiff::tz::TimeZone::system();
    draft_forward_in(write, message, to, body, now, &zone, writing).await
}

/// The same, with the zone the forwarded header block is written in named.
///
/// Named for the reason [`draft_reply_in`] names it: the block leaves this machine, and a
/// function that reads the machine's zone can only be tested against whatever that machine is.
pub async fn draft_forward_in(
    write: &mut Write,
    message: MessageId,
    to: &[Address],
    body: &str,
    now: Timestamp,
    zone: &jiff::tz::TimeZone,
    writing: &Writing,
) -> Result<Draft, CoreError> {
    let original = quotable(write, message).await?;
    let answered = answering(write, &original).await;
    let identity = identity_of(write, original.account.clone(), answered).await?;
    // A forward is signed as a reply is, and above the forwarded block whatever a reply does:
    // the block is the message passed on, not a quotation under it.
    let signature = signature::default_for(write, identity.id, SignatureUse::Replies).await?;

    let mut draft = Draft::forward_of(&original, &identity, now);
    draft.to = to.to_vec();
    let (files, filled) = carried(write, &original).await;
    draft.attachments = files;
    let written = signed(body, signature.as_ref());
    let passed = match writing.forwards {
        Forwards::AsItWas => as_it_was(write, &original, zone, filled).await?,
        Forwards::AsText => None,
    };
    draft.text = plain_to_flowed(&match passed {
        Some(_) => written,
        None => forwarded(&written, &original, zone),
    });
    draft.original = passed;
    // A forward answers nothing: the setting alone says what it is written as.
    show_pictures(
        &mut draft,
        signature.as_ref(),
        Placement::AboveQuote,
        writing.format,
    );
    start(write, draft, &identity, body, writing).await
}

/// The files a forward passes on: `original`'s attachments that are held here, in order, while
/// they fit in what the account sends ([`carry_budget`]).
///
/// A picture the HTML embeds by `cid:` is not one: it goes with the HTML ([`as_it_was`]). A part
/// still on the server is left behind, as is one past the budget: the forward is still worth sending
/// without it, and whoever made it is told which ([`left_behind`]). What makes it downloads the
/// parts first ([`crate::SyncOps::ensure_to_forward`]). A rule's forward, which nobody reads
/// over, is not made without one ([`crate::rules::speak`]).
///
/// Only a part kept counts against the budget: one left behind takes nothing of it, so a smaller
/// part after it still goes. With the files, how many bytes they come to.
async fn carried(write: &mut Write, original: &Message) -> (Vec<PendingAttachment>, u64) {
    let budget = carry_budget(write, &original.account).await;
    let held: Vec<(usize, &Attachment)> = original
        .attachments
        .iter()
        .enumerate()
        .filter(|(_, a)| a.inline == Inline::Attached)
        .filter(|(_, a)| a.is_here())
        .collect();
    let mut blobs = Vec::with_capacity(held.len());
    for (index, _) in &held {
        blobs.push(
            crate::attach::blob_of(write, original, *index)
                .await
                .or_log("a part to forward could not be read"),
        );
    }
    let mut total = 0u64;
    let mut files = Vec::new();
    for ((_, a), blob) in held.into_iter().zip(blobs) {
        let with = total.saturating_add(a.size);
        if let Some(blob) = blob.filter(|_| with <= budget) {
            total = with;
            files.push(PendingAttachment {
                name: a.name.clone(),
                mime: a.mime.clone(),
                blob,
                cid: None,
            });
        }
    }
    (files, total)
}

/// `original` as it was, to go under what is written: its header lines and text, its HTML
/// sanitised as mail going out ([`mail_logic::compose::passed_on`]), and the pictures that HTML
/// names, which fit in what the account sends beside the `filled` bytes of files; the largest are
/// left out until they do. A picture still on the server is left out too.
///
/// `None` for a message with no HTML of its own, one whose bytes are gone, or whose HTML is too
/// large to go: it is passed on as text. The HTML is read from the message's bytes, so nothing
/// that was opened from an encrypted message goes this way.
async fn as_it_was(
    write: &mut Write,
    original: &Message,
    zone: &jiff::tz::TimeZone,
    filled: u64,
) -> Result<Option<Original>, CoreError> {
    let Some(raw) = original.body.raw() else {
        return Ok(None);
    };
    let Some(bytes) = mail_store::blob::readable(write, &raw).await? else {
        return Ok(None);
    };
    let Some(html) = mail_domain::mime::parse(&bytes)
        // Bytes that no longer read as a message have no HTML to pass on.
        .ok()
        .and_then(|parsed| parsed.html)
    else {
        return Ok(None);
    };
    let header = header_lines(original, zone);
    let Some(passed) = mail_logic::compose::passed_on(&header, &html) else {
        return Ok(None);
    };
    let text = plain_to_flowed(forwarded("", original, zone).trim_start());
    let budget = carry_budget(write, &original.account).await;
    let words = u64::try_from(passed.len().saturating_add(text.len())).unwrap_or(u64::MAX); // too large to go
    let Some(room) = budget.checked_sub(filled.saturating_add(words)) else {
        return Ok(None);
    };

    let mut held = Vec::new();
    for (index, a) in original.attachments.iter().enumerate() {
        let Inline::Embedded { cid } = &a.inline else {
            continue;
        };
        if !a.is_here() || !mail_domain::mime::names_cid(&passed, cid.as_str()) {
            continue;
        }
        let blob = crate::attach::blob_of(write, original, index)
            .await
            .or_log("a picture to forward could not be read");
        if let Some(blob) = blob {
            held.push((a, cid.clone(), blob));
        }
    }
    let sizes: Vec<u64> = held.iter().map(|(a, ..)| a.size).collect();
    let pictures = held
        .into_iter()
        .zip(mail_logic::compose::fitting(&sizes, room))
        .filter(|(_, kept)| *kept)
        .map(|((a, cid, blob), _)| PendingAttachment {
            name: a.name.clone(),
            mime: a.mime.clone(),
            blob,
            cid: Some(cid),
        })
        .collect();
    Ok(Some(Original {
        text,
        html: mail_store::blob::put(write, passed.as_bytes()).await?,
        pictures,
    }))
}

/// Every account that can send, as `(address, id)`, oldest first.
///
/// Oldest first rather than alphabetical so the list does not reorder itself when an account is
/// added — a picker whose first entry moves is a picker that sends from the wrong address.
///
/// Local folders are not one: they have no server to send through, so they are never offered
/// as a From, and a new message never starts on them.
pub async fn sending_accounts(reads: &mut impl Reads) -> Vec<(String, AccountId)> {
    let Some(accounts) = mail_store::account::list(reads)
        .await
        .or_log("the accounts to send from could not be read")
    else {
        return Vec::new();
    };
    // Only a plan that says Local is left out.
    accounts
        .into_iter()
        .filter(|account| account.plan.incoming.caps().has_server)
        .map(|account| (account.plan.address, account.id))
        .collect()
}

/// Which account a new message leaves from.
///
/// `wanted` is what the user said, matched on the account's address or one of its aliases. With
/// nothing said and one account configured the answer is obvious; with several it is the one
/// holding the address their settings choose, and with none chosen, or none at that address, this
/// refuses and lists them.
///
/// Refusing is the point. A reply inherits its account from the message it answers, so this is
/// the only place in the application where the sending address is a free choice — and a silent
/// default is a message that goes out from the wrong address, which is not a failure the sender
/// sees until someone replies to it.
pub async fn account_for(
    reads: &mut impl Reads,
    wanted: Option<&str>,
    writing: &Writing,
) -> Result<AccountId, CoreError> {
    let accounts = sending_accounts(reads).await;
    if accounts.is_empty() {
        return Err(CoreError::from(AccountError::NoAccounts));
    }
    // The accounts' own addresses first: an alias that is also another account's address means
    // that account.
    let aliases = alias_addresses(reads).await;
    let at = |address: &str| {
        accounts
            .iter()
            .chain(&aliases)
            .find(|(had, _)| had.eq_ignore_ascii_case(address.trim()))
            .map(|(_, id)| id.clone())
    };
    match wanted {
        Some(address) => at(address).ok_or_else(|| {
            CoreError::from(AccountError::Unknown {
                address: address.to_owned(),
                known: accounts.iter().map(|(a, _)| a.clone()).collect(),
            })
        }),
        None if accounts.len() == 1 => Ok(accounts[0].1.clone()),
        None => writing.from.as_deref().and_then(at).ok_or_else(|| {
            CoreError::from(AccountError::Ambiguous {
                known: accounts.iter().map(|(a, _)| a.clone()).collect(),
            })
        }),
    }
}

/// The addresses the sending accounts send as besides their own, their aliases, each with its
/// account.
pub async fn alias_addresses(reads: &mut impl Reads) -> Vec<(String, AccountId)> {
    sending_identities(reads)
        .await
        .into_iter()
        .filter(|identity| identity.default == IsDefault::Alternate)
        .map(|identity| (identity.from.email.to_string(), identity.account))
        .collect()
}

/// The identity a new message on `account` leaves from: the one at `address`, where the account
/// has it, else the account's own.
async fn identity_at(
    reads: &mut impl Reads,
    account: AccountId,
    address: Option<&str>,
) -> Result<Identity, CoreError> {
    let chosen = match address.map(str::trim) {
        Some(address) => mail_store::account::identities(reads, &account)
            .await?
            .into_iter()
            .find(|identity| identity.from.email.as_str().eq_ignore_ascii_case(address)),
        None => None,
    };
    match chosen {
        Some(identity) => Ok(identity),
        None => Ok(identity_of(reads, account, None).await?),
    }
}

/// Create and persist a message that answers nothing, returning the draft.
///
/// Mail written to someone who has not written first: a draft that is neither a reply nor a
/// forward.
///
/// Shaped like [`draft_reply`] deliberately — persisted immediately, returned whole — so the
/// composer opens on a draft that already exists and Discard has something to delete.
pub async fn draft_new(
    write: &mut Write,
    account: AccountId,
    to: &[Address],
    subject: &str,
    body: &str,
    now: Timestamp,
    writing: &Writing,
) -> Result<Draft, CoreError> {
    let identity = identity_at(write, account, writing.from.as_deref()).await?;
    let mut draft = Draft::blank(&identity, now);
    draft.to = to.to_vec();
    draft.subject = subject.to_owned();
    begun(
        write,
        draft,
        &identity,
        body,
        &[subject, body].concat(),
        writing,
    )
    .await
}

/// `draft`, a new message from `identity` with its recipients and subject on it, given its words
/// and saved: `body`, the signature, and nothing else. There is no original to quote and no
/// header block to write, which is the whole difference between this and an answer or a forward.
/// `words` is what of it the person wrote ([`start`]).
async fn begun(
    write: &mut Write,
    mut draft: Draft,
    identity: &Identity,
    body: &str,
    words: &str,
    writing: &Writing,
) -> Result<Draft, CoreError> {
    let (text, html) = signed_new(write, identity, body, writing.format).await?;
    draft.text = plain_to_flowed(&text);
    draft.html = html;
    start(write, draft, identity, words, writing).await
}

/// Create and persist the message a `mailto:` link asks for (RFC 6068), returning the draft.
///
/// [`draft_new`] with the link's copies and blind copies too, and signed the same way: the
/// person clicked a link to write to someone, and writes the rest themselves. It is only a
/// draft. Nothing a link says sends it, and it is opened in the composer for the person to read
/// before anything goes anywhere, which is where a `bcc` the link added is seen.
pub async fn draft_mailto(
    write: &mut Write,
    account: AccountId,
    link: &email_headers::MailtoUri,
    now: Timestamp,
    writing: &Writing,
) -> Result<Draft, CoreError> {
    let identity = identity_at(write, account, writing.from.as_deref()).await?;
    let mut draft = Draft::blank(&identity, now);
    draft.to = Address::all_in(&link.to);
    draft.cc = Address::all_in(&link.cc);
    draft.bcc = Address::all_in(&link.bcc);
    draft.subject = link.subject.clone();
    begun(write, draft, &identity, &link.body, "", writing).await
}

/// Create and persist a message whose every word is given, returning the draft.
///
/// [`draft_new`] without the signature: for a message a program reads rather than a person, such
/// as the one a list's software takes as an unsubscribe, where a signature is noise in a body
/// that may be parsed as commands. `identity` picks the address it leaves from; `None` is the
/// account's default.
pub async fn draft_exact(
    write: &mut Write,
    account: AccountId,
    identity: Option<IdentityId>,
    to: &[Address],
    subject: &str,
    body: &str,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let identity = identity_of(write, account, identity).await?;
    let mut draft = Draft::blank(&identity, now);
    draft.to = to.to_vec();
    draft.subject = subject.to_owned();
    draft.text = plain_to_flowed(body);
    save(write, &draft).await?;
    Ok(draft)
}

/// The address a message answering mail to `addressed` leaves from: the identity it reached,
/// else the account's default. What a `mailto:` unsubscribe is sent as, so the window can say it
/// before anything is sent.
pub async fn address_addressed(
    reads: &mut impl Reads,
    account: AccountId,
    addressed: &[Address],
) -> Result<Address, CoreError> {
    let wanted = identity_addressed(reads, account.clone(), addressed).await;
    identity_of(reads, account, wanted)
        .await
        .map(|identity| identity.from)
}

/// The identity of `account` that one of `addressed` names, if any.
///
/// Which address a message reached is which address is on the list, and a list's software
/// takes off the address that writes to it — so an unsubscribe sent from the default identity,
/// for mail that came to an alias, would leave the alias subscribed.
pub async fn identity_addressed(
    reads: &mut impl Reads,
    account: AccountId,
    addressed: &[Address],
) -> Option<IdentityId> {
    mail_store::account::identities(reads, &account)
        .await
        .or_log("the account's identities could not be read")?
        .into_iter()
        .find(|identity| addressed.iter().any(|a| a.email == identity.from.email))
        .map(|identity| identity.id)
}

/// The identity of `original`'s account that a reply to it, or a forward of it, leaves from:
/// the one that sent it, when it is the person's own, else the one it was addressed to; `None`,
/// the account's default, when it reached none of them by name (a list, a Bcc).
///
/// Mail that came to an alias is answered from the alias, as Apple Mail and Thunderbird answer
/// it: the person gave that address out, and an answer from another tells the correspondent an
/// address they were not given and puts the next message in a folder the alias's rules do not
/// see. The sender is asked first so that answering one's own sent message keeps its address.
pub(crate) async fn answering(reads: &mut impl Reads, original: &Message) -> Option<IdentityId> {
    let own = mail_store::account::identities(reads, &original.account)
        .await
        .or_log("the account's identities could not be read")?;
    // In the order the original names them, so mail To an alias and Cc the account's own
    // address is answered from the alias it was written to.
    original
        .from
        .iter()
        .chain(&original.to)
        .chain(&original.cc)
        .chain(&original.bcc)
        .find_map(|addressed| {
            own.iter()
                .find(|identity| identity.from.email == addressed.email)
        })
        .map(|identity| identity.id)
}

/// Every identity a message can leave from, by account oldest first and within an account its
/// own address first: what the composer's From offers.
///
/// Accounts as [`sending_accounts`] has them, so local folders are never one. An account whose
/// identities cannot be read offers none rather than hiding every other account's.
pub async fn sending_identities(reads: &mut impl Reads) -> Vec<Identity> {
    let accounts = sending_accounts(reads).await;
    let mut identities = Vec::new();
    for (_, account) in &accounts {
        identities.extend(
            mail_store::account::identities(reads, account)
                .await
                .or_log_default("an account's identities could not be read"),
        );
    }
    identities
}

/// Move a draft to `identity`, and to its account: what picking an address in From does.
///
/// [`move_draft_to`]'s rule holds: the identity is read before anything is written, so one that
/// is gone leaves the draft where it was. A draft already from it is returned as it is.
pub async fn move_draft_to_identity(
    write: &mut Write,
    draft: DraftId,
    identity: IdentityId,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let mut draft = draft_of(write, draft).await?;
    if draft.identity == identity {
        return Ok(draft);
    }
    let Some(chosen) = mail_store::account::identity(write, identity).await? else {
        return Err(CoreError::from(DraftError::IdentityGone { id: identity }));
    };
    // A copy to the address it was from ([`copied_to_sender`]) follows it to the new one: the person
    // wanted a copy, not a copy at the address they moved away from.
    if let Some(was) = mail_store::account::identity(write, draft.identity).await? {
        for list in [&mut draft.cc, &mut draft.bcc] {
            for address in list.iter_mut() {
                if address.email == was.from.email {
                    *address = chosen.from.clone();
                }
            }
        }
    }
    draft.account = chosen.account;
    draft.identity = chosen.id;
    draft.updated = now;
    save(write, &draft).await?;
    Ok(draft)
}

/// Put the address `draft` leaves from, `identity`'s, on its Cc or Bcc when the person asked for a
/// copy of what they write. Nothing changes when the address is on it already, and no Bcc is put
/// on a draft to be encrypted: encrypting refuses a blind recipient, and the copy filed in Sent is
/// encrypted to the sender.
fn copied_to_sender(draft: &mut Draft, identity: &Identity, writing: &Writing) {
    let already = draft
        .to
        .iter()
        .chain(&draft.cc)
        .chain(&draft.bcc)
        .any(|a| a.email == identity.from.email);
    let encrypted = draft
        .openpgp
        .or(draft.smime)
        .is_some_and(mail_domain::Mode::encrypts);
    match writing.copy_myself {
        Some(Myself::Cc) if !already => draft.cc.push(identity.from.clone()),
        Some(Myself::Bcc) if !already && !encrypted => draft.bcc.push(identity.from.clone()),
        Some(_) | None => {}
    }
}

/// Attach `bytes` to a draft under `name`.
///
/// Bytes rather than a path, because the window has a file chooser that hands over contents and
/// the command line has a path, and only one of those is I/O this function should be doing.
pub async fn attach_bytes(
    write: &mut Write,
    draft: DraftId,
    name: &str,
    bytes: &[u8],
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let mut draft = draft_of(write, draft).await?;
    if on_its_way(&draft.state) {
        return Err(CoreError::from(DraftError::OnItsWay));
    }
    // The name a file arrives under is the name it goes out under, and it is about to be a
    // header. `safe_name` is the same function that decides where an *incoming* attachment may
    // be written, so a `../` or a newline is refused in both directions by one rule.
    let name = mail_logic::attach::safe_name(name);

    let carried: u64 = attached_size(write, &draft).await;
    let total = carried.saturating_add(bytes.len() as u64);
    let cap = attach_cap(write, &draft.account).await;
    if total > cap {
        return Err(CoreError::from(DraftError::AttachmentsTooBig {
            total: mail_domain::human_size(total),
            limit: mail_domain::human_size(cap),
        }));
    }

    let blob = mail_store::blob::put(write, bytes).await?;
    draft.attachments.push(PendingAttachment {
        mime: media_type_of(&name),
        name,
        blob,
        cid: None,
    });
    draft.updated = now;
    save(write, &draft).await?;
    Ok(draft)
}

/// Put the image `bytes`, named `name`, on a draft to be shown in its body, and say the
/// `Content-ID` the body refers to it by (`ImageRef::of_cid`).
///
/// It is stored as any attachment is, under the same budget, and marked with its `Content-ID`
/// so `mail_domain::mime::build` sends it inside the HTML's `multipart/related` rather than as a file.
/// Only the types a reader draws inline are taken (`mail_domain::embeddable`: PNG, JPEG, GIF and
/// WebP, never SVG), and the pictures in one body together stay within what a draft reopens with
/// (`mail_domain::mime::INLINE_BUDGET`), so one put in is never missing when the draft comes back.
pub async fn attach_inline(
    write: &mut Write,
    draft: DraftId,
    name: &str,
    bytes: &[u8],
    now: Timestamp,
) -> Result<(Draft, mail_domain::ContentId), CoreError> {
    let mut draft = draft_of(write, draft).await?;
    if on_its_way(&draft.state) {
        return Err(CoreError::from(DraftError::OnItsWay));
    }
    let name = mail_logic::attach::safe_name(name);
    let Some(mime) = mail_domain::embeddable(&media_type_of(&name)) else {
        return Err(CoreError::from(DraftError::NotAnInlineImage { name }));
    };

    let carried: u64 = attached_size(write, &draft).await;
    let total = carried.saturating_add(bytes.len() as u64);
    let cap = attach_cap(write, &draft.account).await;
    if total > cap {
        return Err(CoreError::from(DraftError::AttachmentsTooBig {
            total: mail_domain::human_size(total),
            limit: mail_domain::human_size(cap),
        }));
    }
    // Measured as the reopened draft spends it: as base64.
    let sizes = sizes_of(write, draft.attachments.iter().filter(|a| a.cid.is_some())).await;
    let shown: u64 = sizes
        .into_iter()
        .flatten()
        .chain([bytes.len() as u64])
        .map(|size| size.div_ceil(3) * 4)
        .sum();
    if shown > mail_domain::mime::INLINE_BUDGET as u64 {
        return Err(CoreError::from(DraftError::InlineImagesTooBig {
            limit: mail_domain::human_size(mail_domain::mime::INLINE_BUDGET as u64 / 4 * 3),
        }));
    }

    let blob = mail_store::blob::put(write, bytes).await?;
    let cid = (1u32..)
        .find_map(|n| {
            let cid = mail_domain::ContentId::parse(&format!("img{n}.{}@mailo", draft.id))?;
            let taken = draft
                .attachments
                .iter()
                .any(|a| a.cid.as_ref() == Some(&cid));
            (!taken).then_some(cid)
        })
        // A draft holds far fewer than u32::MAX images, so a free number is always found.
        .expect("a free Content-ID among the draft's image numbers");
    draft.attachments.push(PendingAttachment {
        mime: mail_domain::media_type::parse(mime),
        name,
        blob,
        cid: Some(cid.clone()),
    });
    draft.updated = now;
    save(write, &draft).await?;
    Ok((draft, cid))
}

/// The images `draft` shows in its body, as the parts its stored HTML names them by: what the
/// composer reopens the body with. One the store no longer has is left out, and the body drops it.
pub async fn inline_parts(
    reads: &mut impl Reads,
    draft: &Draft,
) -> Vec<mail_domain::mime::ParsedPart> {
    pictures_of(reads, &draft.attachments).await
}

/// The HTML `original` passes on and the pictures it names, for the composer to draw. `None` when
/// its HTML cannot be read.
pub async fn passed_on_parts(
    reads: &mut impl Reads,
    original: &Original,
) -> Option<(String, Vec<mail_domain::mime::ParsedPart>)> {
    let html = crate::read::blob(reads, &original.html)
        .await
        .or_log("the message a draft passes on could not be read")?;
    // It was put as text.
    let html = String::from_utf8_lossy(&html).into_owned();
    Some((html, pictures_of(reads, &original.pictures).await))
}

/// Those of `attachments` that have a `Content-ID`, as parts to draw.
async fn pictures_of(
    reads: &mut impl Reads,
    attachments: &[PendingAttachment],
) -> Vec<mail_domain::mime::ParsedPart> {
    let inline: Vec<(&PendingAttachment, mail_domain::ContentId)> = attachments
        .iter()
        .filter_map(|a| Some((a, a.cid.clone()?)))
        .collect();
    let mut bytes = Vec::with_capacity(inline.len());
    for (a, _) in &inline {
        bytes.push(
            crate::read::blob(reads, &a.blob)
                .await
                .or_log("an inline image could not be read"),
        );
    }
    inline
        .into_iter()
        .zip(bytes)
        .filter_map(|((a, cid), bytes)| {
            Some(mail_domain::mime::ParsedPart {
                name: a.name.clone(),
                mime: a.mime.clone(),
                bytes: bytes?,
                inline: mail_domain::Inline::Embedded { cid },
                remote: None,
            })
        })
        .collect()
}

/// Read `path` and attach it.
pub async fn attach_file(
    write: &mut Write,
    draft: DraftId,
    path: &std::path::Path,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    // Checked before reading, so attaching a 4 GB file is an error rather than 4 GB of memory.
    let size = std::fs::metadata(path).map_err(CoreError::at(path))?.len();
    let account = draft_of(write, draft).await?.account;
    let cap = attach_cap(write, &account).await;
    if size > cap {
        return Err(CoreError::from(DraftError::FileTooBig {
            path: path.to_owned(),
            size: mail_domain::human_size(size),
            limit: mail_domain::human_size(cap),
        }));
    }
    let bytes = std::fs::read(path).map_err(CoreError::at(path))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "attachment".to_owned());
    attach_bytes(write, draft, &name, &bytes, now).await
}

/// Refuse `draft` when what it carries is more than its account sends, or its body's pictures
/// more than a reopened draft can draw.
pub(crate) async fn within_limits(reads: &mut impl Reads, draft: &Draft) -> Result<(), CoreError> {
    let total = attached_size(reads, draft).await;
    let cap = attach_cap(reads, &draft.account).await;
    if total > cap {
        return Err(CoreError::from(DraftError::AttachmentsTooBig {
            total: mail_domain::human_size(total),
            limit: mail_domain::human_size(cap),
        }));
    }
    // Measured as the reopened draft spends it: as base64.
    let shown: u64 = sizes_of(reads, draft.attachments.iter().filter(|a| a.cid.is_some()))
        .await
        .into_iter()
        .flatten()
        .map(|size| size.div_ceil(3) * 4)
        .sum();
    if shown > mail_domain::mime::INLINE_BUDGET as u64 {
        return Err(CoreError::from(DraftError::InlineImagesTooBig {
            limit: mail_domain::human_size(mail_domain::mime::INLINE_BUDGET as u64 / 4 * 3),
        }));
    }
    Ok(())
}

/// Take attachment `index` back off a draft.
///
/// The blob stays. It is content-addressed and shared — the same bytes may be an attachment on
/// a message that already went out — so removing the reference is the whole of the operation.
pub async fn detach(
    write: &mut Write,
    draft: DraftId,
    index: usize,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let mut draft = draft_of(write, draft).await?;
    if index >= draft.attachments.len() {
        return Err(CoreError::from(AttachError::NoAttachment {
            have: draft.attachments.len(),
            index,
        }));
    }
    draft.attachments.remove(index);
    draft.updated = now;
    save(write, &draft).await?;
    Ok(draft)
}

/// Take `file` off the draft: one of its files with those bytes and that name, as
/// [`attached_to`] lists them, when it carries `copies` of them, which is how many the person was
/// shown. With fewer, it has been taken off already and nothing is written, so a second press
/// does not take another file.
pub async fn detach_file(
    write: &mut Write,
    draft: DraftId,
    file: &Carried,
    copies: usize,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let stored = draft_of(write, draft).await?;
    if on_its_way(&stored.state) {
        return Err(CoreError::from(DraftError::OnItsWay));
    }
    let same: Vec<usize> = stored
        .attachments
        .iter()
        .enumerate()
        .filter(|(_, attachment)| {
            attachment.cid.is_none() && attachment.blob == file.blob && attachment.name == file.name
        })
        .map(|(index, _)| index)
        .collect();
    match same.last() {
        Some(&index) if same.len() >= copies => detach(write, draft, index, now).await,
        _ => Ok(stored),
    }
}

/// The bytes a draft is already carrying: its files, and the message it passes on.
///
/// `size` rather than `get`: measuring by reading would load every file already attached each
/// time another one is added, which on a message with three large files is three reads to
/// answer a question one column already holds.
async fn attached_size(reads: &mut impl Reads, draft: &Draft) -> u64 {
    let mut total = 0;
    for blob in draft.blobs() {
        let size = mail_store::blob::size(reads, &blob)
            .await
            .or_log("an attachment's size could not be read")
            .flatten();
        // One the store no longer has is nothing to send.
        total += size.unwrap_or(0);
    }
    total
}

/// The size of each of `attachments`' blobs, `None` for one that cannot be read.
async fn sizes_of<'a>(
    reads: &mut impl Reads,
    attachments: impl Iterator<Item = &'a PendingAttachment>,
) -> Vec<Option<u64>> {
    let mut sizes = Vec::new();
    for a in attachments {
        sizes.push(
            mail_store::blob::size(reads, &a.blob)
                .await
                .or_log("an attachment's size could not be read")
                .flatten(),
        );
    }
    sizes
}

/// One file in the composer's strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carried {
    /// Its bytes, which with its name say which file it is.
    pub blob: BlobHash,
    pub name: String,
    /// Ready to show, `missing` when the store no longer has the bytes.
    pub size: String,
}

/// What a draft carries, ready to show.
///
/// The sizes come from the store rather than from whatever was just handed over, so a file that
/// failed to store cannot appear in the list as though it had.
pub async fn attached_to(reads: &mut impl Reads, draft: &Draft) -> Vec<Carried> {
    // An image shown in the body is in the body, not in the list of files.
    let files: Vec<&PendingAttachment> = draft
        .attachments
        .iter()
        .filter(|a| a.cid.is_none())
        .collect();
    let sizes = sizes_of(reads, files.iter().copied()).await;
    files
        .into_iter()
        .zip(sizes)
        .map(|(a, size)| {
            let size = size.map_or_else(|| "missing".to_owned(), mail_domain::human_size);
            Carried {
                blob: a.blob,
                name: a.name.clone(),
                size,
            }
        })
        .collect()
}

/// One file on a draft, as [`attachments_of`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedFile {
    pub name: String,
    pub mime: ::mime::Mime,
    /// `None` when the store no longer has the bytes, which a listing says rather than hides.
    pub size: Option<u64>,
}

/// What a draft is carrying, in the order they are numbered for [`detach`].
pub async fn attachments_of(
    reads: &mut impl Reads,
    draft: DraftId,
) -> Result<Vec<AttachedFile>, CoreError> {
    let draft = draft_of(reads, draft).await?;
    let sizes = sizes_of(reads, draft.attachments.iter()).await;
    Ok(draft
        .attachments
        .iter()
        .zip(sizes)
        .map(|(attachment, size)| AttachedFile {
            name: attachment.name.clone(),
            mime: attachment.mime.clone(),
            size,
        })
        .collect())
}

/// Send this draft from a different account.
///
/// Both columns move together. `identity` is a foreign key into the *new* account's identities,
/// so writing one without the other leaves a draft that `identity_of` cannot resolve and nothing
/// can send — and the failure would arrive at Send, long after the choice was made. The identity
/// is therefore looked up before anything is written, so an account that has none leaves the
/// draft exactly where it was. It goes as the account's default identity, signed with that
/// identity's default in place of the signature it had ([`crate::signature::send_as`]).
pub async fn move_draft_to(
    write: &mut Write,
    draft: DraftId,
    account: AccountId,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let draft = draft_of(write, draft).await?;
    if draft.account == account {
        return Ok(draft);
    }
    crate::signature::send_as(write, draft.id, account, None, now).await
}

/// A message to start with [`new_message`]: whom it goes to, what it says and how it is to go.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewMessage<'a> {
    pub to: &'a [Address],
    pub cc: &'a [Address],
    pub bcc: &'a [Address],
    pub subject: &'a str,
    pub body: &'a str,
    /// Whether it asks its recipients for a read receipt.
    pub receipt: ReceiptRequest,
    /// What OpenPGP is asked to do when it is sent, and S/MIME.
    pub openpgp: Option<Mode>,
    pub smime: Option<Mode>,
    pub priority: Priority,
    pub delivery: DeliveryReport,
}

/// A message just started with [`new_message`]: the draft, and what would stop it going.
#[derive(Debug)]
pub struct Composed {
    pub draft: Draft,
    /// Why it cannot be sent the way it asks, when it cannot: no key of the sender's own, a
    /// recipient with no key, a blind recipient on an encrypted message. Known straight away
    /// rather than found at Send; the draft is kept either way, as it is the user's to fix.
    pub refused: Option<CoreError>,
}

/// Start `message` from the account at `from`, or else the one [`account_for`] picks.
///
/// Says straight away what would stop an OpenPGP or S/MIME send, in [`Composed::refused`],
/// rather than leaving it to be found at Send.
pub async fn new_message(
    write: &mut Write,
    from: Option<&str>,
    message: &NewMessage<'_>,
    now: Timestamp,
    writing: &Writing,
) -> Result<Composed, CoreError> {
    let account = account_for(write, from, writing).await?;
    let identity = identity_at(write, account, from.or(writing.from.as_deref())).await?;
    let draft = Draft {
        to: message.to.to_vec(),
        cc: message.cc.to_vec(),
        bcc: message.bcc.to_vec(),
        subject: message.subject.to_owned(),
        receipt: message.receipt,
        openpgp: message.openpgp,
        smime: message.smime,
        priority: message.priority,
        delivery: message.delivery,
        ..Draft::blank(&identity, now)
    };
    let draft = begun(
        write,
        draft,
        &identity,
        message.body,
        &[message.subject, message.body].concat(),
        writing,
    )
    .await?;
    let mut refused = None;
    if draft.openpgp.is_some() || draft.smime.is_some() {
        refused = crate::protect::check_both(write, &draft, &identity, now)
            .await
            .err();
    }
    Ok(Composed { draft, refused })
}

/// The header block a forwarded message is introduced by, a line each.
fn header_lines(original: &Message, zone: &jiff::tz::TimeZone) -> Vec<String> {
    let mut lines = vec![FORWARDED.to_owned()];
    // A message that named no sender has no `From` line to copy, rather than a blank one.
    if let Some(from) = &original.from {
        lines.push(format!("From: {}", addresses(std::slice::from_ref(from))));
    }
    lines.push(format!(
        "Date: {}",
        // Twenty-four hours, as the attribution line in [`quoted`] is written.
        mail_logic::when::stamp(
            original.date,
            zone,
            mail_logic::when::Stamp::Quote,
            mail_logic::when::HourCycle::H23
        )
    ));
    lines.push(format!("Subject: {}", original.subject));
    // `To` and `Cc` as they were. Omitted when empty rather than written as a blank header,
    // which is what a header block copied from a message with no recipients would otherwise say.
    if !original.to.is_empty() {
        lines.push(format!("To: {}", addresses(&original.to)));
    }
    if !original.cc.is_empty() {
        lines.push(format!("Cc: {}", addresses(&original.cc)));
    }
    lines
}

/// The forward body: what the user wrote, then the original beneath a header block.
///
/// Not `>`-quoted. A forward is the message itself being passed on rather than answered, and
/// every client in the world writes it this way — headers first, then the text as it was — so a
/// recipient can see who sent it and when without taking our word for it.
fn forwarded(body: &str, original: &Message, zone: &jiff::tz::TimeZone) -> String {
    let mut out = String::new();
    if !body.is_empty() {
        out.push_str(body.trim_end());
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    for line in header_lines(original, zone) {
        out.push_str(&line);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    if let Body::Present {
        text: Some(text), ..
    } = &original.body
    {
        for line in text.lines() {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out
}

/// Forward a message, carrying it `carry`-wise, and return the draft.
pub async fn forward(
    write: &mut Write,
    message: MessageId,
    to: &[Address],
    body: &str,
    carry: Carry,
    now: Timestamp,
    writing: &Writing,
) -> Result<Draft, CoreError> {
    match carry {
        Carry::Inline => draft_forward(write, message, to, body, now, writing).await,
        Carry::Attached => draft_forward_attached(write, message, to, body, now, writing).await,
    }
}

/// Write a draft back to the store.
///
/// Used by the composer on every save. A replacement underneath, so this is also what an
/// autosave calls: the draft row is the document, and the widgets are only a view of it.
///
/// Refused when the stored draft is sent or its send is still in the outbox
/// ([`SendState::in_outbox`]), one that failed and will be tried again among them: what goes out
/// was frozen when it was queued, and a write over that row would show something else, or make it
/// editable while it still leaves. The state is read in `write`, so nothing can queue the draft in between.
///
/// Its copy in the server's Drafts follows it ([`follow_on_server`]), whoever saves.
pub async fn save(write: &mut Write, draft: &Draft) -> Result<(), CoreError> {
    put(write, draft).await?;
    follow_on_server(write, draft, draft.updated).await
}

/// Store a draft just started to be written in, with `words` of the person's in it. With none yet,
/// and nobody but whom it answers to send it to, it stays here until it is saved: a reply that was
/// only opened is not something to find in Drafts on another device.
///
/// `writing` puts the sender on it, `identity`, when they asked for a copy; that is nobody to send
/// it to. The draft as it is stored.
pub(crate) async fn start(
    write: &mut Write,
    mut draft: Draft,
    identity: &Identity,
    words: &str,
    writing: &Writing,
) -> Result<Draft, CoreError> {
    let to_nobody = draft.to.is_empty() && draft.cc.is_empty() && draft.bcc.is_empty();
    let addressed = draft.in_reply_to.is_none() && !to_nobody;
    copied_to_sender(&mut draft, identity, writing);
    put(write, &draft).await?;
    if !words.trim().is_empty() || addressed {
        follow_on_server(write, &draft, draft.updated).await?;
    }
    Ok(draft)
}

/// Whether `draft` is one to throw away when it is closed: nothing was put in it but the copy to
/// its sender that Settings asks for, and it did not come from a server's Drafts folder, where
/// another device began it.
pub async fn abandoned(reads: &mut impl Reads, draft: DraftId) -> Result<bool, CoreError> {
    let Some(stored) = crate::read::draft(reads, draft).await? else {
        return Ok(false);
    };
    let identity = identity_of(reads, stored.account.clone(), Some(stored.identity)).await?;
    Ok(stored.untouched_by(&identity.from.email)
        && mail_store::draft::links_of(reads, draft)
            .await?
            .iter()
            .all(|(_, link)| link.put.is_some()))
}

/// Give `draft`, its text just signed with `signature`, HTML that shows the signature's pictures.
/// A signature with none leaves the draft as it is.
fn show_pictures(
    draft: &mut Draft,
    signature: Option<&Signature>,
    placement: Placement,
    format: Written,
) {
    let Some(signature) = signature.filter(|signature| {
        format == Written::Rich && !pictures_of_signature(signature).is_empty()
    }) else {
        return;
    };
    let mut doc = doc_of(draft, &[]);
    let Some((op, _)) = swap(&doc, &[], Some(signature), placement) else {
        return;
    };
    // An edit `swap` made of this document applies to it.
    if apply(&mut doc, op).is_ok() {
        draft.html = Some(to_html(&doc));
    }
}

/// What a reply to `answered` is written as: as that message was, where `writing` says so and
/// it can be read, else as every message is.
async fn reply_format(reads: &mut impl Reads, answered: MessageId, writing: &Writing) -> Written {
    let theirs = match writing.replies {
        Replies::AsOriginal => written_as(reads, answered).await,
        Replies::AsChosen => None,
    };
    theirs.unwrap_or(writing.format) // `None` is nothing to follow
}

/// `draft` carrying each signature picture its HTML names: the signature keeps the bytes, and a
/// draft signed with it, however it was signed, sends them.
async fn with_signature_pictures(write: &mut Write, draft: &Draft) -> Result<Draft, CoreError> {
    let mut draft = draft.clone();
    let named = draft.html.as_deref().map_or_else(Vec::new, |html| {
        html.split("src=\"cid:")
            .skip(1)
            .filter_map(|rest| mail_domain::ContentId::parse(rest.split_once('"')?.0))
            .filter(mail_domain::ContentId::is_signature_picture)
            .collect()
    });
    let missing = |draft: &Draft, cid: &mail_domain::ContentId| {
        draft
            .attachments
            .iter()
            .all(|a| a.cid.as_ref() != Some(cid))
    };
    if !named.iter().any(|cid| missing(&draft, cid)) {
        return Ok(draft);
    }
    for signature in mail_store::account::signatures(write, draft.identity).await? {
        for picture in pictures_of_signature(&signature) {
            if named.contains(&picture.cid) && missing(&draft, &picture.cid) {
                let blob = mail_store::blob::put(write, &picture.bytes).await?;
                draft.attachments.push(PendingAttachment {
                    name: picture.name(),
                    mime: mail_domain::media_type::parse(picture.mime),
                    blob,
                    cid: Some(picture.cid),
                });
            }
        }
    }
    Ok(draft)
}

async fn put(write: &mut Write, draft: &Draft) -> Result<(), CoreError> {
    let draft = &with_signature_pictures(write, draft).await?;
    if let Some(stored) = crate::read::draft(write, draft.id).await? {
        if matches!(stored.state, SendState::Sent { .. }) {
            return Err(CoreError::from(DraftError::AlreadySent));
        }
        if stored.state.in_outbox() {
            return Err(CoreError::from(DraftError::OnItsWay));
        }
    }
    // The Reply-To the stored draft has is kept: the draft here has no place for one.
    crate::write::apply(
        write,
        &draft.account,
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftUpsert(Box::new(draft.clone()))],
        },
        draft.updated,
    )
    .await?;
    Ok(())
}

/// Delete a draft.
///
/// There was no way to do this anywhere in the application. The composer's "Discard" only closed
/// the composer without saving — which for a draft that had never been saved is the same thing, and
/// for every other draft is not: a reply is persisted the moment it is created, and one opened
/// from the drafts list came off disk, so "Discard" left it sitting in Drafts for ever. Drafts
/// could be made and never unmade.
///
/// Returns the subject, so the caller can say what went.
pub async fn discard(write: &mut Write, draft: DraftId) -> Result<String, CoreError> {
    let draft = draft_of(write, draft).await?;
    // Mid-flight. Deleting the row would leave the outbox draining something that is no longer
    // there — and `Sending` in particular may already be on the wire, where nothing here can
    // recall it.
    if on_its_way(&draft.state) {
        return Err(CoreError::from(DraftError::Queued));
    }
    crate::write::apply(
        write,
        &draft.account,
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftDelete(draft.id)],
        },
        draft.updated,
    )
    .await?;
    // And off the server, where its copy was kept ([`follow_on_server`]): each copy linked is
    // marked to be removed at the next drain. Discarded whatever becomes of that: the draft is
    // gone here, and a copy left there is only a copy.
    mail_store::draft::unwant(write, draft.id, None).await?;
    Ok(draft.subject)
}

/// How long after a draft is written its copy goes up. A copy is the whole message, attachments
/// and all, and is for finishing the draft elsewhere, not a keystroke log: what is written until
/// then goes with it.
pub const COPY_AFTER: jiff::SignedDuration = jiff::SignedDuration::from_secs(30);

/// Have the draft's latest put in the server's Drafts mailbox, in place of the copy kept there
/// before, as Apple Mail and Thunderbird do: so a draft begun here can be finished on another
/// device. Queued, like everything sent to a server ([`crate::runtime::server_drafts`]), to go
/// [`COPY_AFTER`] from `now` or with an upload of it that already waits, and sooner when asked
/// ([`copies_now`]).
///
/// Nothing, and no error, for a draft with nowhere to go
/// ([`crate::runtime::server_drafts::folder`]), for one nothing was put in, for a rule's own, for
/// a draft on its way out, whose copy goes when it is sent, and for one whose copy already says
/// what it says. And nothing for a draft to be
/// signed or encrypted, which no server holds; a copy kept before it asked is removed.
///
/// The copy names every addressee, `Bcc` included, as only the sender reads it, and carries the
/// draft's own `Message-ID`.
pub(crate) async fn follow_on_server(
    write: &mut Write,
    draft: &Draft,
    now: Timestamp,
) -> Result<(), CoreError> {
    if draft.state != SendState::Editing || draft.automatic {
        return Ok(());
    }
    // Moved to another account since a copy was made: that copy goes.
    let links = mail_store::draft::links_of(write, draft.id).await?;
    for (id, link) in &links {
        if link.account != draft.account {
            mail_store::draft::unwant_one(write, *id).await?;
        }
    }
    let Some(mailbox) = drafts_on_server(write, &draft.account).await else {
        return Ok(());
    };
    if crate::runtime::server_drafts::protected(draft) {
        // Asked to be signed or encrypted after a copy was kept: the copy in the clear goes, and
        // the upload still waiting finds nothing to put there.
        mail_store::draft::unwant(write, draft.id, None).await?;
        return Ok(());
    }
    if links.is_empty() && draft.untouched() {
        return Ok(());
    }
    let agreed = draft.fingerprint();
    if links
        .iter()
        .any(|(_, link)| says(link, &draft.account, agreed))
        || mail_store::outbox::upload_waits(write, &draft.account, draft.id, now).await?
    {
        return Ok(());
    }
    let due = now + COPY_AFTER;
    crate::runtime::server_drafts::queue_keep(write, draft, mailbox, due).await?;
    Ok(())
}

/// Whether the copy `link` ties to is on `account`'s server, is wanted there, and says what a
/// draft of fingerprint `agreed` says.
fn says(link: &mail_store::draft::DraftCopy, account: &AccountId, agreed: BlobHash) -> bool {
    link.account == *account
        && link.wanted == Wanted::Kept
        && link.place.is_some()
        && link.agreed == agreed
}

/// Where a draft's latest words are, on an account that keeps drafts on its server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// On this computer only: not put up yet, changed since it was, or one to be signed or
    /// encrypted, which no server holds.
    Here,
    /// The copy on the server says what the draft says: words of this fingerprint.
    OnServer(BlobHash),
}

/// Whether `account` keeps drafts on its server ([`crate::runtime::server_drafts::folder`]).
pub(crate) async fn keeps_drafts(reads: &mut impl Reads, account: &AccountId) -> bool {
    drafts_on_server(reads, account).await.is_some()
}

/// Where `draft`, on an account that [`keeps_drafts`], is kept. `None` for a rule's own, or one
/// on its way out.
pub(crate) async fn kept_at(
    reads: &mut impl Reads,
    draft: &Draft,
) -> Result<Option<Kept>, StoreError> {
    let written = matches!(draft.state, SendState::Editing | SendState::Failed { .. });
    if !written || draft.automatic {
        return Ok(None);
    }
    let links = mail_store::draft::links_of(reads, draft.id).await?;
    let agreed = draft.fingerprint();
    let up = !crate::runtime::server_drafts::protected(draft)
        && links
            .iter()
            .any(|(_, link)| says(link, &draft.account, agreed));
    Ok(Some(if up {
        Kept::OnServer(agreed)
    } else {
        Kept::Here
    }))
}

/// Have the copies that wait to go up on the account of `draft` go now: its page was put away, and
/// the person may be on their way to another device.
pub async fn copies_now(
    write: &mut Write,
    draft: DraftId,
    now: Timestamp,
) -> Result<(), CoreError> {
    let draft = draft_of(write, draft).await?;
    mail_store::outbox::hasten_uploads(write, &draft.account, now).await?;
    Ok(())
}

/// The Drafts mailbox `account` keeps copies of drafts in on its server
/// ([`crate::runtime::server_drafts::folder`]).
async fn drafts_on_server(reads: &mut impl Reads, account: &AccountId) -> Option<MailboxRef> {
    let stored = mail_store::account::get(reads, account)
        .await
        .or_log("the account a draft is on could not be read")??;
    let path = crate::runtime::server_drafts::folder(&stored.plan.incoming, &stored.caps?)?;
    Some(MailboxRef {
        account: account.clone(),
        path,
    })
}

/// A new message's text and HTML: `body`, then the identity's default signature for new mail.
///
/// HTML only when the signature was written in the composer and so has some: the document is
/// the body's paragraphs, the separator and the signature's own, as the composer would write it,
/// so the formatting goes out in the HTML part. A signature that is only text leaves the draft
/// text only, and so does one with pictures on a message written as plain text.
async fn signed_new(
    reads: &mut impl Reads,
    identity: &Identity,
    body: &str,
    format: Written,
) -> Result<(String, Option<String>), CoreError> {
    let signature = signature::default_for(reads, identity.id, SignatureUse::NewMail).await?;
    let text = signed(body, signature.as_ref());
    let html = signature
        .as_ref()
        .filter(|signature| signature.html.is_some())
        // Pictures go in HTML alone, which a message written as plain text has none of.
        .filter(|signature| format == Written::Rich || pictures_of_signature(signature).is_empty())
        .map(|signature| {
            let mut nodes = mail_logic::editor::nodes_from_plain(body.trim());
            if nodes.is_empty() {
                nodes.push(mail_logic::editor::Node::plain(
                    mail_logic::editor::ParaKind::Paragraph,
                    "",
                ));
            }
            nodes.push(mail_logic::editor::Node::Object(
                mail_logic::editor::Object::Signature,
            ));
            nodes.extend(mail_logic::signature::nodes_of(signature));
            mail_logic::editor::to_html(&mail_logic::editor::Doc { nodes })
        });
    Ok((text, html))
}

/// Put a signature beneath what was written.
///
/// Appended at compose time rather than at send, like the quoted material beside it, so the user
/// can see it, edit it, or take it off for one message. A signature the user cannot delete from
/// a particular reply is worse than none.
///
/// The delimiter is `"-- "` on its own line — two hyphens, a space, and nothing else. RFC 3676
/// §4.3 names that exact string, and every client that trims a signature when quoting looks for
/// it; `--` without the trailing space is a different line and gets quoted back at people for
/// the rest of the thread.
fn signed(body: &str, signature: Option<&Signature>) -> String {
    let Some(signature) = signature.map(|signature| signature.text.trim_end()) else {
        return body.to_owned();
    };
    if signature.is_empty() {
        return body.to_owned();
    }
    let mut out = String::new();
    if !body.is_empty() {
        out.push_str(body.trim_end());
        out.push_str("\r\n");
    }
    out.push_str("\r\n-- \r\n");
    for line in signature.lines() {
        out.push_str(line);
        out.push_str("\r\n");
    }
    out
}

/// What [`set_signature`] did, and to whose signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureChange {
    /// The address of the identity it was set on.
    pub email: String,
    /// Whether the identity now has a signature: `false` when it was cleared.
    pub set: bool,
}

/// Set or clear the signature on an account's default identity.
pub async fn set_signature(
    write: &mut Write,
    account: AccountId,
    signature: Option<&str>,
) -> Result<SignatureChange, CoreError> {
    let identity = identity_of(write, account, None).await?;
    // An empty string is not a signature: stored as NULL, so "has one" is a single question
    // rather than two that can disagree.
    let trimmed = signature.map(str::trim_end).filter(|s| !s.is_empty());
    mail_store::account::set_signature(write, identity.id, trimmed).await?;
    Ok(SignatureChange {
        email: identity.from.email.to_string(),
        set: trimmed.is_some(),
    })
}

/// The reply body, with the original quoted beneath an attribution line.
///
/// Plain `>` quoting and nothing cleverer: this is the one format every mail client in the
/// world renders correctly, including the ones that predate HTML mail.
fn quoted(body: &str, original: &Message, zone: &jiff::tz::TimeZone) -> String {
    // A message whose body was never fetched quotes nothing rather than quoting the word "None".
    let text = match &original.body {
        Body::Present {
            text: Some(text), ..
        } => Some(text.as_str()),
        _ => None,
    };
    quoting(body, original, text, zone)
}

/// [`quoted`], quoting `text` beneath the attribution line rather than the whole of the
/// original's: what a reply to a selection quotes.
fn quoting(
    body: &str,
    original: &Message,
    text: Option<&str>,
    zone: &jiff::tz::TimeZone,
) -> String {
    // Someone the message does not name is still said to have written it.
    let who = original.from.as_ref().map_or_else(
        || "the sender".to_owned(),
        |from| from.name.clone().unwrap_or_else(|| from.email.to_string()),
    );
    // In the sender's own zone. Quoted in UTC this said "at 01:02" for a message written at
    // 09:02, in a line the recipient reads and cannot correct.
    //
    // Twenty-four hours, whatever this person's clock: the line is read in someone else's
    // mailbox, by a reader whose clock is not known here, and it is the one reading nobody takes
    // for the other half of the day.
    let when = mail_logic::when::stamp(
        original.date,
        zone,
        mail_logic::when::Stamp::Quote,
        mail_logic::when::HourCycle::H23,
    );
    let mut out = String::new();
    if !body.is_empty() {
        out.push_str(body.trim_end());
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out.push_str(&format!("On {when}, {who} wrote:\r\n"));
    for line in text.into_iter().flat_map(str::lines) {
        out.push_str(&format!("> {line}\r\n"));
    }
    out
}

/// Whether a draft has a submission in the outbox that has not been settled: queued, held for
/// later, or on the wire. Its bytes are frozen, so editing or discarding it would be editing
/// something that is no longer what goes out.
fn on_its_way(state: &SendState) -> bool {
    matches!(
        state,
        SendState::Queued | SendState::Scheduled { .. } | SendState::Sending
    )
}

/// Queue a draft to go now, which drains on the next sync: [`queue`] with [`Leaves::Now`].
pub async fn send(
    store: &Store,
    secrets: &mail_auth::Vault,
    ask: mail_logic::protection::Ask<'_>,
    draft: DraftId,
    now: Timestamp,
) -> Result<(Draft, mail_domain::mime::Posting), SendError> {
    queue(store, secrets, ask, draft, Leaves::Now, now).await
}

/// Why a send was refused, typed so a caller can act on it: an OpenPGP key that needs its
/// passphrase ([`SendError::locked`]) is asked for and the send tried again. Its text is what the
/// command line has always printed.
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("{0}")]
    Pgp(#[from] crate::pgp::PgpError),
    #[error("{0}")]
    Smime(#[from] crate::smime::SmimeError),
    /// Anything else: the draft already sent, no server to send from, the store.
    #[error("{0}")]
    Other(CoreError),
}

/// The two protections keep their own variants, because [`SendError::locked`] looks for one.
impl From<CoreError> for SendError {
    fn from(error: CoreError) -> Self {
        match error {
            CoreError::Pgp(e) => SendError::Pgp(e),
            CoreError::Smime(e) => SendError::Smime(e),
            other => SendError::Other(other),
        }
    }
}

impl From<SendError> for CoreError {
    fn from(error: SendError) -> Self {
        match error {
            SendError::Pgp(e) => CoreError::Pgp(e),
            SendError::Smime(e) => CoreError::Smime(e),
            SendError::Other(other) => other,
        }
    }
}

impl From<TimeError> for SendError {
    fn from(error: TimeError) -> Self {
        CoreError::from(error).into()
    }
}

// The window's older callers keep a `String` error; the text is the same either way.
impl From<SendError> for String {
    fn from(error: SendError) -> Self {
        error.to_string()
    }
}

impl SendError {
    /// The OpenPGP key whose passphrase was not given, or was wrong, when that is why.
    pub fn locked(&self) -> Option<Fingerprint> {
        match self {
            SendError::Pgp(crate::pgp::PgpError::Locked(fingerprint)) => Some(*fingerprint),
            _ => None,
        }
    }
}

/// A send held for later: what was queued, and when it may leave.
#[derive(Debug)]
pub struct Scheduled {
    pub draft: Draft,
    pub post: mail_domain::mime::Posting,
    pub at: Timestamp,
}

/// Queue a draft to leave at `phrase`, in the words [`mail_logic::snooze::snooze_until`] takes,
/// read in `zone`: `tomorrow`, `tonight`, `+2h`, `2026-09-25 09:00`. `secrets` and `ask` are
/// [`queue`]'s.
pub async fn send_later(
    store: &Store,
    secrets: &mail_auth::Vault,
    ask: mail_logic::protection::Ask<'_>,
    draft: DraftId,
    phrase: &str,
    now: Timestamp,
    zone: &jiff::tz::TimeZone,
) -> Result<Scheduled, SendError> {
    let at = mail_logic::snooze::snooze_until(phrase, now, zone)?;
    let (draft, post) = queue(store, secrets, ask, draft, Leaves::At(at), now).await?;
    Ok(Scheduled { draft, post, at })
}

/// Freeze a draft's bytes and put its submission in the outbox, to leave as `leaves` says.
///
/// Returns the draft and what was queued. A draft that is already queued, held or failing is
/// taken back first and queued afresh, so pressing Send twice — or changing the time of a
/// scheduled one — leaves one submission in the outbox rather than two, which the recipient
/// would have received twice.
///
/// The keyring (`secrets`) is read only for a draft that asks to be signed or encrypted; `ask` is
/// asked only when that key is passphrase-protected. A caller with neither gives
/// [`mail_auth::Vault::unavailable`] and [`mail_logic::protection::no_passphrase`], and such a draft is
/// refused. The OpenPGP work happens here, as the bytes are frozen, so what the outbox holds is
/// already signed and encrypted — see `protect::Seal`.
pub async fn queue(
    store: &Store,
    secrets: &mail_auth::Vault,
    ask: mail_logic::protection::Ask<'_>,
    draft: DraftId,
    leaves: Leaves,
    now: Timestamp,
) -> Result<(Draft, mail_domain::mime::Posting), SendError> {
    queue_reminding(
        store,
        secrets,
        ask,
        (draft, PictureSize::Actual),
        (leaves, None),
        now,
    )
    .await
}

/// [`queue`], its pictures sent at `pictures` and a reminder held for the message until it has
/// left.
///
/// Each JPEG or PNG the draft carries is made smaller as the bytes are frozen (`pictures::sized`).
/// The draft keeps the originals, so the choice can be made again; only what goes is smaller.
/// Decodes every picture, so it is for a thread that does not draw, unless `pictures` is
/// [`PictureSize::Actual`].
///
/// The reminder is due at `remind`, and with none, one an earlier send of the draft held goes.
/// Held in the commit that queues the send, so a send is never queued without the reminder the
/// person asked for or the reverse.
pub async fn queue_reminding(
    store: &Store,
    secrets: &mail_auth::Vault,
    ask: mail_logic::protection::Ask<'_>,
    (draft, pictures): (DraftId, PictureSize),
    (leaves, remind): (Leaves, Option<Timestamp>),
    now: Timestamp,
) -> Result<(Draft, mail_domain::mime::Posting), SendError> {
    queue_inner(
        store,
        secrets,
        ask,
        (draft, pictures, Sealing::AsAsked),
        (leaves, remind),
        now,
    )
    .await
    .map_err(SendError::from)
}

/// [`queue`] with encryption taken off, as the person asked for this send: a signature the draft
/// asks for stays. The draft says so from the commit that queues it; a send that is refused
/// writes nothing, and the draft asks what it asked before.
pub async fn queue_without_encryption(
    store: &Store,
    secrets: &mail_auth::Vault,
    ask: mail_logic::protection::Ask<'_>,
    draft: DraftId,
    leaves: Leaves,
    now: Timestamp,
) -> Result<(Draft, mail_domain::mime::Posting), SendError> {
    queue_inner(
        store,
        secrets,
        ask,
        (draft, PictureSize::Actual, Sealing::TakenOff),
        (leaves, None),
        now,
    )
    .await
    .map_err(SendError::from)
}

/// What a send does about the encryption its draft asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sealing {
    AsAsked,
    TakenOff,
}

/// How many times a send decides again over a draft that changed while it was being made, before
/// it gives up and says so.
const DECISIONS: usize = 3;

/// The decision of a send is made over a snapshot, so the writer is not held while a passphrase
/// is asked for or a picture is made smaller; what it queues is written in a transaction of its
/// own, which refuses it when the draft changed meanwhile.
async fn queue_inner(
    store: &Store,
    secrets: &mail_auth::Vault,
    ask: mail_logic::protection::Ask<'_>,
    (draft, pictures, sealing): (DraftId, PictureSize, Sealing),
    (leaves, remind): (Leaves, Option<Timestamp>),
    now: Timestamp,
) -> Result<(Draft, mail_domain::mime::Posting), CoreError> {
    // Before anything is read, so a time that has gone leaves an existing schedule alone.
    if let Leaves::At(at) = leaves
        && at <= now
    {
        return Err(CoreError::from(DraftError::SendTimePassed {
            // The command line's refusal (it names `--at`); the window refuses a time that
            // has passed before it gets here, in its own words.
            stamp: mail_logic::when::stamp(
                at,
                &jiff::tz::TimeZone::system(),
                mail_logic::when::Stamp::Full,
                mail_logic::when::HourCycle::H23,
            ),
        }));
    }
    for _ in 0..DECISIONS {
        let frozen = {
            let mut read = store.read().await?;
            let mut snapshot = crate::gather::sending(&mut read, draft, pictures).await?;
            if sealing == Sealing::TakenOff {
                let asked = &mut snapshot.draft;
                asked.openpgp = asked.openpgp.and_then(Mode::without_encryption);
                asked.smime = asked.smime.and_then(Mode::without_encryption);
            }
            // Before anything is queued, so a send OpenPGP or S/MIME refuses (no key for a
            // recipient, no passphrase, both asked at once) leaves the draft, and a submission it
            // already has, as they were.
            let keys = freeze::keys(&mut read, secrets, ask, &snapshot, now).await?;
            freeze::freeze(
                &snapshot,
                keys,
                leaves,
                remind,
                now,
                freeze::Ids::generate(),
            )?
        };
        let mut write = store.write().await?;
        // Content-addressed: the same bytes put again are the same blob, and one that is put and
        // then not referenced is swept.
        let raw = mail_store::blob::put(&mut write, &frozen.post.message).await?;
        let mut commit = frozen.commit(raw);
        // The draft is stored as it was frozen. One with an earlier submission to take back is
        // written by the commit already.
        if sealing == Sealing::TakenOff && commit.forward.changes.is_empty() {
            let frozen = Box::new(frozen.draft.clone());
            commit.forward.changes.push(Change::DraftUpsert(frozen));
        }
        match crate::write::commit(&mut write, &commit).await {
            Ok(_) => {
                write.commit().await?;
                return Ok((frozen.draft, frozen.post));
            }
            // Edited, queued or settled since it was read: decide again over what is there.
            Err(CommitError::Stale) => continue,
            Err(other) => return Err(committed(other)),
        }
    }
    Err(CoreError::from(DraftError::Changing))
}

/// [`queue`] of a draft that asks for no protection, to leave now, in the caller's transaction:
/// what else it writes stands or falls with the submission.
pub(crate) async fn queue_unsealed(
    write: &mut Write,
    draft: DraftId,
    now: Timestamp,
) -> Result<(), CoreError> {
    let snapshot = crate::gather::sending(write, draft, PictureSize::Actual).await?;
    let keys = freeze::keys(
        write,
        &mail_auth::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        &snapshot,
        now,
    )
    .await?;
    let frozen = freeze::freeze(
        &snapshot,
        keys,
        Leaves::Now,
        None,
        now,
        freeze::Ids::generate(),
    )?;
    let raw = mail_store::blob::put(write, &frozen.post.message).await?;
    crate::write::commit(write, &frozen.commit(raw))
        .await
        .map_err(committed)?;
    Ok(())
}

/// Take back a send that has not left: the queued submission goes, the draft is editable again.
///
/// One commit of two changes and the reminder's release. Deleting the draft withdraws its outbox
/// entry, and the upsert puts the same draft back as `Editing`, so what comes back is
/// exactly what was sent.
/// A draft already `Sending` is on the wire and cannot be recalled; `Sent` is history.
pub async fn unsend(write: &mut Write, draft: DraftId, now: Timestamp) -> Result<Draft, CoreError> {
    let stored = draft_of(write, draft).await?;
    match stored.state {
        SendState::Sending => return Err(CoreError::from(DraftError::AlreadySending)),
        SendState::Sent { .. } => return Err(CoreError::from(DraftError::AlreadySent)),
        SendState::Editing
        | SendState::Queued
        | SendState::Scheduled { .. }
        | SendState::Failed { .. } => {}
    }
    let seen = Expect::Draft {
        draft: stored.id,
        updated: stored.updated,
        state: stored.state.clone(),
    };
    let back = Draft {
        state: SendState::Editing,
        updated: now,
        ..stored
    };
    let commit = Commit {
        account: back.account.clone(),
        at: now,
        forward: Patch {
            id: ChangeId::generate(),
            changes: vec![
                Change::DraftDelete(back.id),
                Change::DraftUpsert(Box::new(back.clone())),
            ],
        },
        queue: Vec::new(),
        rows: vec![
            Row::Expect(seen),
            // A reminder was for this send, and this send is not happening.
            Row::FollowUpReleased { draft: back.id },
        ],
    };
    crate::write::commit(write, &commit)
        .await
        .map_err(committed)?;
    follow_on_server(write, &back, now).await?;
    Ok(back)
}

/// Every draft of every account, oldest account first, each with the state it got to.
pub async fn drafts(reads: &mut impl Reads) -> Result<Vec<Draft>, CoreError> {
    let accounts = mail_store::account::list(reads).await?;
    let mut drafts = Vec::new();
    for account in &accounts {
        drafts.extend(crate::read::drafts(reads, &account.id).await?);
    }
    Ok(drafts)
}

fn addresses(list: &[Address]) -> String {
    Address::join(list)
}

#[cfg(test)]
mod carried_tests {
    use super::*;
    use mail_logic::compose::ATTACHMENT_BUDGET;

    fn part(name: &str, size: u64) -> Attachment {
        Attachment {
            name: name.to_owned(),
            mime: mail_domain::media_type::parse("application/octet-stream"),
            size,
            content: PartContent::Held(BlobHash::of(b"part")),
            inline: Inline::Attached,
        }
    }

    /// A part too large for what is left of the budget is left behind and takes none of it: a
    /// smaller one after it still goes.
    #[tokio::test]
    async fn a_part_left_behind_does_not_count_against_the_ones_after_it() {
        let parts = [
            part("small.bin", ATTACHMENT_BUDGET / 4),
            part("huge.bin", ATTACHMENT_BUDGET),
            part("last.bin", ATTACHMENT_BUDGET / 4),
        ];
        let mut original =
            crate::support_tests::message(1, "s", "b", 0, ReadState::Read, Star::Unstarred);
        original.attachments = parts.to_vec();
        let (_dir, store) = mail_store::testing::open().await;
        let mut write = store.write().await.unwrap();
        let (files, _) = carried(&mut write, &original).await;
        let kept: Vec<String> = files.into_iter().map(|p| p.name).collect();
        assert_eq!(kept, ["small.bin", "last.bin"]);
    }
}

#[cfg(test)]
mod server_copy_tests {
    use super::*;
    use mail_store::testing::{at, id};

    /// An account on `incoming` whose server lists the folders `roles`, with a draft begun on it.
    async fn writing(
        incoming: Incoming,
        roles: &[SpecialUse],
    ) -> (tempfile::TempDir, Store, Draft) {
        let (dir, store) = mail_store::testing::open().await;
        let account = id("acct-a");
        let plan = AccountPlan {
            incoming,
            ..mail_store::testing::plan("me@example.test")
        };
        let caps = mail_store::testing::caps();
        let mut write = store.write().await.unwrap();
        mail_store::account::put(
            &mut write,
            &mail_store::account::NewAccount {
                id: &account,
                plan: &plan,
                caps: Some(&caps),
                at: at(1),
            },
        )
        .await
        .unwrap();
        // Listed as a server lists them, which is what gives a folder its role.
        let listing: Vec<mail_store::folder::Listed> = roles
            .iter()
            .map(|special| mail_store::folder::Listed {
                folder: mail_store::testing::folder(
                    &account,
                    &format!("{special:?}"),
                    Some(*special),
                ),
                role: special.role(),
            })
            .collect();
        mail_store::folder::replace_listing(&mut write, &account, &listing)
            .await
            .unwrap();
        let identity =
            mail_store::testing::identity(&account, "me@example.test", IsDefault::Default);
        mail_store::account::insert_identity(&mut write, &identity)
            .await
            .unwrap();
        let to = [Address {
            name: None,
            email: "bea@example.test".parse().unwrap(),
        }];
        let draft = draft_new(
            &mut write,
            account,
            &to,
            "half a thought",
            "",
            at(2),
            &mail_logic::compose::Writing::PLAIN,
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
        (dir, store, draft)
    }

    fn imap() -> Incoming {
        Incoming::Imap(Endpoint {
            host: "imap.example.test".to_owned(),
            port: 993,
            tls: Tls::Implicit,
        })
    }

    /// Whether an upload is due once the draft's page is put away at `now`.
    async fn kept(store: &Store, draft: DraftId, now: i64) -> bool {
        let mut write = store.write().await.unwrap();
        copies_now(&mut write, draft, at(now)).await.unwrap();
        write.commit().await.unwrap();
        due(store, at(now)).await
    }

    async fn due(store: &Store, now: Timestamp) -> bool {
        !mail_store::testing::outbox_due(store, &id("acct-a"), now)
            .await
            .is_empty()
    }

    async fn discarded(store: &Store, draft: DraftId) {
        let mut write = store.write().await.unwrap();
        discard(&mut write, draft).await.unwrap();
        write.commit().await.unwrap();
    }

    async fn marked(store: &Store, draft: DraftId, state: &SendState, now: Timestamp) {
        let mut write = store.write().await.unwrap();
        mail_store::draft::set_state(&mut write, draft, state, now)
            .await
            .unwrap();
        write.commit().await.unwrap();
    }

    async fn saved(store: &Store, draft: &Draft) {
        let mut write = store.write().await.unwrap();
        save(&mut write, draft).await.unwrap();
        write.commit().await.unwrap();
    }

    /// A write made from a draft read before it was queued does not take it back: it would
    /// still leave, and be editable.
    #[tokio::test]
    async fn a_draft_on_its_way_or_sent_is_not_written_over() {
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        for state in [
            SendState::Queued,
            SendState::Scheduled { at: at(500) },
            SendState::Sending,
            // Still in the outbox, sealed as it was: to be tried again, or once signed in.
            SendState::Failed {
                reason: "busy".to_owned(),
                retry: Retry::After(std::time::Duration::from_secs(60)),
            },
            SendState::Failed {
                reason: "535".to_owned(),
                retry: Retry::NeedsReauth,
            },
            SendState::Sent {
                at: at(3),
                message: None,
            },
        ] {
            marked(&store, draft.id, &state, at(3)).await;
            let mut write = store.write().await.unwrap();
            let late = Draft {
                subject: "changed".to_owned(),
                updated: at(4),
                ..draft.clone()
            };
            assert!(save(&mut write, &late).await.is_err(), "{state:?}");
            let stored = draft_of(&mut write, draft.id).await.unwrap();
            assert_eq!(
                (stored.state, stored.subject.as_str()),
                (state, "half a thought")
            );
        }
    }

    #[tokio::test]
    async fn a_failed_send_is_written_again_once_cancelled_or_failed_for_good() {
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        let failed = |retry| SendState::Failed {
            reason: "no".to_owned(),
            retry,
        };
        let changed = Draft {
            subject: "changed".to_owned(),
            updated: at(5),
            ..draft.clone()
        };
        marked(&store, draft.id, &failed(Retry::Fatal), at(3)).await;
        saved(&store, &changed).await;

        marked(&store, draft.id, &failed(Retry::NeedsReauth), at(6)).await;
        let mut write = store.write().await.unwrap();
        unsend(&mut write, draft.id, at(7)).await.unwrap();
        write.commit().await.unwrap();
        saved(&store, &changed).await;
    }

    /// Put `raw` in the inbox as a message that arrived.
    async fn arrived(store: &Store, raw: &[u8]) -> MessageId {
        let message = MessageId::generate();
        let rfc = format!("{}@example.test", uuid::Uuid::new_v4());
        let mut write = store.write().await.unwrap();
        let blob = mail_store::blob::put(&mut write, raw).await.unwrap();
        let record = mail_store::message::Record {
            id: message,
            thread: ThreadId::generate(),
            account: id("acct-a"),
            key: MessageKey::Rfc(RfcMessageId::parse(&rfc).unwrap()),
            rfc_message_id: RfcMessageId::parse(&rfc),
            in_reply_to: None,
            references: vec![],
            date: at(1),
            subject: "The plan".to_owned(),
            from: Some(Address {
                name: None,
                email: "ada@example.test".parse().unwrap(),
            }),
            reply_to: vec![],
            to: vec![Address {
                name: None,
                email: "me@example.test".parse().unwrap(),
            }],
            cc: vec![],
            bcc: vec![],
            read: ReadState::Unread,
            star: Star::Unstarred,
            flag: Hue::Red,
            marks: Default::default(),
            role: MailboxRole::Inbox,
            labels: vec![],
            body: mail_store::message::Body::Whole {
                raw: blob,
                text: None,
            },
            parts: vec![],
        };
        mail_store::message::put_all(&mut write, &[record], at(1))
            .await
            .unwrap();
        write.commit().await.unwrap();
        message
    }

    #[tokio::test]
    async fn a_reply_to_encrypted_mail_is_encrypted_before_it_could_reach_the_server() {
        use email_crypto::testing::smime::{DATE, Person, identity, message, now, pki, rng};
        use email_crypto::{openpgp, smime};
        use mail_logic::compose::{Answer, Myself, Quote, Writing};

        let copying = Writing {
            copy_myself: Some(Myself::Bcc),
            ..Writing::PLAIN
        };

        let mut random = rng(7);
        let plain = message("ada@example.test", "me@example.test", DATE);
        let key = openpgp::generate("Me <me@example.test>", now(), &mut random).unwrap();
        let pgp = openpgp::encrypt(
            &plain,
            &[key.public()],
            now(),
            &openpgp::Options::default(),
            &mut random,
        )
        .unwrap();
        let text = String::from_utf8(pgp.clone()).unwrap();
        let end = "-----END PGP MESSAGE-----";
        let armor = &text[text.find("-----BEGIN PGP MESSAGE-----").unwrap()
            ..text.find(end).unwrap() + end.len()];
        let inline = format!(
            "From: ada@example.test\r\nTo: me@example.test\r\nSubject: The plan\r\n\
             Content-Type: text/plain\r\n\r\n{armor}\r\n"
        )
        .into_bytes();
        let alice = identity(
            pki(),
            &Person::new("Alice", &["alice@example.test"], 10, 1001),
        );
        let enveloped = smime::encrypt(
            &plain,
            &[alice.cert().clone()],
            now(),
            &smime::Options::default(),
            &mut random,
        )
        .unwrap();
        let signed = smime::sign(
            &plain,
            &alice,
            now(),
            &smime::Options::default(),
            &mut random,
        )
        .unwrap();

        let by_pgp = (Some(Mode::Encrypt), None);
        let by_smime = (None, Some(Mode::Encrypt));
        let cases = [
            ("PGP/MIME", pgp, by_pgp),
            ("inline PGP", inline, by_pgp),
            ("S/MIME", enveloped, by_smime),
            ("signed only", signed, (None, None)),
            ("plain", plain, (None, None)),
        ];
        let answers = [
            (ReplyScope::Sender, Quote::Whole),
            (ReplyScope::All, Quote::Whole),
            (ReplyScope::Sender, Quote::Selection("Meet at noon.")),
        ];
        for (name, raw, want) in cases {
            for (scope, quote) in answers {
                let (_dir, store, _) = writing(imap(), &[SpecialUse::Drafts]).await;
                mail_store::testing::clear_outbox(&store).await;
                let original = arrived(&store, &raw).await;
                let mut write = store.write().await.unwrap();
                let reply = draft_answer_in(
                    &mut write,
                    original,
                    Saying {
                        to: Answer::Scope(scope),
                        quote,
                        body: "my words",
                    },
                    at(10),
                    &jiff::tz::TimeZone::UTC,
                    &copying,
                )
                .await
                .unwrap();
                // A copy to the sender goes blind only on what is not encrypted.
                assert_eq!(reply.bcc.is_empty(), want != (None, None), "{name}");
                let stored = draft_of(&mut write, reply.id).await.unwrap();
                write.commit().await.unwrap();
                assert_eq!((reply.openpgp, reply.smime), want, "{name} {scope:?}");
                assert_eq!((stored.openpgp, stored.smime), want, "{name} {scope:?}");
                assert_eq!(
                    queued(&store).await.is_empty(),
                    want != (None, None),
                    "{name} {scope:?}: {:?}",
                    queued(&store).await
                );
            }
        }
    }

    /// Everything queued, whenever it is due: a discard queues at the clock's now.
    async fn queued(store: &Store) -> Vec<ProtoOp> {
        mail_store::testing::outbox_ops(store, &id("acct-a")).await
    }

    #[tokio::test]
    async fn a_draft_on_an_imap_account_with_a_drafts_folder_is_queued_for_it_by_its_message_id() {
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        assert!(kept(&store, draft.id, 3).await);
        let ops = queued(&store).await;
        let [
            ProtoOp::KeepDraft {
                draft: held,
                mailbox,
                message_id,
            },
        ] = &ops[..]
        else {
            panic!("{ops:?}");
        };
        assert_eq!(*held, draft.id);
        assert_eq!(mailbox.path, "Drafts");
        assert_eq!(*message_id, format!("{}@example.test", draft.id));
        // Nothing is stored for the upload: its bytes are made from the draft when it runs.
        let mut read = store.read().await.unwrap();
        let bytes = String::from_utf8(
            crate::runtime::server_drafts::copy(&mut read, draft.id, message_id)
                .await
                .unwrap()
                .expect("a draft being written has a copy"),
        )
        .unwrap();
        assert!(
            bytes.contains(&format!("Message-ID: <{message_id}>\r\n")),
            "{bytes}"
        );
        drop(read);

        // Written on while that one is due, the new copy takes its place in the outbox.
        let more = Draft {
            subject: "more".to_owned(),
            updated: at(4),
            ..draft.clone()
        };
        saved(&store, &more).await;
        assert_eq!(queued(&store).await.len(), 1, "{:?}", queued(&store).await);
    }

    #[tokio::test]
    async fn what_is_written_while_an_upload_waits_goes_with_it_and_does_not_put_it_off() {
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        let first = at(2) + COPY_AFTER;
        for seconds in 3..10 {
            let more = Draft {
                subject: format!("more {seconds}"),
                updated: at(seconds),
                ..draft.clone()
            };
            saved(&store, &more).await;
        }
        assert_eq!(queued(&store).await.len(), 1);
        let before = first - jiff::SignedDuration::from_secs(1);
        assert!(!due(&store, before).await, "sooner than it is to go");
        assert!(due(&store, first).await, "put off by the writing");
    }

    #[tokio::test]
    async fn a_draft_that_was_only_opened_is_put_on_the_server_once_it_is_saved() {
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        let to_myself = Writing {
            copy_myself: Some(Myself::Bcc),
            ..Writing::PLAIN
        };
        let ada = Address::all_in(&["ada@example.test"]);
        // (whom it is begun to, how it is written, copies queued for it)
        for (to, writing, copies) in [
            (vec![], Writing::PLAIN, 0),
            (vec![], to_myself, 0),
            (ada, Writing::PLAIN, 1),
        ] {
            mail_store::testing::clear_outbox(&store).await;
            let mut write = store.write().await.unwrap();
            let account = draft.account.clone();
            let begun = draft_new(&mut write, account, &to, "", "", at(1), &writing)
                .await
                .unwrap();
            write.commit().await.unwrap();
            assert_eq!(queued(&store).await.len(), copies, "{to:?} {writing:?}");
            let mut read = store.read().await.unwrap();
            let thrown_away = abandoned(&mut read, begun.id).await.unwrap();
            drop(read);
            assert_eq!(thrown_away, copies == 0, "{to:?} {writing:?}");
            saved(
                &store,
                &Draft {
                    subject: "Plans".to_owned(),
                    ..begun
                },
            )
            .await;
            assert_eq!(queued(&store).await.len(), 1);
        }
    }

    #[tokio::test]
    async fn a_deleted_draft_put_back_is_put_back_on_the_server_too() {
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        linked(&store, &draft).await;
        discarded(&store, draft.id).await;
        let patch = |change| Patch {
            id: ChangeId::generate(),
            changes: vec![change],
        };
        let undo = mail_logic::undo::Undo {
            thread: None,
            account: draft.account.clone(),
            forward: patch(Change::DraftDelete(draft.id)),
            inverse: patch(Change::DraftUpsert(Box::new(draft.clone()))),
            remote: None,
            resend: None,
        };
        crate::act::take_back(&store, &undo).await.unwrap();
        assert_eq!(queued(&store).await.len(), 1);
    }

    #[tokio::test]
    async fn a_draft_nothing_was_put_in_is_not_put_on_the_server() {
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        mail_store::testing::clear_outbox(&store).await;
        let blank = Draft {
            to: Vec::new(),
            subject: String::new(),
            updated: at(3),
            ..draft
        };
        assert!(blank.untouched());
        saved(&store, &blank).await;
        assert!(queued(&store).await.is_empty());
    }

    /// A link to a copy of `draft` the server holds, as an upload leaves one.
    async fn linked(store: &Store, draft: &Draft) {
        let mut write = store.write().await.unwrap();
        mail_store::draft::link(
            &mut write,
            &mail_store::draft::DraftCopy {
                account: draft.account.clone(),
                draft: draft.id,
                place: Some(mail_store::draft::Place {
                    remote: RemoteRef::Imap {
                        mailbox: "Drafts".to_owned(),
                        uidvalidity: 7,
                        uid: 1,
                    },
                    version: None,
                }),
                message_id: format!("{}@example.test", draft.id),
                put: None,
                agreed: draft.fingerprint(),
                wanted: Wanted::Kept,
            },
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
        mail_store::testing::clear_outbox(store).await;
    }

    /// Whether each linked copy of `draft` is still wanted.
    async fn wanted(store: &Store, draft: DraftId) -> Vec<Wanted> {
        let mut read = store.read().await.unwrap();
        mail_store::draft::links_of(&mut read, draft)
            .await
            .unwrap()
            .into_iter()
            .map(|(_, link)| link.wanted)
            .collect()
    }

    #[tokio::test]
    async fn discarding_the_draft_marks_its_copy_to_go_and_withdraws_the_waiting_upload() {
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        linked(&store, &draft).await;
        saved(
            &store,
            &Draft {
                subject: "more".to_owned(),
                ..draft.clone()
            },
        )
        .await;
        assert!(kept(&store, draft.id, 3).await);
        discarded(&store, draft.id).await;
        assert!(
            queued(&store).await.is_empty(),
            "{:?}",
            queued(&store).await
        );
        assert_eq!(wanted(&store, draft.id).await, [Wanted::Removed]);
    }

    #[tokio::test]
    async fn a_draft_its_copy_already_says_is_not_queued_again() {
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        linked(&store, &draft).await;
        saved(&store, &draft).await;
        assert!(queued(&store).await.is_empty());
    }

    /// Where a draft is kept, as the composer and Drafts mark it.
    #[tokio::test]
    async fn a_draft_is_on_the_server_only_while_its_copy_there_says_what_it_says() {
        async fn told(store: &Store, draft: &Draft) -> Option<Kept> {
            let mut read = store.read().await.unwrap();
            kept_at(&mut read, draft).await.unwrap()
        }
        let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
        assert_eq!(told(&store, &draft).await, Some(Kept::Here), "never put up");
        linked(&store, &draft).await;
        let there = Kept::OnServer(draft.fingerprint());
        assert_eq!(told(&store, &draft).await, Some(there));
        let changed = Draft {
            subject: "more".to_owned(),
            ..draft.clone()
        };
        assert_eq!(told(&store, &changed).await, Some(Kept::Here), "changed");
        let signed = Draft {
            openpgp: Some(Mode::Sign),
            ..draft.clone()
        };
        linked(&store, &signed).await;
        assert_eq!(told(&store, &signed).await, Some(Kept::Here), "signed");
        let queued = Draft {
            state: SendState::Queued,
            ..draft.clone()
        };
        assert_eq!(told(&store, &queued).await, None, "on its way");

        let pop = Incoming::Pop3 {
            endpoint: Endpoint {
                host: "pop.example.test".to_owned(),
                port: 995,
                tls: Tls::Implicit,
            },
            leave: LeaveOnServer::Keep,
        };
        let (_dir, store, draft) = writing(pop, &[SpecialUse::Drafts]).await;
        let mut read = store.read().await.unwrap();
        assert!(!keeps_drafts(&mut read, &draft.account).await, "POP3");
    }

    #[tokio::test]
    async fn a_draft_on_a_microsoft_account_is_kept_on_its_server() {
        let (_dir, store, draft) = writing(Incoming::Graph, &[SpecialUse::Drafts]).await;
        assert!(kept(&store, draft.id, 3).await);
        assert_eq!(queued(&store).await.len(), 1);
    }

    #[tokio::test]
    async fn nothing_is_queued_where_there_is_no_drafts_folder_to_keep_a_copy_in() {
        let pop3 = Incoming::Pop3 {
            endpoint: Endpoint {
                host: "pop.example.test".to_owned(),
                port: 995,
                tls: Tls::Implicit,
            },
            leave: LeaveOnServer::Keep,
        };
        // (incoming, the folders its server lists, why nothing goes)
        let cases = [
            (imap(), Vec::new(), "the server named no Drafts folder"),
            (pop3, vec![SpecialUse::Drafts], "a maildrop has no folders"),
        ];
        for (incoming, roles, why) in cases {
            let (_dir, store, draft) = writing(incoming, &roles).await;
            assert!(!kept(&store, draft.id, 3).await, "{why}");
            discarded(&store, draft.id).await;
            assert!(
                queued(&store).await.is_empty(),
                "{why}: {:?}",
                queued(&store).await
            );
        }
    }

    #[tokio::test]
    async fn a_draft_to_be_signed_or_encrypted_is_not_put_on_the_server_and_its_copy_goes() {
        for (openpgp, smime) in [
            (Some(Mode::Encrypt), None),
            (None, Some(Mode::SignAndEncrypt)),
            (Some(Mode::Sign), None),
        ] {
            let (_dir, store, draft) = writing(imap(), &[SpecialUse::Drafts]).await;
            linked(&store, &draft).await;
            saved(
                &store,
                &Draft {
                    openpgp,
                    smime,
                    ..draft.clone()
                },
            )
            .await;
            assert!(!kept(&store, draft.id, 3).await);
            assert!(
                queued(&store).await.is_empty(),
                "{:?}",
                queued(&store).await
            );
            assert_eq!(wanted(&store, draft.id).await, [Wanted::Removed]);
            // An upload still waiting from before finds nothing to put there.
            let mut read = store.read().await.unwrap();
            let bytes = crate::runtime::server_drafts::copy(&mut read, draft.id, "a@example.test")
                .await
                .unwrap();
            assert_eq!(bytes, None, "{openpgp:?} {smime:?}");
        }
    }
}

#[cfg(test)]
mod default_from_tests {
    use super::*;
    use mail_store::testing::{self, at};

    /// The chosen address of Settings may be an alias: a new message leaves from it, and from
    /// its account's own address once the alias is gone.
    #[tokio::test]
    async fn an_alias_chosen_in_settings_is_who_a_new_message_is_from() {
        let (_dir, store) = testing::open().await;
        let account: AccountId = testing::id("a1");
        let other: AccountId = testing::id("a2");
        testing::add(&store, &account, "me@example.test").await;
        testing::add(&store, &other, "me@elsewhere.test").await;
        let own =
            testing::add_identity(&store, &account, "me@example.test", IsDefault::Default).await;
        let alias =
            testing::add_identity(&store, &account, "sales@example.test", IsDefault::Alternate)
                .await;
        testing::add_identity(&store, &other, "me@elsewhere.test", IsDefault::Default).await;
        let mut write = store.write().await.unwrap();
        for (chosen, from) in [
            ("sales@example.test", Some((account.clone(), alias))),
            ("me@example.test", Some((account.clone(), own))),
            ("gone@example.test", None),
        ] {
            let writing = Writing {
                from: Some(chosen.to_owned()),
                ..Writing::PLAIN
            };
            let picked = account_for(&mut write, None, &writing).await.ok();
            assert_eq!(picked, from.as_ref().map(|(id, _)| id.clone()), "{chosen}");
            let draft = draft_new(&mut write, account.clone(), &[], "", "", at(1), &writing)
                .await
                .unwrap();
            assert_eq!(draft.identity, from.map_or(own, |(_, id)| id), "{chosen}");
        }
    }
}
