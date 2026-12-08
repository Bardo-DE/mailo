//! Where mailo's vocabulary meets `mail_crypto`'s.
//!
//! `mail_crypto` reports facts in plain types named by the standards: a fingerprint, what a
//! signature covers, what checking it found. `mail_domain` keeps mailo's own: the same facts as
//! the store holds them and the windows show them, with what mailo adds (how far a key is trusted,
//! where it came from). Every conversion between the two is here, and nowhere else.
//!
//! They are functions rather than `From` impls because neither type is this crate's, and a
//! `mail_domain` that depended on `mail_crypto` would close a cycle (`mail_crypto` reads messages
//! with `mail_mime`, which is built over `mail_domain`).
//!
//! The crypto enums may grow, so each conversion of one ends in an arm for what it does not know,
//! and that arm is the cautious one: never a good signature, never a readable message.

/// A `mail_crypto` value as mailo's: what the store keeps and the reader shows.
pub mod to_domain {
    use jiff::Timestamp;
    use mail_crypto::{openpgp, smime};
    use mail_domain as domain;

    /// What a signature covers.
    pub fn coverage(coverage: mail_crypto::Coverage) -> domain::Coverage {
        match coverage {
            mail_crypto::Coverage::Whole => domain::Coverage::Whole,
            mail_crypto::Coverage::Part => domain::Coverage::Part,
        }
    }

    /// An OpenPGP key's fingerprint.
    pub fn fingerprint(fingerprint: openpgp::Fingerprint) -> domain::Fingerprint {
        // A fingerprint is 20 or 32 bytes by construction; the zero one is for a length that
        // `mail_crypto` does not make.
        domain::Fingerprint::from_bytes(fingerprint.as_bytes())
            .unwrap_or(domain::Fingerprint::V4([0; 20]))
    }

    /// An OpenPGP key id.
    pub fn key_id(id: openpgp::KeyId) -> domain::KeyId {
        domain::KeyId(id.0)
    }

    /// What an Autocrypt header's `prefer-encrypt` says.
    pub fn prefer_encrypt(preference: openpgp::PreferEncrypt) -> domain::PreferEncrypt {
        match preference {
            openpgp::PreferEncrypt::Mutual => domain::PreferEncrypt::Mutual,
            _ => domain::PreferEncrypt::NoPreference,
        }
    }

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
            openpgp::Verification::Good {
                signer,
                coverage: c,
            } => domain::Verification::Good {
                signer: fingerprint(signer),
                trust,
                coverage: coverage(c),
            },
            openpgp::Verification::Bad { coverage: c } => domain::Verification::Bad {
                coverage: coverage(c),
            },
            openpgp::Verification::UnknownKey {
                issuer,
                coverage: c,
            } => domain::Verification::UnknownKey {
                issuer: key_id(issuer),
                coverage: coverage(c),
            },
            _ => domain::Verification::Bad {
                coverage: domain::Coverage::Part,
            },
        }
    }

    /// What opening an OpenPGP message's encryption found. One this does not know is unreadable.
    pub fn encryption(encryption: openpgp::Encryption) -> domain::Encryption {
        match encryption {
            openpgp::Encryption::NotEncrypted => domain::Encryption::NotEncrypted,
            openpgp::Encryption::Decrypted => domain::Encryption::Decrypted,
            openpgp::Encryption::CannotDecrypt { to } => domain::Encryption::CannotDecrypt {
                to: to.into_iter().map(key_id).collect(),
            },
            openpgp::Encryption::Locked { key } => domain::Encryption::Locked {
                key: fingerprint(key),
            },
            openpgp::Encryption::Unreadable { why } => domain::Encryption::Unreadable { why },
            _ => domain::Encryption::Unreadable {
                why: "an encryption this program does not know".to_owned(),
            },
        }
    }

    /// The row the store keeps for an OpenPGP public key: seen at `now` by way of `source`, for
    /// `extra` addresses beside those in its user ids (the address an Autocrypt header or a Web
    /// Key Directory lookup delivered it for). Unverified, with no secret half held.
    pub fn pgp_key(
        cert: &openpgp::Cert,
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
            fingerprint: fingerprint(cert.fingerprint()),
            key_ids: cert.key_ids().into_iter().map(key_id).collect(),
            user_ids: cert.user_ids(),
            emails,
            key: cert.to_bytes(),
            source,
            first_seen: now,
            last_seen: now,
            trust: domain::KeyTrust::Unverified,
            secret: domain::SecretHeld::Absent,
            created: Some(cert.created()),
            expires: cert.expires(),
        }
    }

    /// An S/MIME certificate's fingerprint.
    pub fn cert_fingerprint(fingerprint: smime::Fingerprint) -> domain::CertFingerprint {
        domain::CertFingerprint(fingerprint.0)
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
            smime::BadSignature::Weak { algorithm } => domain::BadSignature::Weak { algorithm },
            smime::BadSignature::Unsupported { algorithm } => {
                domain::BadSignature::Unsupported { algorithm }
            }
            smime::BadSignature::Malformed { why } => domain::BadSignature::Malformed { why },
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
                signer,
                coverage: c,
            } => domain::SmimeVerification::Good {
                signer: cert_fingerprint(signer),
                coverage: coverage(c),
            },
            smime::Verification::Doubtful {
                signer,
                problems,
                coverage: c,
            } => domain::SmimeVerification::Doubtful {
                signer: cert_fingerprint(signer),
                problems: problems.into_iter().map(cert_problem).collect(),
                coverage: coverage(c),
            },
            smime::Verification::Bad { why, coverage: c } => domain::SmimeVerification::Bad {
                why: bad_signature(why),
                coverage: coverage(c),
            },
            smime::Verification::UnknownSigner { coverage: c } => {
                domain::SmimeVerification::UnknownSigner {
                    coverage: coverage(c),
                }
            }
            _ => domain::SmimeVerification::Bad {
                why: domain::BadSignature::Malformed {
                    why: "a verdict this program does not know".to_owned(),
                },
                coverage: domain::Coverage::Part,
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
            smime::Encryption::CannotDecrypt { to } => {
                domain::SmimeEncryption::CannotDecrypt { to }
            }
            smime::Encryption::Unreadable { why } => domain::SmimeEncryption::Unreadable { why },
            _ => domain::SmimeEncryption::Unreadable {
                why: "an encryption this program does not know".to_owned(),
            },
        }
    }

    /// The row the store keeps for an S/MIME certificate: `chain` is the issuers that came with
    /// it, seen at `now` by way of `source`. Unverified, with no private key held.
    pub fn smime_cert(
        cert: &smime::Cert,
        chain: &[smime::Cert],
        source: domain::CertSource,
        now: Timestamp,
    ) -> domain::SmimeCert {
        domain::SmimeCert {
            fingerprint: cert_fingerprint(cert.fingerprint()),
            subject: cert.subject(),
            issuer: cert.issuer(),
            serial: cert.serial(),
            emails: cert.emails(),
            not_before: cert.not_before(),
            not_after: cert.not_after(),
            der: cert.der().to_vec(),
            chain: chain.iter().map(|issuer| issuer.der().to_vec()).collect(),
            source,
            first_seen: now,
            last_seen: now,
            trust: domain::KeyTrust::Unverified,
            secret: domain::SecretHeld::Absent,
        }
    }
}

/// A mailo value as `mail_crypto` is asked for it.
pub mod to_crypto {
    use mail_domain as domain;

    /// What sealing does to a message.
    pub fn operation(mode: domain::Mode) -> mail_crypto::Operation {
        match mode {
            domain::Mode::Sign => mail_crypto::Operation::Sign,
            domain::Mode::Encrypt => mail_crypto::Operation::Encrypt,
            domain::Mode::SignAndEncrypt => mail_crypto::Operation::SignAndEncrypt,
        }
    }
}
