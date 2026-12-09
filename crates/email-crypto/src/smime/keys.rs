//! Private keys and the identities they make with their certificates.
//!
//! A private key lives in this process only as long as a call needs it: parsed from the PKCS#8
//! the caller holds, used, dropped. The RustCrypto key types wipe themselves on drop, and the
//! encodings handed out are [`Zeroizing`].

use super::asn1;
use super::cert::Certificate;
use super::sign::DigestAlg;
use super::smime_error;
use super::{ObjectIdentifier, UnreadableReason};
use crate::{Error, ErrorKind, Format, Limits, Result};
use der::{Decode, Encode};
use spki::AlgorithmIdentifierOwned;
use zeroize::Zeroizing;

/// A private key of a kind S/MIME here signs with: RSA, or ECDSA on P-256 or P-384.
///
/// Opaque: made by [`PrivateKey::from_pkcs8_der`] or [`PrivateKey::from_pkcs8_pem`], read back
/// out only as PKCS#8 (`Zeroizing`). `Debug` prints the algorithm and nothing secret. The
/// RustCrypto key types inside wipe themselves on drop.
#[derive(Clone)]
pub struct PrivateKey(Repr);

#[derive(Clone)]
enum Repr {
    Rsa(Box<rsa::RsaPrivateKey>),
    P256(p256::SecretKey),
    P384(p384::SecretKey),
}

/// The public-key algorithm of a [`PrivateKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyAlgorithm {
    /// RSA (RFC 8017).
    Rsa,
    /// ECDSA on P-256 (secp256r1).
    EcdsaP256,
    /// ECDSA on P-384 (secp384r1).
    EcdsaP384,
}

impl std::fmt::Display for KeyAlgorithm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            KeyAlgorithm::Rsa => "RSA",
            KeyAlgorithm::EcdsaP256 => "ECDSA P-256",
            KeyAlgorithm::EcdsaP384 => "ECDSA P-384",
        })
    }
}

impl std::fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PrivateKey({}, <redacted>)", self.algorithm())
    }
}

impl PartialEq for PrivateKey {
    /// Compared by public half: two private keys are the same key when their public keys are.
    fn eq(&self, other: &Self) -> bool {
        self.public_spki_der() == other.public_spki_der()
    }
}

impl Eq for PrivateKey {}

impl PrivateKey {
    /// Which algorithm the key is for.
    #[must_use]
    pub fn algorithm(&self) -> KeyAlgorithm {
        match &self.0 {
            Repr::Rsa(_) => KeyAlgorithm::Rsa,
            Repr::P256(_) => KeyAlgorithm::EcdsaP256,
            Repr::P384(_) => KeyAlgorithm::EcdsaP384,
        }
    }

    /// An RSA key made elsewhere in this crate (the test authorities).
    #[cfg(feature = "testing")]
    pub(crate) fn from_rsa(key: rsa::RsaPrivateKey) -> PrivateKey {
        PrivateKey(Repr::Rsa(Box::new(key)))
    }

    /// From PKCS#8 `PrivateKeyInfo`, DER. An RSA key must be within [`Limits::default`]'s
    /// modulus size.
    pub fn from_pkcs8_der(der: &[u8]) -> Result<PrivateKey> {
        use pkcs8::DecodePrivateKey;
        use rsa::traits::PublicKeyParts as _;
        let limits = Limits::default();
        limits.check_input(der.len())?;
        let info = pkcs8::PrivateKeyInfo::from_der(der).map_err(|e| smime_error("a key", e))?;
        let oid = info.algorithm.oid;
        if oid == asn1::RSA_ENCRYPTION {
            let key = rsa::RsaPrivateKey::from_pkcs8_der(der)
                .map_err(|e| smime_error("an RSA key", e))?;
            limits.check_rsa_bits(key.size() * 8)?;
            return Ok(PrivateKey(Repr::Rsa(Box::new(key))));
        }
        if oid == asn1::EC_PUBLIC_KEY {
            let curve = info
                .algorithm
                .parameters_oid()
                .map_err(|e| smime_error("an EC key", e))?;
            if curve == asn1::SECP256R1 {
                return p256::SecretKey::from_pkcs8_der(der)
                    .map(|k| PrivateKey(Repr::P256(k)))
                    .map_err(|e| smime_error("a P-256 key", e));
            }
            if curve == asn1::SECP384R1 {
                return p384::SecretKey::from_pkcs8_der(der)
                    .map(|k| PrivateKey(Repr::P384(k)))
                    .map_err(|e| smime_error("a P-384 key", e));
            }
            return Err(Error::unsupported(
                Format::Smime,
                format!("keys on the curve {curve} are not supported"),
            ));
        }
        Err(Error::unsupported(
            Format::Smime,
            format!("{} keys are not supported", asn1::name(&oid)),
        ))
    }

    /// From a PKCS#8 PEM block (`BEGIN PRIVATE KEY`), as a key store holds it.
    pub fn from_pkcs8_pem(pem: &str) -> Result<PrivateKey> {
        let (label, der) =
            der::pem::decode_vec(pem.as_bytes()).map_err(|e| smime_error("a PEM key", e))?;
        let der = Zeroizing::new(der);
        if label != "PRIVATE KEY" {
            return Err(Error::smime(format!(
                "a PEM block labelled {label:?} is not a PKCS#8 private key"
            )));
        }
        PrivateKey::from_pkcs8_der(&der)
    }

    /// PKCS#8 `PrivateKeyInfo`, DER.
    pub fn to_pkcs8_der(&self) -> Result<Zeroizing<Vec<u8>>> {
        use pkcs8::EncodePrivateKey;
        let document = match &self.0 {
            Repr::Rsa(key) => key.to_pkcs8_der(),
            Repr::P256(key) => key.to_pkcs8_der(),
            Repr::P384(key) => key.to_pkcs8_der(),
        }
        .map_err(|e| smime_error("a key", e))?;
        Ok(Zeroizing::new(document.as_bytes().to_vec()))
    }

    /// A PKCS#8 PEM block, as a key store keeps it.
    pub fn to_pkcs8_pem(&self) -> Result<Zeroizing<String>> {
        let der = self.to_pkcs8_der()?;
        der::pem::encode_string("PRIVATE KEY", der::pem::LineEnding::LF, &der)
            .map(Zeroizing::new)
            .map_err(|e| smime_error("a key", e))
    }

    /// The public half as a subject public key info, DER: what matches it to its certificate.
    pub(crate) fn public_spki_der(&self) -> Vec<u8> {
        use spki::EncodePublicKey;
        match &self.0 {
            Repr::Rsa(key) => key.to_public_key().to_public_key_der(),
            Repr::P256(key) => key.public_key().to_public_key_der(),
            Repr::P384(key) => key.public_key().to_public_key_der(),
        }
        .map(|doc| doc.as_bytes().to_vec())
        .unwrap_or_default()
    }

    /// The digest this key signs mail with: SHA-384 for P-384, whose strength SHA-256 would
    /// cap, and SHA-256 for the rest.
    pub(crate) fn digest(&self) -> DigestAlg {
        match &self.0 {
            Repr::P384(_) => DigestAlg::Sha384,
            Repr::Rsa(_) | Repr::P256(_) => DigestAlg::Sha256,
        }
    }

    /// A signature over `hash` (made with [`PrivateKey::digest`]), and the algorithm identifier
    /// a SignerInfo names it by.
    pub(crate) fn sign(&self, hash: &[u8]) -> Result<(Vec<u8>, AlgorithmIdentifierOwned)> {
        use signature::hazmat::PrehashSigner;
        let failed = |e: &dyn std::fmt::Display| smime_error("signing", e);
        match &self.0 {
            Repr::Rsa(key) => {
                let signature = key
                    .sign(rsa::Pkcs1v15Sign::new::<sha2::Sha256>(), hash)
                    .map_err(|e| failed(&e))?;
                // RFC 3370 §3.2: rsaEncryption, with NULL parameters, is what every reader knows.
                Ok((
                    signature,
                    AlgorithmIdentifierOwned {
                        oid: asn1::RSA_ENCRYPTION,
                        parameters: Some(der::Any::null()),
                    },
                ))
            }
            Repr::P256(key) => {
                let signer = p256::ecdsa::SigningKey::from(key);
                let signature: p256::ecdsa::Signature =
                    signer.sign_prehash(hash).map_err(|e| failed(&e))?;
                Ok((
                    signature.to_der().as_bytes().to_vec(),
                    AlgorithmIdentifierOwned {
                        oid: asn1::ECDSA_WITH_SHA256,
                        parameters: None,
                    },
                ))
            }
            Repr::P384(key) => {
                let signer = p384::ecdsa::SigningKey::from(key);
                let signature: p384::ecdsa::Signature =
                    signer.sign_prehash(hash).map_err(|e| failed(&e))?;
                Ok((
                    signature.to_der().as_bytes().to_vec(),
                    AlgorithmIdentifierOwned {
                        oid: asn1::ECDSA_WITH_SHA384,
                        parameters: None,
                    },
                ))
            }
        }
    }

    /// The content-encryption key a key-transport recipient info carries, decrypted.
    ///
    /// RSA only: PKCS#1 v1.5 (RFC 8017 §7.2) or RSAES-OAEP (RFC 8017 §7.1, RFC 4055). The `rsa`
    /// crate's PKCS#1 v1.5 decryption is not constant-time (RUSTSEC-2023-0071, the Marvin
    /// attack); that matters to a server answering strangers' ciphertexts, and here the only
    /// ciphertexts decrypted are the user's own mail, opened on the user's own machine, with no
    /// answer sent anywhere.
    pub(crate) fn unwrap_key(
        &self,
        algorithm: &AlgorithmIdentifierOwned,
        wrapped: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, UnreadableReason> {
        let Repr::Rsa(key) = &self.0 else {
            return Err(UnreadableReason::NotKeyTransport);
        };
        let clear = if algorithm.oid == asn1::RSA_ENCRYPTION {
            key.decrypt(rsa::Pkcs1v15Encrypt, wrapped)
        } else if algorithm.oid == asn1::RSAES_OAEP {
            let params = match &algorithm.parameters {
                Some(any) => any
                    .to_der()
                    .ok()
                    .and_then(|der| asn1::OaepParams::from_der(&der).ok())
                    .ok_or(UnreadableReason::OaepParameters)?,
                None => asn1::OaepParams {
                    hash: None,
                    mask_gen: None,
                    label: None,
                },
            };
            key.decrypt(oaep(&params)?, wrapped)
        } else {
            return Err(UnreadableReason::KeyTransport {
                algorithm: ObjectIdentifier::of(&algorithm.oid),
            });
        };
        clear
            .map(Zeroizing::new)
            .map_err(|_| UnreadableReason::KeyUnwrap)
    }
}

/// The OAEP padding `params` names. The label is always empty in S/MIME (RFC 4055 §4.1).
fn oaep(params: &asn1::OaepParams) -> Result<rsa::Oaep, UnreadableReason> {
    let digest = |id: &AlgorithmIdentifierOwned| {
        DigestAlg::of(&id.oid).map_err(|algorithm| UnreadableReason::OaepDigest { algorithm })
    };
    let hash = params.hash.as_ref().map_or(Ok(DigestAlg::Sha1), digest)?;
    let mgf = match &params.mask_gen {
        None => DigestAlg::Sha1,
        Some(mgf) if mgf.oid == asn1::MGF1 => mgf
            .parameters
            .as_ref()
            .and_then(|p| p.decode_as::<AlgorithmIdentifierOwned>().ok())
            .map_or(Ok(DigestAlg::Sha1), |h| digest(&h))?,
        Some(other) => {
            return Err(UnreadableReason::OaepMaskGeneration {
                algorithm: ObjectIdentifier::of(&other.oid),
            });
        }
    };
    use sha2::{Sha256, Sha384, Sha512};
    Ok(match (hash, mgf) {
        (DigestAlg::Sha1, DigestAlg::Sha1) => rsa::Oaep::new::<sha1::Sha1>(),
        (DigestAlg::Sha256, DigestAlg::Sha256) => rsa::Oaep::new::<Sha256>(),
        (DigestAlg::Sha384, DigestAlg::Sha384) => rsa::Oaep::new::<Sha384>(),
        (DigestAlg::Sha512, DigestAlg::Sha512) => rsa::Oaep::new::<Sha512>(),
        (DigestAlg::Sha256, DigestAlg::Sha1) => {
            rsa::Oaep::new_with_mgf_hash::<Sha256, sha1::Sha1>()
        }
        _ => return Err(UnreadableReason::OaepCombination),
    })
}

/// An S/MIME identity: a private key, its certificate, and the issuers that came with it — what
/// a PKCS#12 file holds (RFC 7292), and what signing and decrypting need.
///
/// The key is checked to be the certificate's when the identity is made, and the fields are
/// private so that stays true. `Debug` prints the certificate and a redacted key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    key: PrivateKey,
    cert: Certificate,
    chain: Vec<Certificate>,
}

impl Identity {
    /// An identity from its parts. Refused with [`ErrorKind::KeyCertMismatch`] when the key is
    /// not the certificate's. `chain` is the issuers' certificates, nearest first.
    pub fn new(key: PrivateKey, cert: Certificate, chain: Vec<Certificate>) -> Result<Identity> {
        if key.public_spki_der() != cert.spki_der() {
            return Err(Error::new(ErrorKind::KeyCertMismatch));
        }
        Ok(Identity { key, cert, chain })
    }

    /// The private key.
    #[must_use]
    pub fn key(&self) -> &PrivateKey {
        &self.key
    }

    /// The certificate the key belongs to.
    #[must_use]
    pub fn cert(&self) -> &Certificate {
        &self.cert
    }

    /// The issuers' certificates, nearest first. Sent with every signature so the recipient can
    /// build the chain.
    #[must_use]
    pub fn chain(&self) -> &[Certificate] {
        &self.chain
    }
}
