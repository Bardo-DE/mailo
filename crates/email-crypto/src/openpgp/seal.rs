//! Sending: a built message made PGP/MIME — signed (RFC 3156 §5), encrypted (§4), or both in
//! one OpenPGP message (§6.2): [`sign`], [`encrypt`] and [`sign_and_encrypt`].
//!
//! Only the content entity is signed or encrypted — its `Content-*` fields and body — never the
//! message's own header. That is RFC 3156's design, and it is what lets a sender rewrite
//! `Date` as the message leaves (`email_headers::date::replace`) without breaking the signature made when
//! the user pressed Send.
//!
//! An encrypted message's subject would otherwise travel in the clear, so it is carried inside
//! the encrypted part as a protected header, with `...` outside (the header protection of RFC
//! 9788, in its widely read "protected-headers=v1" form). `Date` is deliberately not among the
//! protected fields: the outer one is replaced as the message leaves, and an inner copy would
//! disagree with it.

use super::Unlocking;
use super::autocrypt::Header;
use super::keys::{PublicKey, live, newest, timestamp};
use super::rpgp::pgp_error;
use crate::entity::{Entity, crlf, is_content_field};
use crate::{Error, ErrorKind, Result, Rng, Timestamp};
use email_headers::header::{field_name, fields};
use pgp::composed::{
    ArmorOptions, DetachedSignature, MessageBuilder, SignedPublicKey, SignedPublicSubKey,
    SignedSecretKey, SubpacketConfig,
};
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::{KeyFlags, Subpacket, SubpacketData};
use pgp::types::{KeyDetails, Password, SigningKey};

/// The fields copied into the encrypted part as protected headers unless [`Options`] names
/// others (RFC 9788 header protection, in its widely read `protected-headers="v1"` form).
/// `Bcc` never: those addresses are exactly what the recipients must not learn.
pub const PROTECTED_HEADERS: &[&str] = &[
    "From",
    "To",
    "Cc",
    "Reply-To",
    "Subject",
    "Message-ID",
    "In-Reply-To",
    "References",
];

/// What else shapes a message made by [`sign`], [`encrypt`] or [`sign_and_encrypt`]. Build one
/// with [`Options::default`] and the `with_*` methods.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Options<'a> {
    /// What the MIME boundary opens with, before `-pgp-` and the random part. Cosmetic: it lets
    /// a mail client's own token show in the raw message, and changes nothing else. Empty by
    /// default.
    pub boundary_prefix: &'a str,
    /// The fields of the message that are copied inside the encrypted part, by name. Used by
    /// [`encrypt`] and [`sign_and_encrypt`]. [`PROTECTED_HEADERS`] by default.
    pub protected_headers: &'a [&'a str],
    /// Keys to gossip inside the encrypted part (Autocrypt Level 1 key gossip): the other
    /// recipients' addresses and keys, so a reply-all can be encrypted too. Used by [`encrypt`]
    /// and [`sign_and_encrypt`]. Empty for one recipient, where there is nobody to tell.
    pub gossip: &'a [Header],
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options {
            boundary_prefix: "",
            protected_headers: PROTECTED_HEADERS,
            gossip: &[],
        }
    }
}

impl<'a> Options<'a> {
    /// With `prefix` before the boundary's `-pgp-`.
    #[must_use]
    pub fn with_boundary_prefix(mut self, prefix: &'a str) -> Self {
        self.boundary_prefix = prefix;
        self
    }

    /// With these fields protected instead of [`PROTECTED_HEADERS`].
    #[must_use]
    pub fn with_protected_headers(mut self, names: &'a [&'a str]) -> Self {
        self.protected_headers = names;
        self
    }

    /// With these keys gossiped.
    #[must_use]
    pub fn with_gossip(mut self, gossip: &'a [Header]) -> Self {
        self.gossip = gossip;
        self
    }
}

/// A whole message split for sealing: the fields that stay outside, the content fields, the body.
struct Split<'a> {
    outer: Vec<&'a [u8]>,
    content: Vec<&'a [u8]>,
    body: &'a [u8],
}

fn split(frozen: &[u8]) -> Split<'_> {
    let message = Entity::of(frozen);
    let (outer, content): (Vec<&[u8]>, Vec<&[u8]>) = fields(message.head)
        .into_iter()
        .partition(|field| !is_content_field(field));
    let content = content
        .into_iter()
        .filter(|field| !field_name(field).eq_ignore_ascii_case(b"MIME-Version"))
        .collect();
    Split {
        outer,
        content,
        body: message.body,
    }
}

/// `message` — a whole message as a message builder writes it — as PGP/MIME `multipart/signed`
/// (RFC 3156 section 5), signed by `signer` at `now`.
pub fn sign(
    message: &[u8],
    signer: &Unlocking,
    now: Timestamp,
    options: &Options<'_>,
    rng: &mut impl Rng,
) -> Result<Vec<u8>> {
    let parts = split(message);
    let boundary = boundary(options.boundary_prefix, rng);
    let entity = crlf(
        &[
            parts.content.concat(),
            b"\r\n".to_vec(),
            parts.body.to_vec(),
        ]
        .concat(),
    );
    let signature = detached(&entity, signer, now, rng)?;
    Ok(signed(&parts.outer, &entity, &signature, &boundary))
}

/// `message` as PGP/MIME `multipart/encrypted` (RFC 3156 section 4), encrypted to every key in
/// `recipients` — every recipient *and the sender*, so the sent copy can be read.
///
/// Fails with [`ErrorKind::NoRecipients`] for none, and [`ErrorKind::CannotEncryptTo`] naming a
/// key none of whose parts can be encrypted to at `now`.
pub fn encrypt(
    message: &[u8],
    recipients: &[PublicKey],
    now: Timestamp,
    options: &Options<'_>,
    rng: &mut impl Rng,
) -> Result<Vec<u8>> {
    seal(message, None, recipients, now, options, rng)
}

/// `message` signed by `signer` and encrypted to `recipients`, in one OpenPGP message (RFC 3156
/// section 6.2): the signature is inside the encryption, so it is not visible to anyone who
/// cannot decrypt.
pub fn sign_and_encrypt(
    message: &[u8],
    signer: &Unlocking,
    recipients: &[PublicKey],
    now: Timestamp,
    options: &Options<'_>,
    rng: &mut impl Rng,
) -> Result<Vec<u8>> {
    seal(message, Some(signer), recipients, now, options, rng)
}

fn seal(
    message: &[u8],
    signer: Option<&Unlocking>,
    recipients: &[PublicKey],
    now: Timestamp,
    options: &Options<'_>,
    rng: &mut impl Rng,
) -> Result<Vec<u8>> {
    if recipients.is_empty() {
        return Err(Error::new(ErrorKind::NoRecipients));
    }
    let parts = split(message);
    let boundary = boundary(options.boundary_prefix, rng);
    let inner = protected(
        &parts.outer,
        &parts.content,
        parts.body,
        options.gossip,
        options.protected_headers,
    );
    let armored = encrypt_armored(&inner, recipients, signer, now, rng)?;
    Ok(encrypted(&parts.outer, &armored, &boundary))
}

/// A boundary no content will contain: 128 random bits, hex.
fn boundary(prefix: &str, rng: &mut impl Rng) -> String {
    let mut bytes = [0u8; 16];
    rng.fill_bytes(&mut bytes);
    if prefix.is_empty() {
        format!("pgp-{}", hex::encode(bytes))
    } else {
        format!("{prefix}-pgp-{}", hex::encode(bytes))
    }
}

/// The multipart/signed message: the outer fields, the entity as it was signed, the signature.
fn signed(outer: &[&[u8]], entity: &[u8], signature: &str, boundary: &str) -> Vec<u8> {
    let mut out = outer.concat();
    out.extend_from_slice(
        format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/signed; micalg=pgp-sha256;\r\n \
             protocol=\"application/pgp-signature\"; boundary=\"{boundary}\"\r\n\r\n\
             This is an OpenPGP/MIME signed message (RFC 4880 and 3156)\r\n--{boundary}\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(entity);
    out.extend_from_slice(
        format!(
            "\r\n--{boundary}\r\nContent-Type: application/pgp-signature; name=\"signature.asc\"\r\n\
             Content-Description: OpenPGP digital signature\r\n\
             Content-Disposition: attachment; filename=\"signature.asc\"\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(&crlf(signature.as_bytes()));
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

/// The multipart/encrypted message: the outer fields with the subject hidden, the version
/// part, the OpenPGP message.
fn encrypted(outer: &[&[u8]], armored: &str, boundary: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for field in outer {
        if field_name(field).eq_ignore_ascii_case(b"Subject") {
            out.extend_from_slice(b"Subject: ...\r\n");
        } else {
            out.extend_from_slice(field);
        }
    }
    out.extend_from_slice(
        format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/encrypted;\r\n \
             protocol=\"application/pgp-encrypted\"; boundary=\"{boundary}\"\r\n\r\n\
             This is an OpenPGP/MIME encrypted message (RFC 4880 and 3156)\r\n\
             --{boundary}\r\nContent-Type: application/pgp-encrypted\r\n\
             Content-Description: PGP/MIME version identification\r\n\r\nVersion: 1\r\n\r\n\
             --{boundary}\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\
             Content-Description: OpenPGP encrypted message\r\n\
             Content-Disposition: inline; filename=\"encrypted.asc\"\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend_from_slice(&crlf(armored.as_bytes()));
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

/// The entity that is encrypted: protected copies of the message's own fields, gossip, then
/// the content with `protected-headers="v1"` on its type.
fn protected(
    outer: &[&[u8]],
    content: &[&[u8]],
    body: &[u8],
    gossip: &[Header],
    protected_headers: &[&str],
) -> Vec<u8> {
    let mut inner = Vec::new();
    for field in outer {
        if protected_headers
            .iter()
            .any(|name| field_name(field).eq_ignore_ascii_case(name.as_bytes()))
        {
            inner.extend_from_slice(field);
        }
    }
    for header in gossip {
        inner.extend_from_slice(&header.to_gossip_field());
    }
    let mut typed = false;
    for field in content {
        if field_name(field).eq_ignore_ascii_case(b"Content-Type") {
            let bare = field
                .strip_suffix(b"\r\n")
                .or_else(|| field.strip_suffix(b"\n"))
                .unwrap_or(field);
            inner.extend_from_slice(bare);
            inner.extend_from_slice(b"; protected-headers=\"v1\"\r\n");
            typed = true;
        } else {
            inner.extend_from_slice(field);
        }
    }
    if !typed {
        inner.extend_from_slice(
            b"Content-Type: text/plain; charset=utf-8; protected-headers=\"v1\"\r\n",
        );
    }
    inner.extend_from_slice(b"\r\n");
    inner.extend_from_slice(body);
    crlf(&inner)
}

/// The signature subpackets, with the creation time we were given rather than the clock's.
fn subpackets(key: &dyn SigningKey, now: Timestamp) -> Result<SubpacketConfig> {
    let hashed = vec![
        Subpacket::regular(SubpacketData::IssuerFingerprint(key.fingerprint()))
            .map_err(pgp_error)?,
        Subpacket::regular(SubpacketData::SignatureCreationTime(timestamp(now)))
            .map_err(pgp_error)?,
    ];
    let unhashed = vec![
        Subpacket::regular(SubpacketData::IssuerKeyId(key.legacy_key_id())).map_err(pgp_error)?,
    ];
    Ok(SubpacketConfig::UserDefined { hashed, unhashed })
}

/// A detached signature over `data`, armored.
fn detached(data: &[u8], signer: &Unlocking, now: Timestamp, rng: &mut impl Rng) -> Result<String> {
    unlocked(signer)?;
    let key = signing_key(signer)?;
    let password = Password::from(signer.passphrase().expose());
    let signature = DetachedSignature::sign_binary_data_with_subpackets(
        &mut *rng,
        &Box::new(key),
        &password,
        HashAlgorithm::Sha256,
        data,
        subpackets(key, now)?,
    )
    .map_err(pgp_error)?;
    signature
        .to_armored_string(ArmorOptions::default())
        .map_err(pgp_error)
}

/// `plaintext` as an armored OpenPGP message encrypted to every recipient, signed first when
/// `signer` is given.
///
/// SEIPD version 1 with AES-256: what every version 4 key's owner can read. The newer AEAD
/// packet needs the recipient to have said it reads one, and version 4 keys mostly have not.
fn encrypt_armored(
    plaintext: &[u8],
    recipients: &[PublicKey],
    signer: Option<&Unlocking>,
    now: Timestamp,
    rng: &mut impl Rng,
) -> Result<String> {
    let mut builder = MessageBuilder::from_bytes("", plaintext.to_vec())
        .seipd_v1(&mut *rng, SymmetricKeyAlgorithm::AES256);
    for cert in recipients {
        let targets = encryption_keys(cert, now);
        if targets.is_empty() {
            return Err(Error::new(ErrorKind::CannotEncryptTo {
                fingerprint: cert.fingerprint().to_string(),
            }));
        }
        for target in targets {
            match target {
                Target::Sub(sub) => builder.encrypt_to_key(&mut *rng, sub),
                Target::Primary(primary) => builder.encrypt_to_key(&mut *rng, primary),
            }
            .map_err(pgp_error)?;
        }
    }
    if let Some(signer) = signer {
        unlocked(signer)?;
        let key = signing_key(signer)?;
        builder.sign_with_subpackets(
            key,
            Password::from(signer.passphrase().expose()),
            HashAlgorithm::Sha256,
            subpackets(key, now)?,
        );
        return builder
            .to_armored_string(&mut *rng, ArmorOptions::default())
            .map_err(pgp_error);
    }
    builder
        .to_armored_string(&mut *rng, ArmorOptions::default())
        .map_err(pgp_error)
}

/// The signer's key, refused up front when its passphrase does not open it: rPGP's own error
/// for that says only that something failed.
fn unlocked(signer: &Unlocking) -> Result<()> {
    if signer.key().is_locked() && !signer.key().unlocks_with(signer.passphrase()) {
        return Err(Error::new(ErrorKind::KeyLocked {
            fingerprint: signer.key().fingerprint().to_string(),
        }));
    }
    Ok(())
}

/// The part of a secret key that signs: the primary key when its flags let it (or it carries
/// none and its algorithm can), otherwise the newest subkey flagged for signing.
fn signing_key(signer: &Unlocking) -> Result<&dyn SigningKey> {
    let secret: &SignedSecretKey = &signer.key().inner;
    let primary_flags = secret
        .details
        .users
        .iter()
        .filter_map(|user| newest(&user.signatures))
        .map(|sig| sig.key_flags())
        .next()
        .unwrap_or_default();
    let primary_signs = if primary_flags == KeyFlags::default() {
        secret.primary_key.algorithm().can_sign()
    } else {
        primary_flags.sign()
    };
    if primary_signs {
        return Ok(&secret.primary_key);
    }
    secret
        .secret_subkeys
        .iter()
        .rev()
        .find(|sub| newest(&sub.signatures).is_some_and(|sig| sig.key_flags().sign()))
        .map(|sub| &sub.key as &dyn SigningKey)
        .ok_or_else(|| {
            Error::new(ErrorKind::CannotSign {
                fingerprint: signer.key().fingerprint().to_string(),
            })
        })
}

/// Where to encrypt to in one certificate.
pub(super) enum Target<'a> {
    Sub(&'a SignedPublicSubKey),
    Primary(&'a SignedPublicKey),
}

/// The part of `cert` to encrypt to at `now`: its newest live subkey flagged for encryption,
/// or the primary key when it is flagged for encryption itself and no subkey is. Empty when
/// nothing in it can be encrypted to.
pub(super) fn encryption_keys(cert: &PublicKey, now: Timestamp) -> Vec<Target<'_>> {
    let key = &cert.inner;
    let newest_sub = key
        .public_subkeys
        .iter()
        .filter(|sub| live(sub, now))
        .filter(|sub| {
            newest(&sub.signatures).is_some_and(|sig| {
                let flags = sig.key_flags();
                if flags == KeyFlags::default() {
                    sub.key.algorithm().can_encrypt()
                } else {
                    flags.encrypt_comms() || flags.encrypt_storage()
                }
            })
        })
        .max_by_key(|sub| sub.key.created_at().as_secs());
    if let Some(sub) = newest_sub {
        return vec![Target::Sub(sub)];
    }
    let primary_encrypts = key
        .details
        .users
        .iter()
        .filter_map(|user| newest(&user.signatures))
        .any(|sig| sig.key_flags().encrypt_comms() || sig.key_flags().encrypt_storage());
    if primary_encrypts && key.primary_key.algorithm().can_encrypt() {
        vec![Target::Primary(key)]
    } else {
        Vec::new()
    }
}
