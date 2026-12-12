//! Every encoding of a value in a column, in one place: ids are 16 bytes, an account is its text,
//! an instant is unix milliseconds, an enum is a word, a hash is 32 bytes.

use jiff::Timestamp;
use mail_domain::{
    Address, Attendance, BlobHash, EmailAddress, FollowUp, Holds, Hue, IsDefault, KeySource,
    KeyTrust, LabelOrigin, MailboxRole, MessageKey, Mute, Pin, ReadState, ReceiptAnswer, RemoteRef,
    RfcMessageId, SecretHeld, Section, Snooze, SpecialUse, Star, Subscription,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::StoreError;

/// Why a stored value could not be read back.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    #[error("an id of {0} bytes, not 16")]
    IdLength(usize),
    #[error("a hash of {0} bytes, not 32")]
    HashLength(usize),
    #[error("an account id that is not one: {0}")]
    Account(String),
    #[error("{0} ms is not an instant")]
    Instant(i64),
    #[error("{word:?} is not a {kind}")]
    Word { kind: &'static str, word: String },
    #[error("an email address that is not one: {0}")]
    Email(String),
    #[error("JSON that is not the value: {0}")]
    Json(String),
}

/// Makes a [`StoreError::Unreadable`] naming what was being read, for `map_err`.
pub(crate) fn unreadable(what: &'static str) -> impl Fn(DecodeError) -> StoreError {
    move |why| StoreError::Unreadable { what, why }
}

/// An opaque value as the JSON text of its column.
pub(crate) fn to_json<T: Serialize>(what: &'static str, value: &T) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(|error| StoreError::Unreadable {
        what,
        why: DecodeError::Json(error.to_string()),
    })
}

/// An opaque value read back from the JSON text of its column.
pub(crate) fn from_json<T: DeserializeOwned>(
    what: &'static str,
    text: &str,
) -> Result<T, StoreError> {
    serde_json::from_str(text).map_err(|error| StoreError::Unreadable {
        what,
        why: DecodeError::Json(error.to_string()),
    })
}

/// The bytes a UUID id is bound as: an owned copy, so a statement can hold it.
pub(crate) fn id_blob(id: &Uuid) -> Vec<u8> {
    id.as_bytes().to_vec()
}

/// A UUID id read back from its bytes.
pub(crate) fn id_from(bytes: &[u8]) -> Result<Uuid, DecodeError> {
    Uuid::from_slice(bytes).map_err(|_| DecodeError::IdLength(bytes.len()))
}

/// A blob's hash read back from its 32 bytes.
pub(crate) fn hash_from(bytes: &[u8]) -> Result<BlobHash, DecodeError> {
    <[u8; 32]>::try_from(bytes)
        .map(BlobHash::from_bytes)
        .map_err(|_| DecodeError::HashLength(bytes.len()))
}

/// The bytes a blob's hash is bound as: an owned copy, so a statement can hold it.
pub(crate) fn hash_blob(hash: &BlobHash) -> Vec<u8> {
    hash.as_bytes().to_vec()
}

/// An account id read back from its text.
pub(crate) fn account_from(text: &str) -> Result<mail_domain::AccountId, DecodeError> {
    mail_domain::AccountId::parse(text).map_err(|_| DecodeError::Account(text.to_owned()))
}

/// An instant as stored: unix milliseconds. Sub-millisecond precision is dropped.
pub(crate) fn millis(instant: Timestamp) -> i64 {
    instant.as_millisecond()
}

/// An instant read back from unix milliseconds.
pub(crate) fn instant_from(millis: i64) -> Result<Timestamp, DecodeError> {
    Timestamp::from_millisecond(millis).map_err(|_| DecodeError::Instant(millis))
}

/// An optional instant read back from unix milliseconds.
pub(crate) fn instant_opt(millis: Option<i64>) -> Result<Option<Timestamp>, DecodeError> {
    millis.map(instant_from).transpose()
}

/// An email address read back from its text.
pub(crate) fn email_from(text: &str) -> Result<EmailAddress, DecodeError> {
    text.parse()
        .map_err(|_| DecodeError::Email(text.to_owned()))
}

/// An address read back from its name and its email column.
pub(crate) fn address_from(name: Option<String>, email: &str) -> Result<Address, DecodeError> {
    Ok(Address {
        name,
        email: email_from(email)?,
    })
}

/// Whether an identity is the default, as its flag column says it.
pub(crate) fn default_of(flag: bool) -> IsDefault {
    if flag {
        IsDefault::Default
    } else {
        IsDefault::Alternate
    }
}

/// The flag column of [`IsDefault`].
pub(crate) fn is_default(default: IsDefault) -> bool {
    default == IsDefault::Default
}

/// The subscription a flag column says.
pub(crate) fn subscription_of(flag: bool) -> Subscription {
    if flag {
        Subscription::Subscribed
    } else {
        Subscription::Unsubscribed
    }
}

/// The flag column of a [`Subscription`].
pub(crate) fn is_subscribed(subscription: Subscription) -> bool {
    subscription == Subscription::Subscribed
}

/// What a mailbox holds, as its flag column says.
pub(crate) fn holds_of(flag: bool) -> Holds {
    if flag {
        Holds::Mail
    } else {
        Holds::FoldersOnly
    }
}

/// The flag column of [`Holds`].
pub(crate) fn holds_mail(holds: Holds) -> bool {
    holds == Holds::Mail
}

/// An enum stored as a word. The table is the encoding, both ways, and its words are the ones the
/// column's `CHECK` lists.
pub(crate) trait Word: Copy + PartialEq + 'static {
    /// What the column holds, for an error.
    const KIND: &'static str;
    /// Each value and its word.
    const WORDS: &'static [(Self, &'static str)];

    fn word(self) -> &'static str {
        Self::WORDS
            .iter()
            .find(|(value, _)| *value == self)
            .map(|(_, word)| *word)
            .expect("WORDS names every value: the codec test checks it")
    }

    fn from_word(word: &str) -> Result<Self, DecodeError> {
        Self::WORDS
            .iter()
            .find(|(_, known)| *known == word)
            .map(|(value, _)| *value)
            .ok_or_else(|| DecodeError::Word {
                kind: Self::KIND,
                word: word.to_owned(),
            })
    }
}

impl Word for MailboxRole {
    const KIND: &'static str = "mailbox role";
    const WORDS: &'static [(Self, &'static str)] = &[
        (MailboxRole::Inbox, "inbox"),
        (MailboxRole::Archive, "archive"),
        (MailboxRole::Sent, "sent"),
        (MailboxRole::Drafts, "drafts"),
        (MailboxRole::Trash, "trash"),
        (MailboxRole::Spam, "spam"),
    ];
}

impl Word for SpecialUse {
    const KIND: &'static str = "special use";
    const WORDS: &'static [(Self, &'static str)] = &[
        (SpecialUse::Inbox, "inbox"),
        (SpecialUse::All, "all"),
        (SpecialUse::Archive, "archive"),
        (SpecialUse::Drafts, "drafts"),
        (SpecialUse::Flagged, "flagged"),
        (SpecialUse::Important, "important"),
        (SpecialUse::Junk, "junk"),
        (SpecialUse::Sent, "sent"),
        (SpecialUse::Trash, "trash"),
    ];
}

/// The schema's check also lists `teal`, `pink` and `brown`, which no `Hue` is yet.
impl Word for Hue {
    const KIND: &'static str = "hue";
    const WORDS: &'static [(Self, &'static str)] = &[
        (Hue::Red, "red"),
        (Hue::Orange, "orange"),
        (Hue::Yellow, "yellow"),
        (Hue::Green, "green"),
        (Hue::Blue, "blue"),
        (Hue::Purple, "purple"),
        (Hue::Gray, "gray"),
    ];
}

impl Word for LabelOrigin {
    const KIND: &'static str = "label origin";
    const WORDS: &'static [(Self, &'static str)] = &[
        (LabelOrigin::User, "user"),
        (LabelOrigin::Provider, "provider"),
    ];
}

// rule, junk

impl Word for mail_domain::RuleState {
    const KIND: &'static str = "rule state";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_domain::RuleState::Enabled, "enabled"),
        (mail_domain::RuleState::Disabled, "disabled"),
    ];
}

impl Word for mail_domain::AfterMatch {
    const KIND: &'static str = "after-match";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_domain::AfterMatch::Continue, "continue"),
        (mail_domain::AfterMatch::Stop, "stop"),
    ];
}

impl Word for mail_domain::Judged {
    const KIND: &'static str = "junk verdict";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_domain::Judged::Spam, "spam"),
        (mail_domain::Judged::Ham, "ham"),
    ];
}

// -- key: OpenPGP keys, Autocrypt peers and S/MIME certificates ------------------------------

impl Word for KeySource {
    const KIND: &'static str = "key source";
    const WORDS: &'static [(Self, &'static str)] = &[
        (KeySource::Generated, "generated"),
        (KeySource::Imported, "imported"),
        (KeySource::Wkd, "wkd"),
        (KeySource::Autocrypt, "autocrypt"),
        (KeySource::Gossip, "gossip"),
    ];
}

impl Word for mail_domain::CertSource {
    const KIND: &'static str = "certificate source";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_domain::CertSource::Identity, "identity"),
        (mail_domain::CertSource::Imported, "imported"),
        (mail_domain::CertSource::Received, "received"),
    ];
}

impl Word for KeyTrust {
    const KIND: &'static str = "key trust";
    const WORDS: &'static [(Self, &'static str)] = &[
        (KeyTrust::Unverified, "unverified"),
        (KeyTrust::Verified, "verified"),
    ];
}

impl Word for SecretHeld {
    const KIND: &'static str = "secret held";
    const WORDS: &'static [(Self, &'static str)] =
        &[(SecretHeld::Absent, "absent"), (SecretHeld::Held, "held")];
}

impl Word for email_crypto::openpgp::autocrypt::PreferEncrypt {
    const KIND: &'static str = "prefer-encrypt";
    const WORDS: &'static [(Self, &'static str)] = &[
        (
            email_crypto::openpgp::autocrypt::PreferEncrypt::NoPreference,
            "no_preference",
        ),
        (
            email_crypto::openpgp::autocrypt::PreferEncrypt::Mutual,
            "mutual",
        ),
    ];
}

/// An OpenPGP fingerprint as stored: upper-case hex.
pub(crate) fn pgp_fingerprint_text(fingerprint: email_crypto::openpgp::Fingerprint) -> String {
    fingerprint.to_string()
}

/// An OpenPGP fingerprint read back from its hex.
pub(crate) fn pgp_fingerprint_from(
    text: &str,
) -> Result<email_crypto::openpgp::Fingerprint, DecodeError> {
    text.parse().map_err(|_| DecodeError::Word {
        kind: "OpenPGP fingerprint",
        word: text.to_owned(),
    })
}

/// An OpenPGP key id as stored: upper-case hex.
pub(crate) fn key_id_text(id: email_crypto::openpgp::KeyId) -> String {
    id.to_string()
}

/// An OpenPGP key id read back from its hex.
pub(crate) fn key_id_from(text: &str) -> Result<email_crypto::openpgp::KeyId, DecodeError> {
    text.parse().map_err(|_| DecodeError::Word {
        kind: "OpenPGP key id",
        word: text.to_owned(),
    })
}

/// An S/MIME certificate fingerprint as stored: upper-case hex of the SHA-256 of the DER.
pub(crate) fn cert_fingerprint_text(fingerprint: email_crypto::smime::Fingerprint) -> String {
    fingerprint.to_string()
}

/// An S/MIME certificate fingerprint read back from its hex.
pub(crate) fn cert_fingerprint_from(
    text: &str,
) -> Result<email_crypto::smime::Fingerprint, DecodeError> {
    text.parse().map_err(|_| DecodeError::Word {
        kind: "certificate fingerprint",
        word: text.to_owned(),
    })
}

/// An address as it is matched: trimmed and lower-cased, as `pgp_key_email` and friends keep it.
pub(crate) fn address_key(address: &str) -> String {
    address.trim().to_ascii_lowercase()
}

// ---- contact

impl Word for mail_logic::contact::Kind {
    const KIND: &'static str = "contact kind";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_logic::contact::Kind::Person, "person"),
        (mail_logic::contact::Kind::Bulk, "bulk"),
        (mail_logic::contact::Kind::Own, "own"),
    ];
}

impl Word for mail_logic::contact::learn::NameRank {
    const KIND: &'static str = "name rank";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_logic::contact::learn::NameRank::Unnamed, "unnamed"),
        (mail_logic::contact::learn::NameRank::Received, "received"),
        (mail_logic::contact::learn::NameRank::Written, "written"),
        (mail_logic::contact::learn::NameRank::Given, "given"),
    ];
}

impl Word for crate::contact::Edit {
    const KIND: &'static str = "card edit state";
    const WORDS: &'static [(Self, &'static str)] = &[
        (crate::contact::Edit::Synced, "synced"),
        (crate::contact::Edit::Edited, "edited"),
        (crate::contact::Edit::Refused, "refused"),
    ];
}

/// A contact's origin as its two columns: the word, and the source a book's entry names.
pub(crate) fn origin_columns(origin: &mail_logic::contact::Origin) -> (&'static str, Option<&str>) {
    use mail_logic::contact::Origin;
    match origin {
        Origin::History => ("history", None),
        Origin::Manual => ("manual", None),
        Origin::Book(source) => ("book", Some(source.as_str())),
    }
}

/// A contact's origin read back from its two columns.
pub(crate) fn origin_from(
    word: &str,
    source: Option<String>,
) -> Result<mail_logic::contact::Origin, DecodeError> {
    use mail_logic::contact::Origin;
    match (word, source) {
        ("history", None) => Ok(Origin::History),
        ("manual", None) => Ok(Origin::Manual),
        ("book", Some(source)) => Ok(Origin::Book(source)),
        (word, _) => Err(DecodeError::Word {
            kind: "contact origin",
            word: word.to_owned(),
        }),
    }
}

// ---- message and thread

/// A `Message-ID`, `In-Reply-To` or `References` entry read back from its text.
pub(crate) fn rfc_from(text: &str) -> Result<RfcMessageId, DecodeError> {
    RfcMessageId::parse(text).ok_or_else(|| DecodeError::Word {
        kind: "Message-ID",
        word: text.to_owned(),
    })
}

/// An IMAP section read back from its text.
pub(crate) fn section_from(text: &str) -> Result<Section, DecodeError> {
    text.parse().map_err(|_| DecodeError::Word {
        kind: "section",
        word: text.to_owned(),
    })
}

/// A byte count or a number of rows as stored. Nothing is past `i64::MAX`, so the cap loses
/// nothing a message can be.
pub(crate) fn int_of(count: u64) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

/// A byte count or a number of rows read back; a negative one is not one.
pub(crate) fn count_of(stored: i64) -> Result<u64, DecodeError> {
    u64::try_from(stored).map_err(|_| DecodeError::Word {
        kind: "count",
        word: stored.to_string(),
    })
}

/// The columns of a message's dedup key: `key_rfc`, `key_gmail` and `key_synthetic`, one set. A
/// Gmail id is a 64-bit number whose bits are kept as they are, so it reads back whole.
pub(crate) fn key_columns(key: &MessageKey) -> (Option<String>, Option<i64>, Option<Vec<u8>>) {
    match key {
        MessageKey::Rfc(id) => (Some(id.as_str().to_owned()), None, None),
        MessageKey::Gmail(id) => (None, Some(i64::from_ne_bytes(id.to_ne_bytes())), None),
        MessageKey::Synthetic(digest) => (None, None, Some(digest.to_vec())),
    }
}

/// A dedup key read back from its three columns, of which the schema's check keeps exactly one.
pub(crate) fn key_from(
    rfc: Option<String>,
    gmail: Option<i64>,
    synthetic: Option<Vec<u8>>,
) -> Result<MessageKey, DecodeError> {
    match (rfc, gmail, synthetic) {
        (Some(text), None, None) => rfc_from(&text).map(MessageKey::Rfc),
        (None, Some(id), None) => Ok(MessageKey::Gmail(u64::from_ne_bytes(id.to_ne_bytes()))),
        (None, None, Some(bytes)) => <[u8; 32]>::try_from(bytes.as_slice())
            .map(MessageKey::Synthetic)
            .map_err(|_| DecodeError::HashLength(bytes.len())),
        _ => Err(DecodeError::Word {
            kind: "message key",
            word: "not exactly one of the three".to_owned(),
        }),
    }
}

/// Whether a message is read, as its flag column says.
pub(crate) fn read_of(flag: bool) -> ReadState {
    if flag {
        ReadState::Read
    } else {
        ReadState::Unread
    }
}

/// The flag column of a [`ReadState`].
pub(crate) fn is_read(state: ReadState) -> bool {
    state == ReadState::Read
}

/// Whether a message is starred, as its flag column says.
pub(crate) fn star_of(flag: bool) -> Star {
    if flag { Star::Starred } else { Star::Unstarred }
}

/// The flag column of a [`Star`].
pub(crate) fn is_starred(star: Star) -> bool {
    star == Star::Starred
}

/// Whether a thread is muted, as its flag column says.
pub(crate) fn mute_of(flag: bool) -> Mute {
    if flag { Mute::Muted } else { Mute::Unmuted }
}

/// The flag column of a [`Mute`].
pub(crate) fn is_muted(mute: Mute) -> bool {
    mute == Mute::Muted
}

/// A snooze read back from `snoozed_until`.
pub(crate) fn snooze_of(until: Option<i64>) -> Result<Snooze, DecodeError> {
    Ok(instant_opt(until)?.map_or(Snooze::Inactive, Snooze::Until))
}

/// The `snoozed_until` column of a [`Snooze`].
pub(crate) fn snoozed_until(snooze: Snooze) -> Option<i64> {
    match snooze {
        Snooze::Inactive => None,
        Snooze::Until(at) => Some(millis(at)),
    }
}

/// A pin read back from `pin_rank`.
pub(crate) fn pin_of(rank: Option<i64>) -> Pin {
    rank.map_or(Pin::Unpinned, Pin::Rank)
}

/// The `pin_rank` column of a [`Pin`].
pub(crate) fn pin_rank(pin: Pin) -> Option<i64> {
    match pin {
        Pin::Unpinned => None,
        Pin::Rank(rank) => Some(rank),
    }
}

/// A reminder read back from `follow_up_at`, `follow_up_set` and `follow_up_returned`, of which
/// the schema's check keeps the first two together.
pub(crate) fn follow_up_of(
    at: Option<i64>,
    set: Option<i64>,
    returned: bool,
) -> Result<FollowUp, DecodeError> {
    Ok(match (instant_opt(at)?, instant_opt(set)?) {
        (Some(at), Some(set)) if returned => FollowUp::Returned { at, set },
        (Some(at), Some(set)) => FollowUp::Until { at, set },
        _ => FollowUp::Inactive,
    })
}

/// The `follow_up_at`, `follow_up_set` and `follow_up_returned` columns of a [`FollowUp`].
pub(crate) fn follow_up_columns(follow_up: FollowUp) -> (Option<i64>, Option<i64>, bool) {
    match follow_up {
        FollowUp::Inactive => (None, None, false),
        FollowUp::Until { at, set } => (Some(millis(at)), Some(millis(set)), false),
        FollowUp::Returned { at, set } => (Some(millis(at)), Some(millis(set)), true),
    }
}

/// The sender of a message read back from its two columns; no email is no sender.
pub(crate) fn sender_from(
    name: Option<String>,
    email: Option<String>,
) -> Result<Option<Address>, DecodeError> {
    email.map(|email| address_from(name, &email)).transpose()
}

/// The two columns a message's sender is written as.
pub(crate) fn sender_columns(from: Option<&Address>) -> (Option<String>, Option<String>) {
    from.map_or((None, None), |from| {
        (from.name.clone(), Some(from.email.as_str().to_owned()))
    })
}

/// Which header of a message an address in `message_address` is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AddressKind {
    To,
    Cc,
    Bcc,
    ReplyTo,
}

impl Word for AddressKind {
    const KIND: &'static str = "address kind";
    const WORDS: &'static [(Self, &'static str)] = &[
        (AddressKind::To, "to"),
        (AddressKind::Cc, "cc"),
        (AddressKind::Bcc, "bcc"),
        (AddressKind::ReplyTo, "reply_to"),
    ];
}

impl Word for ReceiptAnswer {
    const KIND: &'static str = "receipt answer";
    const WORDS: &'static [(Self, &'static str)] = &[
        (ReceiptAnswer::Sent, "sent"),
        (ReceiptAnswer::Declined, "declined"),
    ];
}

impl Word for Attendance {
    const KIND: &'static str = "attendance";
    const WORDS: &'static [(Self, &'static str)] = &[
        (Attendance::Accepted, "accepted"),
        (Attendance::Declined, "declined"),
        (Attendance::Tentative, "tentative"),
    ];
}

// ---- outbox and draft

/// The word a queued operation is filed under in `outbox.kind`: the tag its JSON carries.
pub(crate) fn op_kind(op: &mail_domain::ProtoOp) -> &'static str {
    use mail_domain::ProtoOp;
    match op {
        ProtoOp::FetchCaps => "fetch_caps",
        ProtoOp::ListFolders => "list_folders",
        ProtoOp::FetchEnvelopes { .. } => "fetch_envelopes",
        ProtoOp::FetchHeaders { .. } => "fetch_headers",
        ProtoOp::FetchBody { .. } => "fetch_body",
        ProtoOp::SetFlags { .. } => "set_flags",
        ProtoOp::SetMailbox { .. } => "set_mailbox",
        ProtoOp::SetLabels { .. } => "set_labels",
        ProtoOp::File { .. } => "file",
        ProtoOp::AddKeyword { .. } => "add_keyword",
        ProtoOp::Append { .. } => "append",
        ProtoOp::Submit { .. } => "submit",
        ProtoOp::FetchFlags { .. } => "fetch_flags",
        ProtoOp::ListRemote { .. } => "list_remote",
        ProtoOp::Expunge { .. } => "expunge",
        ProtoOp::Destroy { .. } => "destroy",
        ProtoOp::FetchStructure { .. } => "fetch_structure",
        ProtoOp::FetchSections { .. } => "fetch_sections",
        ProtoOp::Watch { .. } => "watch",
        ProtoOp::Folder(_) => "folder",
        ProtoOp::KeepDraft { .. } => "keep_draft",
        ProtoOp::DropDraft { .. } => "drop_draft",
        ProtoOp::Copy { .. } => "copy",
        ProtoOp::SetFlag { .. } => "set_flag",
    }
}

impl Word for mail_domain::ReceiptRequest {
    const KIND: &'static str = "receipt request";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_domain::ReceiptRequest::Unrequested, "unrequested"),
        (mail_domain::ReceiptRequest::Requested, "requested"),
    ];
}

impl Word for mail_domain::DeliveryReport {
    const KIND: &'static str = "delivery report";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_domain::DeliveryReport::Unrequested, "unrequested"),
        (mail_domain::DeliveryReport::Requested, "requested"),
    ];
}

impl Word for mail_domain::Priority {
    const KIND: &'static str = "priority";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_domain::Priority::High, "high"),
        (mail_domain::Priority::Normal, "normal"),
        (mail_domain::Priority::Low, "low"),
    ];
}

impl Word for mail_domain::Mode {
    const KIND: &'static str = "protection mode";
    const WORDS: &'static [(Self, &'static str)] = &[
        (mail_domain::Mode::Sign, "sign"),
        (mail_domain::Mode::Encrypt, "encrypt"),
        (mail_domain::Mode::SignAndEncrypt, "sign_and_encrypt"),
    ];
}

/// An optional protection mode read back from its word; no word is not asked.
pub(crate) fn mode_from(word: Option<String>) -> Result<Option<mail_domain::Mode>, DecodeError> {
    word.map(|word| mail_domain::Mode::from_word(&word))
        .transpose()
}

/// The columns a draft's send state is written as.
pub(crate) struct StateColumns {
    pub word: &'static str,
    pub at: Option<i64>,
    pub reason: Option<String>,
    pub retry: Option<String>,
    pub message: Option<Vec<u8>>,
}

/// A draft's send state as its columns: the word, `state_at` (when it leaves, or when it left),
/// and what a failure says.
pub(crate) fn state_columns(state: &mail_domain::SendState) -> Result<StateColumns, StoreError> {
    use mail_domain::SendState;
    let plain = |word| StateColumns {
        word,
        at: None,
        reason: None,
        retry: None,
        message: None,
    };
    Ok(match state {
        SendState::Editing => plain("editing"),
        SendState::Queued => plain("queued"),
        SendState::Sending => plain("sending"),
        SendState::Scheduled { at } => StateColumns {
            at: Some(millis(*at)),
            ..plain("scheduled")
        },
        SendState::Failed { reason, retry } => StateColumns {
            reason: Some(reason.clone()),
            retry: Some(to_json("draft failure", retry)?),
            ..plain("failed")
        },
        SendState::Sent { at, message } => StateColumns {
            at: Some(millis(*at)),
            message: message.map(|message| id_blob(message.as_uuid())),
            ..plain("sent")
        },
    })
}

/// A draft's send state read back from its columns, of which the schema's checks keep the
/// instant for the two states that have one and the failure for the one that has it.
pub(crate) fn state_from(
    word: &str,
    at: Option<i64>,
    reason: Option<String>,
    retry: Option<&str>,
    message: Option<&[u8]>,
) -> Result<mail_domain::SendState, StoreError> {
    use mail_domain::SendState;
    let what = "draft state";
    let missing = |part: &str| StoreError::Unreadable {
        what,
        why: DecodeError::Word {
            kind: "draft state",
            word: format!("{word} without {part}"),
        },
    };
    let at = || -> Result<Timestamp, StoreError> {
        instant_from(at.ok_or_else(|| missing("an instant"))?).map_err(unreadable(what))
    };
    Ok(match word {
        "editing" => SendState::Editing,
        "queued" => SendState::Queued,
        "sending" => SendState::Sending,
        "scheduled" => SendState::Scheduled { at: at()? },
        "failed" => SendState::Failed {
            reason: reason.ok_or_else(|| missing("a reason"))?,
            retry: from_json(what, retry.ok_or_else(|| missing("a retry"))?)?,
        },
        "sent" => SendState::Sent {
            at: at()?,
            message: message
                .map(|bytes| id_from(bytes).map(mail_domain::MessageId::from_uuid))
                .transpose()
                .map_err(unreadable(what))?,
        },
        other => {
            return Err(StoreError::Unreadable {
                what,
                why: DecodeError::Word {
                    kind: "draft state",
                    word: other.to_owned(),
                },
            });
        }
    })
}

// ---- remote and sync

/// A UIDVALIDITY or a UID as stored.
pub(crate) fn uint_of(number: u32) -> i64 {
    i64::from(number)
}

/// A UIDVALIDITY or a UID read back; one outside 32 bits is not one.
pub(crate) fn uint_from(stored: i64) -> Result<u32, DecodeError> {
    u32::try_from(stored).map_err(|_| DecodeError::Word {
        kind: "32-bit number",
        word: stored.to_string(),
    })
}

/// A server address read back from the columns every address statement names alike: the
/// protocol's word (`imap`, `pop`, `graph`, `jmap`), the mailbox path (`INBOX` for POP3, `*` for
/// JMAP), the IMAP UIDVALIDITY and UID, and the other protocols' own id.
pub(crate) fn remote_from(
    protocol: &str,
    path: String,
    uidvalidity: Option<i64>,
    uid: Option<i64>,
    token: Option<String>,
) -> Result<RemoteRef, DecodeError> {
    let broken = || DecodeError::Word {
        kind: "server address",
        word: protocol.to_owned(),
    };
    match protocol {
        "imap" => Ok(RemoteRef::Imap {
            mailbox: path,
            uidvalidity: uint_from(uidvalidity.ok_or_else(broken)?)?,
            uid: uint_from(uid.ok_or_else(broken)?)?,
        }),
        "pop" => Ok(RemoteRef::Pop {
            uidl: token.ok_or_else(broken)?,
        }),
        "graph" => Ok(RemoteRef::Graph {
            mailbox: path,
            id: token.ok_or_else(broken)?,
        }),
        "jmap" => Ok(RemoteRef::Jmap {
            email_id: token.ok_or_else(broken)?.into(),
        }),
        _ => Err(broken()),
    }
}

// ---- search and filter

/// The least whole millisecond that is not before `instant`: what `stored >= instant` and
/// `stored < instant` compare a stored millisecond with, so that they agree with the instants
/// themselves.
pub(crate) fn millis_ceil(instant: Timestamp) -> i64 {
    let nanos = instant.as_nanosecond();
    let whole = nanos.div_euclid(1_000_000) + i128::from(nanos.rem_euclid(1_000_000) != 0);
    // An instant is within a few hundred thousand years of the epoch: its milliseconds fit.
    i64::try_from(whole).unwrap_or(i64::MAX)
}

/// The greatest whole millisecond that is not after `instant`: what `stored <= instant` compares
/// a stored millisecond with.
pub(crate) fn millis_floor(instant: Timestamp) -> i64 {
    // As above: the milliseconds of an instant fit.
    i64::try_from(instant.as_nanosecond().div_euclid(1_000_000)).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_of_the_wrong_length_is_refused() {
        assert_eq!(hash_from(&[0; 31]), Err(DecodeError::HashLength(31)));
        let hash = BlobHash::from_bytes([7; 32]);
        assert_eq!(hash_from(&hash_blob(&hash)), Ok(hash));
    }

    #[test]
    fn an_instant_round_trips_at_millisecond_precision() {
        let instant = Timestamp::from_millisecond(1_765_584_000_123).unwrap();
        assert_eq!(instant_from(millis(instant)), Ok(instant));
    }

    #[test]
    fn an_id_of_the_wrong_length_is_refused() {
        assert_eq!(id_from(&[0; 15]), Err(DecodeError::IdLength(15)));
        let id = Uuid::new_v4();
        assert_eq!(id_from(&id_blob(&id)), Ok(id));
    }

    #[test]
    fn every_enum_has_a_word_and_reads_it_back() {
        fn round_trips<T: Word + std::fmt::Debug>(all: &[T]) {
            for value in all {
                assert_eq!(T::from_word(value.word()), Ok(*value));
            }
            assert!(T::from_word("no such word").is_err());
        }
        round_trips(&MailboxRole::ALL);
        round_trips(&Hue::ALL);
        round_trips(&[LabelOrigin::User, LabelOrigin::Provider]);
        round_trips(&[
            mail_domain::RuleState::Enabled,
            mail_domain::RuleState::Disabled,
        ]);
        round_trips(&[
            mail_domain::AfterMatch::Continue,
            mail_domain::AfterMatch::Stop,
        ]);
        round_trips(&[mail_domain::Judged::Spam, mail_domain::Judged::Ham]);
        round_trips(&[
            mail_domain::ReceiptRequest::Unrequested,
            mail_domain::ReceiptRequest::Requested,
        ]);
        round_trips(&[
            mail_domain::DeliveryReport::Unrequested,
            mail_domain::DeliveryReport::Requested,
        ]);
        round_trips(&[
            mail_domain::Priority::High,
            mail_domain::Priority::Normal,
            mail_domain::Priority::Low,
        ]);
        round_trips(&[
            mail_domain::Mode::Sign,
            mail_domain::Mode::Encrypt,
            mail_domain::Mode::SignAndEncrypt,
        ]);
        round_trips(&[
            SpecialUse::Inbox,
            SpecialUse::All,
            SpecialUse::Archive,
            SpecialUse::Drafts,
            SpecialUse::Flagged,
            SpecialUse::Important,
            SpecialUse::Junk,
            SpecialUse::Sent,
            SpecialUse::Trash,
        ]);
    }

    #[test]
    fn an_enum_word_is_one_of_the_schemas() {
        let schema = include_str!("../migrations/0001_baseline.sql");
        let words = |table: &'static [(_, &'static str)]| table.iter().map(|(_, word)| *word);
        let all = words(<SpecialUse as Word>::WORDS)
            .chain(<MailboxRole as Word>::WORDS.iter().map(|(_, word)| *word))
            .chain(<Hue as Word>::WORDS.iter().map(|(_, word)| *word))
            .chain(<LabelOrigin as Word>::WORDS.iter().map(|(_, word)| *word))
            .chain(
                <mail_domain::RuleState as Word>::WORDS
                    .iter()
                    .map(|(_, word)| *word),
            )
            .chain(
                <mail_domain::AfterMatch as Word>::WORDS
                    .iter()
                    .map(|(_, word)| *word),
            )
            .chain(
                <mail_domain::Judged as Word>::WORDS
                    .iter()
                    .map(|(_, word)| *word),
            );
        for word in all {
            assert!(schema.contains(&format!("'{word}'")), "{word}");
        }
    }
}
