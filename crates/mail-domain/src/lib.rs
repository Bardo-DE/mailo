//! Product vocabulary for the mail client. Pure data and pure functions.
//!
//! This crate has no I/O, no async runtime, no clock, and no knowledge of SQL or of any wire
//! protocol's syntax. It does own [`RemoteRef`] and [`ProtoOp`] — "this message, over there"
//! and "do this remotely" are product vocabulary that `mail-store` must persist, and
//! `mail-store` cannot see `mail-proto`. The one seam it names is the calendar store
//! ([`calendar::CalendarStore`]), which each platform implements over its own.
//!
//! The formats a mail client reads and writes as bytes in, values out are here too: messages
//! ([`mime`]), vCard and iCalendar ([`pim`]), and mail at rest in files ([`archive`]).

pub mod account;
pub mod address;
pub mod app;
pub mod archive;
pub mod autocrypt;
pub mod bidi;
pub mod blob_hash;
pub mod calendar;
pub mod commit;
pub mod content;
pub mod content_id;
pub mod draft;
pub mod error;
pub mod filter;
pub mod folder;
pub mod hue;
pub mod id;
pub mod incoming;
pub mod ingest;
pub mod invite;
pub mod jmap_id;
pub mod junk;
pub mod keyword;
pub mod mailing_list;
pub mod media_type;
pub mod message;
pub mod message_id;
pub mod mime;
pub mod missed;
pub mod op;
pub mod parts;
pub mod pgp;
pub mod pim;
pub mod presets;
pub mod priority;
pub mod protect;
pub mod providers;
pub mod receipt;
pub mod remote;
pub mod retry;
pub mod rule;
pub mod section;
pub mod senders;
pub mod signature;
pub mod signing;
pub mod smime;
pub mod state;
pub mod template;
pub mod term;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod threading;
pub mod view;
pub mod words;

pub use account::{
    AccountCaps, AccountPlan, ArchiveMeans, AuthPlan, Condstore, ConnectionBudget, Endpoint,
    ExpungeMeans, FolderRoles, GraphReach, HttpAuth, Identity, Incoming, LeaveOnServer, MoveExt,
    OAuthIssuer, Outgoing, SaslMech, ServerLabels, ServerThreads, Supported, Tls, Username,
    WatchMode,
};
pub use address::{Address, EmailAddress};
pub use autocrypt::{AutocryptPeer, Sighting};
pub use bidi::strip_overrides;
pub use blob_hash::BlobHash;
// `Written` is `commit::Written`: another `Written` is exported below, and callers glob this crate.
pub use commit::{Commit, Expect, Queue, Resolve, Row, Taught, UndoId, Unplaced};
pub use content::{Attachment, Body, Inline, Label, PartContent, embeddable};
pub use content_id::ContentId;
pub use draft::{Draft, Original, PendingAttachment, ReplyScope, ReplyStands, SendState};
pub use error::{FolderError, ParseAddressError, ParseFingerprintError, ParseSectionError};
pub use filter::{
    Category, DateRange, FileNameMatch, Filed, Filter, Leaving, MatchCtx, Placed, Placing,
    TextMatch, Words,
};
pub use folder::{
    Folder, FolderContents, FolderCtx, FolderWork, Holds, NonEmpty, SpecialUse, Subscription,
};
pub use hue::{FLAG_BIT_KEYWORDS, Hue};
pub use id::{
    AccountId, AccountIdError, ChangeId, DraftId, IdentityId, LabelId, MessageId, OutboxId, RuleId,
    SignatureId, TemplateId, ThreadId, ViewId,
};
pub use incoming::{Caps, Filing};
pub use ingest::{Fetched, Import, Ingest, Kept};
pub use invite::{Attendance, InviteAnswer};
pub use jmap_id::{
    JmapAccountId, JmapBlobId, JmapEmailId, JmapIdentityId, JmapMailboxId, JmapThreadId,
};
pub use junk::{Judged, JunkCounts};
pub use keyword::{THUNDERBIRD_TAGS, keyword_label, label_keyword};
pub use mailing_list::Via;
pub use message::{Message, MessageKey, SortFacts, Thread, ThreadSummary};
pub use message_id::RfcMessageId;
pub use missed::Missed;
pub use op::{
    Action, Applied, Change, On, Op, OpKind, OpPreview, Patch, RemoteIntent, Target,
    report_phishing, withdraw_report,
};
pub use parts::PartTree;
pub use pgp::{
    Encryption, KeySource, KeyTrust, PgpKey, SecretHeld, SignatureProblem, Verification,
    parse_fingerprint,
};
pub use priority::Priority;
pub use protect::Mode;
pub use receipt::{DeliveryReport, Keyword, ReceiptAnswer, ReceiptRequest};
pub use remote::{JMAP_ALL, MailboxRef, ProtoOp, RemoteRef, SyncCursor, SystemFlag, UidValidity};
pub use retry::{Retry, Retryable};
pub use rule::{AfterMatch, Rule, RuleAction, RuleState, Vacation};
pub use section::Section;
pub use senders::{PatternError, SenderPattern};
pub use signature::{Signature, SignatureUse, UNNAMED_SIGNATURE};
pub use smime::{
    BadSignature, CertProblem, CertSource, SmimeCert, SmimeEncryption, SmimeVerification,
    parse_cert_fingerprint,
};
pub use state::{
    Attachments, FollowUp, IsDefault, LabelOrigin, MailboxRole, MailboxSet, Membership, Mute, Pin,
    ReadState, ReplyMark, ReplyMarks, Report, Snooze, Star, Threading,
};
pub use template::Template;
pub use term::Term;
pub use threading::{ThreadInput, sort_subject, thread, thread_with};
pub use view::{Cursor, GroupKey, Page, PageReq, Property, Query, Sort, SortDir, View, ViewKind};
pub use words::{NO_SUBJECT, human_size, subject_or_none};
