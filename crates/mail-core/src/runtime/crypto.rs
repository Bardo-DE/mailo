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
//!
//! `email_crypto` keeps time as a [`SystemTime`] and mailo as a [`Timestamp`]; [`instant`] and
//! [`timestamp`] are the two ways across.

use jiff::Timestamp;
use std::time::SystemTime;

/// `at` as the instant `email_crypto` is asked at.
pub(crate) fn instant(at: Timestamp) -> SystemTime {
    SystemTime::from(at)
}

/// `at`, as an instant of mailo's own. One too far from 1970 for a [`Timestamp`] is its
/// nearest end.
pub(crate) fn timestamp(at: SystemTime) -> Timestamp {
    Timestamp::try_from(at).unwrap_or_else(|_| {
        if at < SystemTime::UNIX_EPOCH {
            Timestamp::MIN
        } else {
            Timestamp::MAX
        }
    })
}

/// A `email_crypto` value as mailo's: what the store keeps and the reader shows.
pub mod to_domain {
    use super::timestamp;
    use email_crypto::{Coverage, openpgp, smime};
    use jiff::Timestamp;
    use mail_domain as domain;

    /// What checking an OpenPGP signature found, with how far the user trusts the signer's key
    /// (`trust`, which only a signature that is good has a use for).
    ///
    /// A good signature by a key that is revoked now is [`Revoked`](domain::Verification::Revoked),
    /// and one whose revocation by its designated revoker could not be checked is
    /// [`RevocationUnverified`](domain::Verification::RevocationUnverified): neither is shown as
    /// good. One by a key that has merely expired since stays good, but the user's trust in that
    /// key is not counted: it is unverified. One that matches its bytes and is still not accepted
    /// is [`Invalid`](domain::Verification::Invalid), with why.
    ///
    /// A verdict or a problem this does not know is a bad signature over part of the message.
    pub fn verification(
        verification: openpgp::Verification,
        trust: domain::KeyTrust,
    ) -> domain::Verification {
        let unknown = domain::Verification::Bad {
            coverage: Coverage::Part,
        };
        match verification {
            openpgp::Verification::NoSignature => domain::Verification::NoSignature,
            openpgp::Verification::Good {
                signer,
                coverage,
                key_now,
            } if key_now.revoked => domain::Verification::Revoked { signer, coverage },
            openpgp::Verification::Good {
                signer,
                coverage,
                key_now,
            } if key_now.revocation_unverified => {
                domain::Verification::RevocationUnverified { signer, coverage }
            }
            openpgp::Verification::Good {
                signer,
                coverage,
                key_now,
            } => domain::Verification::Good {
                signer,
                trust: if key_now.is_current() {
                    trust
                } else {
                    domain::KeyTrust::Unverified
                },
                coverage,
            },
            openpgp::Verification::Invalid {
                signer,
                problem,
                coverage,
            } => signature_problem(problem).map_or(unknown, |problem| {
                domain::Verification::Invalid {
                    signer,
                    problem,
                    coverage,
                }
            }),
            openpgp::Verification::Bad { coverage } => domain::Verification::Bad { coverage },
            openpgp::Verification::UnknownKey { issuer, coverage } => {
                domain::Verification::UnknownKey { issuer, coverage }
            }
            _ => unknown,
        }
    }

    /// Why a signature that matches its bytes is not accepted. `None` for a problem this does
    /// not know.
    fn signature_problem(problem: openpgp::SignatureProblem) -> Option<domain::SignatureProblem> {
        use domain::SignatureProblem as Problem;
        Some(match problem {
            openpgp::SignatureProblem::WrongType => Problem::WrongType,
            openpgp::SignatureProblem::NoCreationTime => Problem::NoCreationTime,
            openpgp::SignatureProblem::MadeInTheFuture => Problem::MadeInTheFuture,
            openpgp::SignatureProblem::Expired => Problem::Expired,
            openpgp::SignatureProblem::KeyCannotSign => Problem::KeyCannotSign,
            openpgp::SignatureProblem::KeyNotYetValid => Problem::KeyNotYetValid,
            openpgp::SignatureProblem::KeyExpired => Problem::KeyExpired,
            openpgp::SignatureProblem::KeyRevoked => Problem::KeyRevoked,
            openpgp::SignatureProblem::WeakHash => Problem::WeakHash,
            _ => return None,
        })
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
    ///
    /// # Errors
    ///
    /// The key could not be written out to the bytes the store keeps.
    pub fn pgp_key(
        cert: &openpgp::PublicKey,
        source: domain::KeySource,
        now: Timestamp,
        extra: &[&str],
    ) -> email_crypto::Result<domain::PgpKey> {
        let mut emails = cert.emails();
        for address in extra {
            let address = address.trim().to_ascii_lowercase();
            if !address.is_empty() && !emails.contains(&address) {
                emails.push(address);
            }
        }
        Ok(domain::PgpKey {
            fingerprint: cert.fingerprint(),
            key_ids: cert.key_ids(),
            user_ids: cert.user_ids(),
            emails,
            key: cert.to_bytes()?,
            source,
            first_seen: now,
            last_seen: now,
            trust: domain::KeyTrust::Unverified,
            secret: domain::SecretHeld::Absent,
            created: Some(timestamp(cert.created_at())),
            expires: cert.expires_at().map(timestamp),
        })
    }

    /// Why a certificate is not believed. A critical extension nothing here processes, and one
    /// this does not know, are an untrusted one: it is not believed either way.
    pub fn cert_problem(problem: smime::CertificateProblem) -> domain::CertProblem {
        match problem {
            smime::CertificateProblem::Untrusted => domain::CertProblem::Untrusted,
            smime::CertificateProblem::Expired { not_after } => domain::CertProblem::Expired {
                not_after: timestamp(not_after),
            },
            smime::CertificateProblem::NotYetValid { not_before } => {
                domain::CertProblem::NotYetValid {
                    not_before: timestamp(not_before),
                }
            }
            smime::CertificateProblem::NotForEmail => domain::CertProblem::NotForEmail,
            smime::CertificateProblem::NotFrom { from } => domain::CertProblem::NotFrom { from },
            smime::CertificateProblem::CriticalExtension { extension } => {
                domain::CertProblem::CriticalExtension {
                    extension: extension.as_dotted().to_owned(),
                }
            }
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
            smime::Verification::Good {
                signer, coverage, ..
            } => domain::SmimeVerification::Good { signer, coverage },
            smime::Verification::InvalidCertificate {
                signer,
                problems,
                coverage,
                ..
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
            not_before: timestamp(cert.not_before()),
            not_after: timestamp(cert.not_after()),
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

#[cfg(test)]
mod tests {
    use super::to_domain;
    use email_crypto::openpgp::Fingerprint;
    use email_crypto::{Coverage, openpgp};
    use mail_domain as domain;

    const SIGNER: Fingerprint = Fingerprint::V4([0xAB; 20]);

    fn good(key_now: openpgp::KeyStatus) -> openpgp::Verification {
        openpgp::Verification::Good {
            signer: SIGNER,
            coverage: Coverage::Whole,
            key_now,
        }
    }

    fn status(set: impl FnOnce(&mut openpgp::KeyStatus)) -> openpgp::KeyStatus {
        let mut status = openpgp::KeyStatus::default();
        set(&mut status);
        status
    }

    #[test]
    fn each_verdict_keeps_what_it_is() {
        let verified = domain::KeyTrust::Verified;
        let cases = [
            (
                "good, key current: the user's trust counts",
                good(openpgp::KeyStatus::default()),
                domain::Verification::Good {
                    signer: SIGNER,
                    trust: verified,
                    coverage: Coverage::Whole,
                },
            ),
            (
                "good, key expired since: good, trust not counted",
                good(status(|s| s.expired = true)),
                domain::Verification::Good {
                    signer: SIGNER,
                    trust: domain::KeyTrust::Unverified,
                    coverage: Coverage::Whole,
                },
            ),
            (
                "good, key revoked since",
                good(status(|s| s.revoked = true)),
                domain::Verification::Revoked {
                    signer: SIGNER,
                    coverage: Coverage::Whole,
                },
            ),
            (
                "good, a designated revoker's revocation not checked",
                good(status(|s| s.revocation_unverified = true)),
                domain::Verification::RevocationUnverified {
                    signer: SIGNER,
                    coverage: Coverage::Whole,
                },
            ),
            (
                "revoked and unchecked: revoked is the stronger fact",
                good(status(|s| {
                    s.revoked = true;
                    s.revocation_unverified = true;
                })),
                domain::Verification::Revoked {
                    signer: SIGNER,
                    coverage: Coverage::Whole,
                },
            ),
            (
                "invalid keeps its signer and why",
                openpgp::Verification::Invalid {
                    signer: SIGNER,
                    problem: openpgp::SignatureProblem::WeakHash,
                    coverage: Coverage::Part,
                },
                domain::Verification::Invalid {
                    signer: SIGNER,
                    problem: domain::SignatureProblem::WeakHash,
                    coverage: Coverage::Part,
                },
            ),
            (
                "bad stays bad",
                openpgp::Verification::Bad {
                    coverage: Coverage::Whole,
                },
                domain::Verification::Bad {
                    coverage: Coverage::Whole,
                },
            ),
        ];
        for (case, given, want) in cases {
            assert_eq!(to_domain::verification(given, verified), want, "{case}");
        }
    }
}
