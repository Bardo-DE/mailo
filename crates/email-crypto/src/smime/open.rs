//! Reading: a received message decrypted and its signature checked, on demand.
//!
//! Handles `multipart/signed` with a `application/pkcs7-signature` part (RFC 8551 §3.5.3) at the
//! top or nested inside something else, and `application/pkcs7-mime` (§3.3, §3.5.2) holding
//! signed-data, enveloped-data or authEnveloped-data — the `x-` spellings of both included, and
//! the CMS read whether it arrives as DER or as the BER streaming encoders write. What comes back
//! is a whole message again, ready for a message parser (mailo's is `mail_mime::parse`): the decrypted or signed content under
//! the original header.
//!
//! Algorithms refused when reading (RFC 8551 §2.7, RFC 8550 §6): MD5 anywhere, SHA-1 in a
//! signature made after 2020, RC2 and single DES always, and triple DES in mail dated after 2023.

use super::asn1;
use super::ber::{self, Implicit};
use super::cert::Certificate;
use super::decrypt::decrypt;
use super::keys::Identity;
use super::verify::signed_data;
use super::{
    BadSignature, Encryption, MalformedSignature, ObjectIdentifier, UnreadableReason, Verification,
};
use crate::entity::{ContentType, Entity, MAX_DEPTH, crlf, is_content_field};
use crate::{Coverage, Limits, Result, Timestamp};
use cms::content_info::ContentInfo;
use cms::enveloped_data::{EnvelopedData, RecipientIdentifier, RecipientInfo, RecipientInfos};
use der::{Decode, Encode};
use email_headers::header::{field_name, fields};

/// What [`open`] may use.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Keys<'a> {
    /// The user's identities the message may be encrypted to — those [`recipients`] names.
    pub identities: &'a [Identity],
    /// Certificates the client holds: a signer's the message does not carry, and issuers.
    pub certs: &'a [Certificate],
    /// Trust anchors: the operating system's, and certificates the user trusts.
    pub anchors: &'a [Certificate],
    /// Now: when a signature states no signing time, its certificate is checked for now.
    pub now: Timestamp,
}

impl<'a> Keys<'a> {
    /// These `identities` to decrypt with, `certs` to find signers and issuers among, `anchors`
    /// to trust, and `now` for when a signature states no time.
    #[must_use]
    pub fn new(
        identities: &'a [Identity],
        certs: &'a [Certificate],
        anchors: &'a [Certificate],
        now: Timestamp,
    ) -> Keys<'a> {
        Keys {
            identities,
            certs,
            anchors,
            now,
        }
    }
}

/// The certificate a signature was made with, and the issuers the message carried beside it:
/// what the client keeps of a correspondent's signed mail.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Signer {
    /// The signer's certificate.
    pub cert: Certificate,
    /// The issuers' certificates the message carried beside it.
    pub chain: Vec<Certificate>,
}

/// A message opened for reading.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Opened {
    /// The message as the reader should show it: decrypted, or with the signature taken off,
    /// under the original header. Parse it with a message parser (mailo's is `mail_mime::parse`). Plaintext: not to be
    /// stored.
    pub message: Vec<u8>,
    /// Whether and how the message was encrypted.
    pub encryption: Encryption,
    /// What checking its signature found.
    pub verification: Verification,
    /// The certificate that made the signature, whatever the verdict on it — `None` when there
    /// was no signature or no certificate for it.
    pub signer: Option<Signer>,
}

/// How an encrypted message names one of the certificates it is encrypted to.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RecipientId {
    /// By the issuer's distinguished name and the certificate's serial number (RFC 5652 section
    /// 6.2.1, `IssuerAndSerialNumber`).
    IssuerSerial {
        /// The issuer's distinguished name, RFC 4514.
        issuer: String,
        /// The serial number's bytes.
        serial: Vec<u8>,
    },
    /// By the certificate's subject key identifier.
    KeyId(Vec<u8>),
    /// A key-agreement recipient: an elliptic-curve certificate, which this client does not
    /// decrypt for.
    KeyAgreement,
}

impl RecipientId {
    /// Whether this identifies `cert`.
    #[must_use]
    pub fn identifies(&self, cert: &Certificate) -> bool {
        let tbs = &cert.inner.tbs_certificate;
        match self {
            RecipientId::IssuerSerial { issuer, serial } => {
                tbs.issuer.to_string() == *issuer
                    && tbs.serial_number.as_bytes() == serial.as_slice()
            }
            RecipientId::KeyId(id) => cert.subject_key_id().as_deref() == Some(id.as_slice()),
            RecipientId::KeyAgreement => false,
        }
    }

    fn of(rid: &RecipientIdentifier) -> RecipientId {
        match rid {
            RecipientIdentifier::IssuerAndSerialNumber(ias) => RecipientId::IssuerSerial {
                issuer: ias.issuer.to_string(),
                serial: ias.serial_number.as_bytes().to_vec(),
            },
            RecipientIdentifier::SubjectKeyIdentifier(ski) => {
                RecipientId::KeyId(ski.0.as_bytes().to_vec())
            }
        }
    }
}

impl std::fmt::Display for RecipientId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecipientId::IssuerSerial { issuer, serial } => {
                write!(f, "serial {} from {issuer}", hex::encode_upper(serial))
            }
            RecipientId::KeyId(id) => write!(f, "key id {}", hex::encode_upper(id)),
            RecipientId::KeyAgreement => f.write_str("an elliptic-curve (key agreement) recipient"),
        }
    }
}

const SIGNATURE_TYPES: [&str; 2] = [
    "application/pkcs7-signature",
    "application/x-pkcs7-signature",
];
const MIME_TYPES: [&str; 2] = ["application/pkcs7-mime", "application/x-pkcs7-mime"];

fn is_signed(kind: &ContentType) -> bool {
    kind.mime == "multipart/signed"
        && kind
            .param("protocol")
            .is_some_and(|p| SIGNATURE_TYPES.iter().any(|t| p.eq_ignore_ascii_case(t)))
}

fn is_pkcs7(kind: &ContentType) -> bool {
    MIME_TYPES.contains(&kind.mime.as_str())
}

/// The certificates an encrypted message is encrypted to, so the caller can fetch only those
/// private keys. `None` when the message is not S/MIME encrypted.
#[must_use]
pub fn recipients(raw: &[u8]) -> Option<Vec<RecipientId>> {
    if Limits::default().check_input(raw.len()).is_err() {
        return None;
    }
    let top = Entity::of(raw);
    if !is_pkcs7(&top.content_type()) {
        return None;
    }
    let info = content_info(top)?;
    let infos = match info.content_type {
        asn1::ENVELOPED_DATA => enveloped(&info)?.recip_infos,
        asn1::AUTH_ENVELOPED_DATA => auth_enveloped(&info)?.recip_infos,
        _ => return None,
    };
    Some(ids(&infos))
}

pub(super) fn ids(infos: &RecipientInfos) -> Vec<RecipientId> {
    infos
        .0
        .iter()
        .map(|info| match info {
            RecipientInfo::Ktri(ktri) => RecipientId::of(&ktri.rid),
            _ => RecipientId::KeyAgreement,
        })
        .collect()
}

/// `raw` opened with `keys`: decrypted if it is encrypted to one of `keys.identities`, its
/// signature checked. `None` when it carries no S/MIME at all, or when it is past
/// [`Limits::default`]: see [`open_with`] to tell the two apart.
#[must_use]
pub fn open(raw: &[u8], keys: &Keys<'_>) -> Option<Opened> {
    open_with(raw, keys, &Limits::default()).ok().flatten()
}

/// As [`open`], within `limits`: a message larger than [`Limits::max_input`] or with more than
/// [`Limits::max_parts`] MIME parts is an [`ErrorKind::LimitExceeded`](crate::ErrorKind) error
/// rather than a message with nothing in it.
pub fn open_with(raw: &[u8], keys: &Keys<'_>, limits: &Limits) -> Result<Option<Opened>> {
    limits.check_input(raw.len())?;
    let top = Entity::bounded(raw, limits.max_parts);
    top.check_parts()?;
    Ok(open_checked(raw, top, keys))
}

fn open_checked(raw: &[u8], top: Entity<'_>, keys: &Keys<'_>) -> Option<Opened> {
    let kind = top.content_type();
    if !is_signed(&kind) && !is_pkcs7(&kind) && !kind.mime.starts_with("multipart/") {
        return None;
    }
    let (from, date) = sender(top.head);
    let from = from.as_deref();
    if is_signed(&kind) {
        let checked = detached(top, keys, Coverage::Whole, from)?;
        return Some(Opened {
            message: shown(top.head, &checked.content),
            encryption: Encryption::NotEncrypted,
            verification: checked.verification,
            signer: checked.signer,
        });
    }
    if is_pkcs7(&kind) {
        return Some(opaque(top, keys, from, date));
    }
    if kind.mime.starts_with("multipart/") {
        // A signed part inside something larger — a mailing list's footer beside it — covers
        // only part of what the reader shows.
        let checked = nested(top, keys, from, 0)?;
        return Some(Opened {
            message: raw.to_vec(),
            encryption: Encryption::NotEncrypted,
            verification: checked.verification,
            signer: checked.signer,
        });
    }
    None
}

/// The sender's address and the message's date, from its header.
fn sender(head: &[u8]) -> (Option<String>, Option<Timestamp>) {
    let mut block = head.to_vec();
    block.extend_from_slice(b"\r\n");
    let Some(parsed) = mail_parser::MessageParser::default().parse_headers(&block) else {
        return (None, None);
    };
    let from = parsed
        .from()
        .and_then(|a| a.first())
        .and_then(|a| a.address())
        .map(|a| a.trim().to_ascii_lowercase());
    let date = parsed
        .date()
        .and_then(|d| Timestamp::from_second(d.to_timestamp()).ok());
    (from, date)
}

/// A signature checked: the content it covers, as the reader should show it, and the verdict.
pub(super) struct Checked {
    pub content: Vec<u8>,
    pub verification: Verification,
    pub signer: Option<Signer>,
}

/// The CMS object in an `application/pkcs7-mime` or `-signature` part.
fn content_info(entity: Entity<'_>) -> Option<ContentInfo> {
    let bytes = email_headers::decode_part(entity.raw, b"");
    ber::decode::<ContentInfo>(&bytes, Implicit::Keep)
}

pub(super) fn inner<T: for<'a> Decode<'a>>(info: &ContentInfo, implicit: Implicit) -> Option<T> {
    ber::decode::<T>(&info.content.to_der().ok()?, implicit)
}

pub(super) fn enveloped(info: &ContentInfo) -> Option<EnvelopedData> {
    inner(info, Implicit::Keep).or_else(|| inner(info, Implicit::Join))
}

pub(super) fn auth_enveloped(info: &ContentInfo) -> Option<asn1::AuthEnvelopedData> {
    inner(info, Implicit::Keep).or_else(|| inner(info, Implicit::Join))
}

/// An `application/pkcs7-mime` part: signed-data opened and checked, or enveloped data
/// decrypted and whatever is inside it read in turn.
fn opaque(top: Entity<'_>, keys: &Keys<'_>, from: Option<&str>, date: Option<Timestamp>) -> Opened {
    let unreadable = |why: UnreadableReason| Opened {
        message: top.raw.to_vec(),
        encryption: Encryption::Unreadable { why },
        verification: Verification::NoSignature,
        signer: None,
    };
    let Some(info) = content_info(top) else {
        return unreadable(UnreadableReason::Part);
    };
    match info.content_type {
        asn1::SIGNED_DATA => {
            let checked = signed_data(&info, None, keys, Coverage::Whole, from);
            Opened {
                message: shown(top.head, &checked.content),
                encryption: Encryption::NotEncrypted,
                verification: checked.verification,
                signer: checked.signer,
            }
        }
        asn1::ENVELOPED_DATA | asn1::AUTH_ENVELOPED_DATA => {
            match decrypt(&info, keys, date) {
                Err(encryption) => Opened {
                    message: top.raw.to_vec(),
                    encryption,
                    verification: Verification::NoSignature,
                    signer: None,
                },
                Ok(plain) => {
                    // Signed, then encrypted (RFC 8551 §3.6): the signature is on what is inside.
                    let checked = within(&plain, keys, from, date, 0);
                    Opened {
                        message: shown(top.head, &checked.content),
                        encryption: if info.content_type == asn1::AUTH_ENVELOPED_DATA {
                            Encryption::DecryptedAuthenticated
                        } else {
                            Encryption::Decrypted
                        },
                        verification: checked.verification,
                        signer: checked.signer,
                    }
                }
            }
        }
        other => unreadable(UnreadableReason::ContentType {
            content_type: ObjectIdentifier::of(&other),
        }),
    }
}

/// The decrypted content of an encrypted message, read for a signature inside it.
fn within(
    plain: &[u8],
    keys: &Keys<'_>,
    from: Option<&str>,
    date: Option<Timestamp>,
    depth: usize,
) -> Checked {
    let entity = Entity::of(plain);
    let kind = entity.content_type();
    let unsigned = || Checked {
        content: plain.to_vec(),
        verification: Verification::NoSignature,
        signer: None,
    };
    if depth > MAX_DEPTH {
        return unsigned();
    }
    if is_signed(&kind) {
        return detached(entity, keys, Coverage::Whole, from).unwrap_or_else(unsigned);
    }
    if is_pkcs7(&kind) {
        let Some(info) = content_info(entity) else {
            return unsigned();
        };
        if info.content_type == asn1::SIGNED_DATA {
            return signed_data(&info, None, keys, Coverage::Whole, from);
        }
        // Encrypted twice over: opened again, for the same recipient.
        if matches!(
            info.content_type,
            asn1::ENVELOPED_DATA | asn1::AUTH_ENVELOPED_DATA
        ) && let Ok(again) = decrypt(&info, keys, date)
        {
            return within(&again, keys, from, date, depth + 1);
        }
    }
    unsigned()
}

/// A `multipart/signed` entity checked: its first part against the signature in its second.
fn detached(
    entity: Entity<'_>,
    keys: &Keys<'_>,
    coverage: Coverage,
    from: Option<&str>,
) -> Option<Checked> {
    let children = entity.children();
    let (signed, signature) = (children.first()?, children.get(1)?);
    // RFC 8551 §3.1.1: the signature is over the canonical form, CRLF line ends and nothing else
    // changed — trailing whitespace included.
    let data = crlf(signed.raw);
    let Some(info) = content_info(*signature).filter(|i| i.content_type == asn1::SIGNED_DATA)
    else {
        return Some(Checked {
            content: signed.raw.to_vec(),
            verification: Verification::Bad {
                why: BadSignature::Malformed {
                    why: MalformedSignature::NoSignature,
                },
                coverage,
            },
            signer: None,
        });
    };
    let mut checked = signed_data(&info, Some(&data), keys, coverage, from);
    checked.content = signed.raw.to_vec();
    Some(checked)
}

/// The first S/MIME-signed part anywhere below `entity`, checked, as [`Coverage::Part`].
fn nested(
    entity: Entity<'_>,
    keys: &Keys<'_>,
    from: Option<&str>,
    depth: usize,
) -> Option<Checked> {
    if depth > MAX_DEPTH {
        return None;
    }
    entity.children().into_iter().find_map(|child| {
        let kind = child.content_type();
        if is_signed(&kind) {
            detached(child, keys, Coverage::Part, from)
        } else if is_pkcs7(&kind) {
            let info = content_info(child)?;
            (info.content_type == asn1::SIGNED_DATA)
                .then(|| signed_data(&info, None, keys, Coverage::Part, from))
        } else {
            nested(child, keys, from, depth + 1)
        }
    })
}

/// The message to show: the outer header's own fields, less any the content entity carries
/// itself, then the entity.
fn shown(outer_head: &[u8], entity: &[u8]) -> Vec<u8> {
    let inner = Entity::of(entity);
    let inner_fields = fields(inner.head);
    let carried: Vec<&[u8]> = inner_fields
        .iter()
        .copied()
        .filter(|field| !is_content_field(field))
        .map(field_name)
        .collect();
    let mut out = Vec::with_capacity(outer_head.len() + entity.len() + 32);
    for field in fields(outer_head) {
        let name = field_name(field);
        if is_content_field(field) || carried.iter().any(|c| c.eq_ignore_ascii_case(name)) {
            continue;
        }
        out.extend_from_slice(field);
    }
    out.extend_from_slice(b"MIME-Version: 1.0\r\n");
    for field in inner_fields {
        out.extend_from_slice(field);
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(inner.body);
    out
}
