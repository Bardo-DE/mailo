//! The session resource (RFC 8620 §2): where everything else is, and what the server allows.

use super::field::{malformed, object, opt_string, string, unsigned};
use super::{MAIL, QUOTA, SUBMISSION, VACATION};
use crate::ProtoError;
use mail_domain::JmapAccountId;
use serde_json::Value;

/// What a JMAP session resource said, reduced to what this client uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Where every method call is posted.
    pub api_url: String,
    /// A URI template (RFC 6570 level 1) with `accountId`, `blobId`, `type` and `name`.
    pub download_url: String,
    /// A URI template with `accountId`.
    pub upload_url: String,
    /// A URI template with `types`, `closeafter` and `ping`; `None` when the server offers no
    /// push, and then the account is polled.
    pub event_source_url: Option<String>,
    /// The account holding the user's mail: the primary account for the mail capability.
    pub account: JmapAccountId,
    /// Whether that account may send (`urn:ietf:params:jmap:submission`).
    pub submission: Submission,
    /// Whether its submissions may ask for delivery reports: the capability's
    /// `submissionExtensions` list `DSN` (RFC 8621 §1.3.2, RFC 3461).
    pub dsn: Dsn,
    /// Whether that account says how much of its storage is used (RFC 9425).
    pub quotas: Quotas,
    /// Whether that account has a vacation reply the server sends (RFC 8621 §8).
    pub vacation: Vacations,
    /// Whether that account's queries take `attachmentName`.
    pub attachment_names: AttachmentNames,
    pub limits: Limits,
    /// The name the server knows the user by.
    pub username: String,
    /// Changes when anything above does; a response carrying a different one means this
    /// session should be fetched again.
    pub state: String,
}

/// Whether the mail account can send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submission {
    Offered,
    Absent,
}

/// Whether the mail account's submission server takes RFC 3461's `NOTIFY` and `RET`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dsn {
    Offered,
    Absent,
}

/// Whether the mail account has quotas to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quotas {
    Offered,
    Absent,
}

/// Whether the mail account has a vacation reply to set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vacations {
    Offered,
    Absent,
}

/// Whether the mail account's queries can ask by an attachment's name ([`super::CYRUS_MAIL`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentNames {
    Searchable,
    Unsearchable,
}

/// The core capability's limits this client has to stay under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Most ids one `/get` may name. RFC 8620 requires at least 500 to be *recommended*; we
    /// take what the server says.
    pub max_objects_in_get: usize,
    /// Most method calls in one request.
    pub max_calls_in_request: usize,
    /// Largest blob one upload may carry, in octets.
    pub max_size_upload: u64,
    /// The mail capability's `maxSizeAttachmentsPerEmail` (RFC 8621 §1.3.1): the most one
    /// message's attachments may come to, decoded, in octets. Zero when the server does not say.
    pub max_size_attachments: u64,
}

impl Session {
    /// Parse a session resource.
    ///
    /// Refused when the server lists no account for mail: a JMAP server can hold contacts or
    /// calendars alone, and treating one of those as a mail account would sync nothing, quietly.
    pub fn parse(bytes: &[u8]) -> Result<Session, ProtoError> {
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|e| malformed(format!("the session is not JSON: {e}")))?;
        object(&value, "the session")?;
        let account = JmapAccountId::from(
            value
                .get("primaryAccounts")
                .and_then(|p| p.get(MAIL))
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ProtoError::Unsupported(
                        "JMAP mail: the session names no account for mail (no primary account \
                         for urn:ietf:params:jmap:mail)"
                            .to_owned(),
                    )
                })?,
        );
        let account_caps = value
            .get("accounts")
            .and_then(|a| a.get(account.as_str()))
            .and_then(|a| a.get("accountCapabilities"));
        let submission = match account_caps.and_then(|c| c.get(SUBMISSION)) {
            Some(_) => Submission::Offered,
            None => Submission::Absent,
        };
        // The extensions are the submission server's EHLO keywords, each with its arguments;
        // one that does not read is no reason to refuse the session, and is taken as none.
        let dsn = account_caps
            .and_then(|c| c.get(SUBMISSION))
            .and_then(|s| s.get("submissionExtensions"))
            .and_then(Value::as_object)
            .is_some_and(|extensions| extensions.keys().any(|k| k.eq_ignore_ascii_case("DSN")));
        let dsn = if dsn { Dsn::Offered } else { Dsn::Absent };
        let quotas = match account_caps.and_then(|c| c.get(QUOTA)) {
            Some(_) => Quotas::Offered,
            None => Quotas::Absent,
        };
        let vacation = match account_caps.and_then(|c| c.get(VACATION)) {
            Some(_) => Vacations::Offered,
            None => Vacations::Absent,
        };
        let attachment_names = match account_caps.and_then(|c| c.get(super::CYRUS_MAIL)) {
            Some(_) => AttachmentNames::Searchable,
            None => AttachmentNames::Unsearchable,
        };
        let core = value
            .get("capabilities")
            .and_then(|c| c.get(super::CORE))
            .ok_or_else(|| malformed("the session lists no core capability"))?;
        let limits = Limits {
            max_objects_in_get: clamp(unsigned(core, "maxObjectsInGet", 256)?),
            max_calls_in_request: clamp(unsigned(core, "maxCallsInRequest", 16)?),
            max_size_upload: unsigned(core, "maxSizeUpload", 0)?,
            // Only a measure for the composer, so one that does not read is no reason to refuse
            // the session: it is taken as unstated.
            max_size_attachments: account_caps
                .and_then(|c| c.get(MAIL))
                .and_then(|mail| mail.get("maxSizeAttachmentsPerEmail"))
                .and_then(Value::as_u64)
                .unwrap_or(0),
        };
        Ok(Session {
            api_url: string(&value, "apiUrl")?.to_owned(),
            download_url: string(&value, "downloadUrl")?.to_owned(),
            upload_url: string(&value, "uploadUrl")?.to_owned(),
            event_source_url: opt_string(&value, "eventSourceUrl")?
                .filter(|u| !u.is_empty())
                .map(str::to_owned),
            account,
            submission,
            dsn,
            quotas,
            vacation,
            attachment_names,
            limits,
            username: opt_string(&value, "username")?.unwrap_or("").to_owned(),
            state: opt_string(&value, "state")?.unwrap_or("").to_owned(),
        })
    }
}

/// A limit as a count we can use: at least one, and no more than this client would ever ask.
///
/// A server that says zero would otherwise make every batch empty and every loop endless.
fn clamp(n: u64) -> usize {
    n.clamp(1, 4096) as usize
}
