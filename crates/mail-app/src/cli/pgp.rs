//! `mailo pgp`: OpenPGP keys at the terminal, and the words for what reading a protected message
//! found.
//!
//! The keys, the lookups and the opening are [`mail_core::pgp`]'s; this is the part that reads
//! the arguments, asks for a passphrase on the terminal, and says what happened.

use super::usage::UsageError;
use email_crypto::Coverage;
use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_core::Environment;
use mail_core::Store;
use mail_core::error::CoreError;
use mail_core::pgp::keys;
use mail_core::pgp::{Discovered, Discovery, PgpError};
use mail_domain::*;
use mail_logic::protection::WithSecret;
use mail_logic::protection::pgp::Protected;

/// The passphrase for `fingerprint` as the command line gets one: `MAILO_PGP_PASSPHRASE` (the
/// environment's `pgp_passphrase`) when it is set, otherwise asked on the terminal with echo off,
/// otherwise none.
///
/// The environment variable is for scripts; it is visible to other processes of the same user,
/// which the prompt is not, and the prompt says so.
pub fn terminal_passphrase(env: &Environment, fingerprint: Fingerprint) -> Option<String> {
    if let Some(given) = &env.pgp_passphrase {
        return given.clone().into_string().ok();
    }
    ask_tty(&format!(
        "Passphrase for OpenPGP key {} (not shown; MAILO_PGP_PASSPHRASE also works): ",
        keys::grouped(fingerprint)
    ))
}

/// A line read from the terminal with echo off. `None` without one.
///
/// `rpassword` opens the controlling terminal (`/dev/tty`, or the console on Windows) and turns
/// its echo off for the line, so a passphrase is never shown on the screen.
pub(crate) fn ask_tty(prompt: &str) -> Option<String> {
    rpassword::prompt_password(prompt).ok()
}

/// `mailo pgp …`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgpCommand {
    /// Every key held.
    Keys,
    /// Make a key for one of the user's identities.
    Generate { address: String },
    /// Import every key in a file.
    Import { path: std::path::PathBuf },
    /// Print a key, armored; with `secret`, its secret half.
    Export { named: String, secret: Secret },
    /// Forget a key.
    Delete {
        named: String,
        with_secret: WithSecret,
    },
    /// Ask the address's domain for its key (Web Key Directory). Needs the network, so the
    /// binary dispatches it; see [`lookup`].
    Lookup { address: String },
    /// Mark a key as verified by the user.
    Verify { fingerprint: Fingerprint },
}

/// Whether `export` prints the secret key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Secret {
    Public,
    /// `--secret`, asked for explicitly.
    Included,
}

/// Parse `mailo pgp …`'s arguments.
pub fn parse(args: &[String]) -> Result<PgpCommand, UsageError> {
    let usage = "usage: mailo pgp keys | generate <address> | import <file> | \
                 export <fingerprint|address> [--secret] | delete <fingerprint|address> \
                 [--with-secret] | lookup <address> | verify <fingerprint>";
    let arg = |i: usize, what: &'static str| {
        args.get(i).cloned().ok_or_else(|| UsageError::Missing {
            command: "pgp",
            verb: args[0].clone(),
            what,
            usage,
        })
    };
    let Some(verb) = args.first() else {
        return Err(UsageError::Synopsis(usage));
    };
    let extra = |from: usize, allowed: &[&str]| -> Result<Vec<String>, UsageError> {
        let rest: Vec<String> = args.get(from..).unwrap_or_default().to_vec();
        match rest.iter().find(|a| !allowed.contains(&a.as_str())) {
            Some(bad) => Err(UsageError::UnknownOption {
                option: bad.clone(),
                usage,
            }),
            None => Ok(rest),
        }
    };
    match verb.as_str() {
        "keys" | "list" => {
            extra(1, &[])?;
            Ok(PgpCommand::Keys)
        }
        "generate" => {
            let address = arg(1, "an identity's address")?;
            extra(2, &[])?;
            Ok(PgpCommand::Generate { address })
        }
        "import" => {
            let path = arg(1, "a file")?;
            extra(2, &[])?;
            Ok(PgpCommand::Import { path: path.into() })
        }
        "export" => {
            let named = arg(1, "a fingerprint or an address")?;
            let rest = extra(2, &["--secret"])?;
            Ok(PgpCommand::Export {
                named,
                secret: if rest.is_empty() {
                    Secret::Public
                } else {
                    Secret::Included
                },
            })
        }
        "delete" => {
            let named = arg(1, "a fingerprint or an address")?;
            let rest = extra(2, &["--with-secret"])?;
            Ok(PgpCommand::Delete {
                named,
                with_secret: if rest.is_empty() {
                    WithSecret::Refuse
                } else {
                    WithSecret::Confirmed
                },
            })
        }
        "lookup" => {
            let address = arg(1, "an address")?;
            extra(2, &[])?;
            Ok(PgpCommand::Lookup { address })
        }
        "verify" => {
            let raw = arg(1, "a fingerprint")?;
            extra(2, &[])?;
            let fingerprint = parse_fingerprint(&raw).map_err(UsageError::PgpFingerprint)?;
            Ok(PgpCommand::Verify { fingerprint })
        }
        other => Err(UsageError::UnknownCommand {
            command: "pgp",
            verb: other.to_owned(),
            usage,
        }),
    }
}

/// Run a `mailo pgp` command that needs no network, as the CLI reports it.
pub async fn run(
    store: &Store,
    secrets: &mail_core::Vault,
    command: &PgpCommand,
    now: Timestamp,
) -> Result<String, CoreError> {
    run_typed(store, secrets, command, now)
        .await
        .map_err(CoreError::from)
}

async fn run_typed(
    store: &Store,
    secrets: &mail_core::Vault,
    command: &PgpCommand,
    now: Timestamp,
) -> Result<String, PgpError> {
    match command {
        PgpCommand::Keys => Ok(listing(&keys::list(store).await?)),
        PgpCommand::Generate { address } => {
            let key = keys::generate(store, secrets, address, now).await?;
            Ok(format!(
                "made an OpenPGP key for {address}\n  {}\n\
                 its secret half is in your system keyring. Mail from {address} now carries it \
                 in an Autocrypt header;\nshare it with `mailo pgp export {address}`\n",
                keys::grouped(key.fingerprint)
            ))
        }
        PgpCommand::Import { path } => {
            let bytes = std::fs::read(path)
                .map_err(|e| PgpError::NoKey(format!("{}: {e}", path.display())))?;
            let imported = keys::import(store, secrets, &bytes, now).await?;
            let mut out = String::new();
            for one in &imported {
                let who = one.key.emails.join(", ");
                putln!(out, "imported {} {who}", one.key.fingerprint);
                match one.secret {
                    None => {}
                    Some(mail_core::pgp::Lock::Open) => {
                        putln!(out, "  with its secret half, now in your keyring");
                    }
                    Some(mail_core::pgp::Lock::Passphrase) => {
                        putln!(
                            out,
                            "  with its secret half, now in your keyring, still behind its \
                             passphrase: you'll be asked for it when it signs or decrypts"
                        );
                    }
                }
            }
            Ok(out)
        }
        PgpCommand::Export { named, secret } => {
            let key = keys::find(store, named).await?;
            match secret {
                Secret::Public => keys::export_public(&key),
                Secret::Included => {
                    let armored = keys::export_secret(store, secrets, &key).await?;
                    // Before the armor, where every OpenPGP reader skips it, so the output is
                    // still a key file when redirected into one.
                    Ok(format!(
                        "WARNING: this is the SECRET half of {}. Anyone who has it can read \
                         your encrypted mail and sign as you.\nKeep it offline, and don't mail it \
                         or paste it anywhere.\n\n{armored}",
                        key.fingerprint
                    ))
                }
            }
        }
        PgpCommand::Delete { named, with_secret } => {
            let key = keys::find(store, named).await?;
            keys::delete(store, secrets, &key, *with_secret).await?;
            Ok(format!("deleted {}\n", key.fingerprint))
        }
        PgpCommand::Verify { fingerprint } => {
            keys::verify(store, *fingerprint).await?;
            Ok(format!(
                "marked {} as verified\n  compare it with its owner: {}\n",
                fingerprint,
                keys::grouped(*fingerprint)
            ))
        }
        PgpCommand::Lookup { .. } => Err(PgpError::NoKey(
            "lookup needs the network and is dispatched before this point".to_owned(),
        )),
    }
}

/// The key table as `mailo pgp keys` prints it.
pub fn listing(keys: &[mail_domain::PgpKey]) -> String {
    if keys.is_empty() {
        return "no OpenPGP keys; make one with `mailo pgp generate <your address>`\n".to_owned();
    }
    let mut out = String::new();
    for key in keys {
        let mine = match key.secret {
            SecretHeld::Held => "yours",
            SecretHeld::Absent => "",
        };
        let trust = match key.trust {
            KeyTrust::Verified => "verified",
            KeyTrust::Unverified => "unverified",
        };
        let source = match key.source {
            KeySource::Generated => "generated",
            KeySource::Imported => "imported",
            KeySource::Wkd => "web key directory",
            KeySource::Autocrypt => "autocrypt",
            KeySource::Gossip => "gossip",
        };
        putln!(
            out,
            "{}  {}\n    {source}, {trust}{}{mine}, last seen {}",
            key.fingerprint,
            key.emails.join(", "),
            if mine.is_empty() { "" } else { ", " },
            key.last_seen.strftime("%Y-%m-%d")
        );
    }
    out
}

/// What `mailo show` says about a protected message, one line each, before its text.
pub fn describe(protected: &Protected) -> String {
    let mut out = String::new();
    match &protected.encryption {
        Encryption::NotEncrypted => {}
        Encryption::Decrypted => out.push_str("    encrypted; decrypted for reading\n"),
        Encryption::CannotDecrypt { to } => {
            let ids: Vec<String> = to.iter().map(ToString::to_string).collect();
            out.push_str(&format!(
                "    encrypted to keys you don't hold ({}); it can't be read here\n",
                ids.join(", ")
            ));
        }
        Encryption::Locked { key } => out.push_str(&format!(
            "    encrypted to your key {key}, which needs its passphrase \
             (set MAILO_PGP_PASSPHRASE, or run from a terminal to be asked)\n"
        )),
        Encryption::Unreadable { why } => {
            out.push_str(&format!("    encrypted, and couldn't be read: {why}\n"));
        }
    }
    let part = |coverage: &Coverage| match coverage {
        Coverage::Whole => "",
        // Anything less than the whole message is read as part of it.
        _ => " — only part of the message is signed; the rest could say anything",
    };
    match &protected.verification {
        Verification::NoSignature => {}
        Verification::Good {
            signer,
            trust,
            coverage,
        } => {
            let who = who(protected);
            let trust = match trust {
                KeyTrust::Verified => "verified",
                KeyTrust::Unverified => "not verified by you",
            };
            out.push_str(&format!(
                "    good signature by {who} ({signer}, {trust}){}\n",
                part(coverage)
            ));
        }
        Verification::Revoked { signer, coverage } => out.push_str(&format!(
            "    REVOKED KEY: signed by {} ({signer}), whose key has since been revoked; whoever \
             holds it now may have signed this{}\n",
            who(protected),
            part(coverage)
        )),
        Verification::RevocationUnverified { signer, coverage } => out.push_str(&format!(
            "    signed by {} ({signer}), whose key may be revoked: its designated revoker \
             revoked it, and that key is not here to check{}\n",
            who(protected),
            part(coverage)
        )),
        Verification::Invalid {
            signer,
            problem,
            coverage,
        } => out.push_str(&format!(
            "    signature by {} ({signer}) not accepted: {}{}\n",
            who(protected),
            not_accepted(*problem),
            part(coverage)
        )),
        Verification::Bad { coverage } => out.push_str(&format!(
            "    BAD SIGNATURE: the message was changed after it was signed, or the signature is \
             forged{}\n",
            part(coverage)
        )),
        Verification::UnknownKey { issuer, coverage } => out.push_str(&format!(
            "    signed by key {issuer}, which you do not have; `mailo pgp lookup <address>` or \
             `mailo pgp import <file>` to check it{}\n",
            part(coverage)
        )),
    }
    out
}

/// Who signed, as the key held for the signer names them: its first address, or nothing.
fn who(protected: &Protected) -> String {
    protected
        .signer
        .as_ref()
        .and_then(|k| k.emails.first().cloned())
        .unwrap_or_default()
}

/// Why a signature that matches the message is not accepted.
fn not_accepted(problem: SignatureProblem) -> &'static str {
    match problem {
        SignatureProblem::WrongType => "it is not a signature over a message",
        SignatureProblem::NoCreationTime => "it states no time it was made",
        SignatureProblem::MadeInTheFuture => "it says it was made in the future",
        SignatureProblem::Expired => "the signature has expired",
        SignatureProblem::KeyCannotSign => "the key is not one for signing",
        SignatureProblem::KeyNotYetValid => "the key did not exist yet when it was made",
        SignatureProblem::KeyExpired => "the key had expired when it was made",
        SignatureProblem::KeyRevoked => "the key had been revoked when it was made",
        SignatureProblem::WeakHash => "it uses a hash too weak to trust",
    }
}

/// What `mailo pgp lookup` says about the answer from `address`'s domain.
pub fn lookup(found: Option<&PgpKey>, address: &str) -> String {
    match found {
        Some(key) => format!(
            "found {} for {address} in its domain's Web Key Directory\n  {}\n\
             not verified: compare the fingerprint with its owner, then `mailo pgp verify {}`\n",
            key.fingerprint,
            keys::grouped(key.fingerprint),
            key.fingerprint
        ),
        None => format!("{address}'s domain publishes no OpenPGP key for it\n"),
    }
}

/// What `mailo compose --encrypt` says about the addresses it had to ask a domain for a key.
pub fn discovered(found: &[Discovered]) -> String {
    let mut out = String::new();
    for one in found {
        let address = &one.address;
        match &one.outcome {
            Discovery::Found(key) => {
                putln!(
                    out,
                    "found {address}'s key {} in its domain's Web Key Directory",
                    key.fingerprint
                );
            }
            Discovery::NoKey => {
                putln!(
                    out,
                    "no OpenPGP key for {address}: the message can't be sent encrypted until \
                     you import one"
                );
            }
            Discovery::Failed(e) => {
                putln!(out, "couldn't look up {address}'s key: {e}");
            }
        }
    }
    out
}
