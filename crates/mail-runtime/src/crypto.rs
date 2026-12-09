//! Where mailo's vocabulary meets `email_crypto`'s.
//!
//! `email_crypto` reports facts in plain types named by the standards, and the names a program
//! keeps — a fingerprint, a key id, what a signature covers, an Autocrypt preference — are its
//! types in `mail_domain` too, so nothing here converts those. What is translated is what mailo
//! adds or holds apart: the verdicts, which `mail_domain` keeps as plain exhaustive enums with
//! how far the user trusts a key (where the crypto ones may grow), and the rows the store keeps
//! for a key or a certificate, with where it came from and how far it is trusted.
//!
//! They are functions rather than `From` impls because neither type is this crate's.
//!
//! The crypto enums may grow, so each conversion of one ends in an arm for what it does not know,
//! and that arm is the cautious one: never a good signature, never a readable message.

/// A `email_crypto` value as mailo's: what the store keeps and the reader shows.
pub mod to_domain {
    use email_crypto::{Coverage, openpgp, smime};
    use jiff::Timestamp;
    use mail_domain as domain;

    /// What checking an OpenPGP signature found, with how far the user trusts the signer's key
    /// (`trust`, which only a signature that is good has a use for).
    ///
    /// A verdict this does not know is a bad signature over part of the message.
    pub fn verification(
        verification: openpgp::Verification,
        trust: domain::KeyTrust,
    ) -> domain::Verification {
        match verification {
            openpgp::Verification::NoSignature => domain::Verification::NoSignature,
            openpgp::Verification::Good { signer, coverage } => domain::Verification::Good {
                signer,
                trust,
                coverage,
            },
            openpgp::Verification::Bad { coverage } => domain::Verification::Bad { coverage },
            openpgp::Verification::UnknownKey { issuer, coverage } => {
                domain::Verification::UnknownKey { issuer, coverage }
            }
            _ => domain::Verification::Bad {
                coverage: Coverage::Part,
            },
        }
    }

    /// What opening an OpenPGP message's encryption found. One this does not know is unreadable.
    pub fn encryption(encryption: openpgp::Encryption) -> domain::Encryption {
        match encryption {
            openpgp::Encryption::NotEncrypted => domain::Encryption::NotEncrypted,
            openpgp::Encryption::Decrypted => domain::Encryption::Decrypted,
            openpgp::Encryption::CannotDecrypt { to } => domain::Encryption::CannotDecrypt { to },
            openpgp::Encryption::Locked { key } => domain::Encryption::Locked { key },
            openpgp::Encryption::Unreadable { why } => domain::Encryption::Unreadable {
                why: why.to_string(),
            },
            _ => domain::Encryption::Unreadable {
                why: "an encryption this program does not know".to_owned(),
            },
        }
    }

    /// The row the store keeps for an OpenPGP public key: seen at `now` by way of `source`, for
    /// `extra` addresses beside those in its user ids (the address an Autocrypt header or a Web
    /// Key Directory lookup delivered it for). Unverified, with no secret half held.
    pub fn pgp_key(
        cert: &openpgp::PublicKey,
        source: domain::KeySource,
        now: Timestamp,
        extra: &[&str],
    ) -> domain::PgpKey {
        let mut emails = cert.emails();
        for address in extra {
            let address = address.trim().to_ascii_lowercase();
            if !address.is_empty() && !emails.contains(&address) {
                emails.push(address);
            }
        }
        domain::PgpKey {
            fingerprint: cert.fingerprint(),
            key_ids: cert.key_ids(),
            user_ids: cert.user_ids(),
            emails,
            key: cert.to_bytes(),
            source,
            first_seen: now,
            last_seen: now,
            trust: domain::KeyTrust::Unverified,
            secret: domain::SecretHeld::Absent,
            created: Some(cert.created_at()),
            expires: cert.expires_at(),
        }
    }

    /// Why a certificate is not believed. One this does not know is an untrusted one.
    pub fn cert_problem(problem: smime::CertProblem) -> domain::CertProblem {
        match problem {
            smime::CertProblem::Untrusted => domain::CertProblem::Untrusted,
            smime::CertProblem::Expired { not_after } => domain::CertProblem::Expired { not_after },
            smime::CertProblem::NotYetValid { not_before } => {
                domain::CertProblem::NotYetValid { not_before }
            }
            smime::CertProblem::NotForEmail => domain::CertProblem::NotForEmail,
            smime::CertProblem::NotFrom { from } => domain::CertProblem::NotFrom { from },
            _ => domain::CertProblem::Untrusted,
        }
    }

    /// Why a signature does not hold. One this does not know is a malformed one.
    pub fn bad_signature(why: smime::BadSignature) -> domain::BadSignature {
        match why {
            smime::BadSignature::Altered => domain::BadSignature::Altered,
            smime::BadSignature::Forged => domain::BadSignature::Forged,
            smime::BadSignature::Weak { algorithm } => domain::BadSignature::Weak {
                algorithm: algorithm.to_string(),
            },
            smime::BadSignature::Unsupported { algorithm } => domain::BadSignature::Unsupported {
                algorithm: algorithm.to_string(),
            },
            smime::BadSignature::Malformed { why } => domain::BadSignature::Malformed {
                why: why.to_string(),
            },
            _ => domain::BadSignature::Malformed {
                why: "a failure this program does not know".to_owned(),
            },
        }
    }

    /// What checking an S/MIME signature found. A verdict this does not know is a bad signature
    /// over part of the message.
    pub fn smime_verification(verification: smime::Verification) -> domain::SmimeVerification {
        match verification {
            smime::Verification::NoSignature => domain::SmimeVerification::NoSignature,
            smime::Verification::Good { signer, coverage } => {
                domain::SmimeVerification::Good { signer, coverage }
            }
            smime::Verification::Doubtful {
                signer,
                problems,
                coverage,
            } => domain::SmimeVerification::Doubtful {
                signer,
                problems: problems.into_iter().map(cert_problem).collect(),
                coverage,
            },
            smime::Verification::Bad { why, coverage } => domain::SmimeVerification::Bad {
                why: bad_signature(why),
                coverage,
            },
            smime::Verification::UnknownSigner { coverage } => {
                domain::SmimeVerification::UnknownSigner { coverage }
            }
            _ => domain::SmimeVerification::Bad {
                why: domain::BadSignature::Malformed {
                    why: "a verdict this program does not know".to_owned(),
                },
                coverage: Coverage::Part,
            },
        }
    }

    /// What opening an S/MIME message's encryption found. One this does not know is unreadable.
    pub fn smime_encryption(encryption: smime::Encryption) -> domain::SmimeEncryption {
        match encryption {
            smime::Encryption::NotEncrypted => domain::SmimeEncryption::NotEncrypted,
            smime::Encryption::Decrypted => domain::SmimeEncryption::Decrypted,
            smime::Encryption::DecryptedAuthenticated => {
                domain::SmimeEncryption::DecryptedAuthenticated
            }
            smime::Encryption::CannotDecrypt { to } => domain::SmimeEncryption::CannotDecrypt {
                to: to.iter().map(ToString::to_string).collect(),
            },
            smime::Encryption::Unreadable { why } => domain::SmimeEncryption::Unreadable {
                why: why.to_string(),
            },
            _ => domain::SmimeEncryption::Unreadable {
                why: "an encryption this program does not know".to_owned(),
            },
        }
    }

    /// The row the store keeps for an S/MIME certificate: `chain` is the issuers that came with
    /// it, seen at `now` by way of `source`. Unverified, with no private key held.
    pub fn smime_cert(
        cert: &smime::Certificate,
        chain: &[smime::Certificate],
        source: domain::CertSource,
        now: Timestamp,
    ) -> domain::SmimeCert {
        domain::SmimeCert {
            fingerprint: cert.fingerprint(),
            subject: cert.subject(),
            issuer: cert.issuer(),
            serial: cert.serial(),
            emails: cert.emails(),
            not_before: cert.not_before(),
            not_after: cert.not_after(),
            der: cert.as_der().to_vec(),
            chain: chain
                .iter()
                .map(|issuer| issuer.as_der().to_vec())
                .collect(),
            source,
            first_seen: now,
            last_seen: now,
            trust: domain::KeyTrust::Unverified,
            secret: domain::SecretHeld::Absent,
        }
    }
}
