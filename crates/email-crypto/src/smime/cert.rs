//! X.509 certificates as S/MIME uses them: whose they are, when, and for what.

use super::asn1;
use super::smime_error;
use crate::{Error, Limits, Result};
use der::{Decode, Encode};
use jiff::Timestamp;
use rsa::traits::PublicKeyParts as _;
use sha2::{Digest, Sha256};
use std::str::FromStr;
use x509_cert::Certificate as X509;
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::ext::pkix::{BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAltName};

/// A certificate's SHA-256 fingerprint: the hash of its DER encoding. Printed as upper-case hex,
/// as certificate viewers print one, and read back from hex by [`FromStr`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// The fingerprint's 32 bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl From<[u8; 32]> for Fingerprint {
    fn from(bytes: [u8; 32]) -> Fingerprint {
        Fingerprint(bytes)
    }
}

impl AsRef<[u8]> for Fingerprint {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl FromStr for Fingerprint {
    type Err = Error;

    /// From 64 hex digits, in either case.
    fn from_str(text: &str) -> Result<Fingerprint> {
        let bytes = hex::decode(text).map_err(|e| Error::smime(e.to_string()))?;
        <[u8; 32]>::try_from(bytes.as_slice())
            .map(Fingerprint)
            .map_err(|_| Error::smime("a certificate fingerprint is 32 bytes"))
    }
}

impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&hex::encode_upper(self.0))
    }
}

impl std::fmt::UpperHex for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&hex::encode_upper(self.0))
    }
}

impl std::fmt::LowerHex for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

/// One X.509 certificate (RFC 5280), parsed, with the exact bytes it was read from — which is
/// what its fingerprint and every signature over it are computed on.
///
/// Equal when the same bytes; hashed by them.
#[derive(Clone, PartialEq, Eq)]
pub struct Certificate {
    pub(crate) inner: X509,
    der: Vec<u8>,
}

impl std::hash::Hash for Certificate {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.der.hash(state);
    }
}

impl std::fmt::Debug for Certificate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Certificate")
            .field("subject", &self.subject())
            .field("fingerprint", &self.fingerprint().to_string())
            .finish()
    }
}

/// Every certificate in `bytes`: one DER certificate, or any number of PEM blocks.
///
/// At most [`Limits::default`]'s input size and certificate count; see [`read_certs_with`].
pub fn read_certs(bytes: &[u8]) -> Result<Vec<Certificate>> {
    read_certs_with(bytes, &Limits::default())
}

/// As [`read_certs`], within `limits`: [`Limits::max_input`] bytes, [`Limits::max_items`]
/// certificates, [`Limits::rsa_bits`] for an RSA key.
pub fn read_certs_with(bytes: &[u8], limits: &Limits) -> Result<Vec<Certificate>> {
    limits.check_input(bytes.len())?;
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let text = String::from_utf8_lossy(bytes);
    if text.contains(BEGIN) {
        let mut out = Vec::new();
        let mut rest = text.as_ref();
        while let Some(start) = rest.find(BEGIN) {
            limits.check_items(out.len() + 1)?;
            let from_start = rest.get(start..).unwrap_or_default();
            let Some(end) = from_start.find(END) else {
                return Err(Error::smime("a PEM certificate is cut short"));
            };
            let block_end = end + END.len();
            let block = from_start.get(..block_end).unwrap_or_default();
            let (_, der) = der::pem::decode_vec(block.as_bytes())
                .map_err(|e| smime_error("a PEM certificate", e))?;
            out.push(Certificate::from_der_with(&der, limits)?);
            rest = from_start.get(block_end..).unwrap_or_default();
        }
        return Ok(out);
    }
    Ok(vec![Certificate::from_der_with(bytes, limits)?])
}

impl Certificate {
    /// A certificate from its DER encoding.
    pub fn from_der(der: &[u8]) -> Result<Certificate> {
        Certificate::from_der_with(der, &Limits::default())
    }

    pub(crate) fn from_der_with(der: &[u8], limits: &Limits) -> Result<Certificate> {
        limits.check_input(der.len())?;
        let inner = X509::from_der(der).map_err(|e| smime_error("a certificate", e))?;
        // Kept as re-encoded, which for a DER certificate is the bytes given.
        let der = inner
            .to_der()
            .map_err(|e| smime_error("a certificate", e))?;
        let certificate = Certificate { inner, der };
        if let Some(key) = certificate.rsa_public() {
            limits.check_rsa_bits(key.size() * 8)?;
        }
        Ok(certificate)
    }

    pub(crate) fn from_parsed(inner: X509) -> Option<Certificate> {
        let der = inner.to_der().ok()?;
        Some(Certificate { inner, der })
    }

    /// The certificate, DER.
    #[must_use]
    pub fn as_der(&self) -> &[u8] {
        &self.der
    }

    /// The certificate as a PEM block.
    #[must_use]
    pub fn to_pem(&self) -> String {
        der::pem::encode_string("CERTIFICATE", der::pem::LineEnding::LF, &self.der)
            .unwrap_or_default()
    }

    /// SHA-256 over the DER encoding.
    #[must_use]
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint(Sha256::digest(&self.der).into())
    }

    /// The subject's distinguished name, RFC 4514.
    #[must_use]
    pub fn subject(&self) -> String {
        self.inner.tbs_certificate.subject.to_string()
    }

    /// The issuer's distinguished name, RFC 4514.
    #[must_use]
    pub fn issuer(&self) -> String {
        self.inner.tbs_certificate.issuer.to_string()
    }

    /// The serial number, upper-case hex.
    #[must_use]
    pub fn serial(&self) -> String {
        hex::encode_upper(self.inner.tbs_certificate.serial_number.as_bytes())
    }

    #[must_use]
    /// The start of its validity.
    pub fn not_before(&self) -> Timestamp {
        instant(self.inner.tbs_certificate.validity.not_before)
    }

    #[must_use]
    /// The end of its validity.
    pub fn not_after(&self) -> Timestamp {
        instant(self.inner.tbs_certificate.validity.not_after)
    }

    /// The addresses it is for, lower-cased: the subject alternative name's `rfc822Name`s, and
    /// only when there are none, the subject's `emailAddress` attributes (RFC 8550 §3).
    #[must_use]
    pub fn emails(&self) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        if let Ok(Some((_, san))) = self.inner.tbs_certificate.get::<SubjectAltName>() {
            for name in &san.0 {
                if let GeneralName::Rfc822Name(email) = name {
                    found.push(email.as_str().to_owned());
                }
            }
        }
        if found.is_empty() {
            for rdn in self.inner.tbs_certificate.subject.0.iter() {
                for attribute in rdn.0.iter() {
                    if attribute.oid == asn1::EMAIL_ADDRESS
                        && let Ok(text) = attribute.value.decode_as::<der::asn1::Ia5String>()
                    {
                        found.push(text.as_str().to_owned());
                    }
                }
            }
        }
        let mut out: Vec<String> = Vec::new();
        for email in found {
            let email = email.trim().to_ascii_lowercase();
            if !email.is_empty() && !out.contains(&email) {
                out.push(email);
            }
        }
        out
    }

    /// Whether it names `address`, compared whole and without regard to case.
    #[must_use]
    pub fn is_for(&self, address: &str) -> bool {
        let address = address.trim();
        self.emails()
            .iter()
            .any(|e| e.eq_ignore_ascii_case(address))
    }

    /// Whether it is a certification authority's: basic constraints say so.
    pub(crate) fn is_ca(&self) -> bool {
        matches!(
            self.inner.tbs_certificate.get::<BasicConstraints>(),
            Ok(Some((_, BasicConstraints { ca: true, .. })))
        )
    }

    /// Whether its key may sign certificates: a CA whose key usage, if it states one, includes
    /// `keyCertSign`.
    pub(crate) fn may_issue(&self) -> bool {
        self.is_ca()
            && match self.inner.tbs_certificate.get::<KeyUsage>() {
                Ok(Some((_, usage))) => usage.key_cert_sign(),
                Ok(None) => true,
                Err(_) => false,
            }
    }

    /// Whether, trusted as an anchor, it may vouch for others: unless it says it is not a CA.
    /// Old root certificates carry no extensions at all, and the system trusts them to issue;
    /// a correspondent's own certificate that the user trusts says `ca: false`, and vouches only
    /// for itself.
    pub(crate) fn may_issue_as_anchor(&self) -> bool {
        match self.inner.tbs_certificate.get::<BasicConstraints>() {
            Ok(None) => true,
            Ok(Some((_, constraints))) => constraints.ca,
            Err(_) => false,
        }
    }

    /// Whether it may sign mail (RFC 8550 §4.4.2, §4.4.4): a key usage, if stated, with
    /// `digitalSignature` or `nonRepudiation`, and an extended key usage, if stated, with
    /// `emailProtection` or `anyExtendedKeyUsage`.
    pub(crate) fn may_sign_mail(&self) -> bool {
        let usage = match self.inner.tbs_certificate.get::<KeyUsage>() {
            Ok(Some((_, usage))) => usage.digital_signature() || usage.non_repudiation(),
            Ok(None) => true,
            Err(_) => false,
        };
        usage && self.email_purpose()
    }

    /// Whether mail may be encrypted to it: an RSA key (the only kind this client encrypts to),
    /// a key usage, if stated, with `keyEncipherment`, and the mail purpose.
    #[must_use]
    pub fn can_encrypt(&self) -> bool {
        let usage = match self.inner.tbs_certificate.get::<KeyUsage>() {
            Ok(Some((_, usage))) => usage.key_encipherment(),
            Ok(None) => true,
            Err(_) => false,
        };
        usage && self.email_purpose() && self.rsa_public().is_some()
    }

    fn email_purpose(&self) -> bool {
        match self.inner.tbs_certificate.get::<ExtendedKeyUsage>() {
            Ok(Some((_, eku))) => eku
                .0
                .iter()
                .any(|p| *p == asn1::EMAIL_PROTECTION || *p == asn1::ANY_EXTENDED_KEY_USAGE),
            Ok(None) => true,
            Err(_) => false,
        }
    }

    /// Its RSA public key, when it has one.
    pub(crate) fn rsa_public(&self) -> Option<rsa::RsaPublicKey> {
        use rsa::pkcs8::DecodePublicKey;
        let spki = &self.inner.tbs_certificate.subject_public_key_info;
        if spki.algorithm.oid != asn1::RSA_ENCRYPTION {
            return None;
        }
        rsa::RsaPublicKey::from_public_key_der(&spki.to_der().ok()?).ok()
    }

    /// Its subject public key info, DER: what a private key is matched to it by.
    pub(crate) fn spki_der(&self) -> Vec<u8> {
        self.inner
            .tbs_certificate
            .subject_public_key_info
            .to_der()
            .unwrap_or_default()
    }

    /// Its subject key identifier, when it states one.
    pub(crate) fn subject_key_id(&self) -> Option<Vec<u8>> {
        self.inner
            .tbs_certificate
            .get::<x509_cert::ext::pkix::SubjectKeyIdentifier>()
            .ok()
            .flatten()
            .map(|(_, id)| id.0.as_bytes().to_vec())
    }
}

fn instant(time: x509_cert::time::Time) -> Timestamp {
    let since = time.to_unix_duration();
    Timestamp::new(
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX),
        i32::try_from(since.subsec_nanos()).unwrap_or(0),
    )
    .unwrap_or(Timestamp::MAX)
}
