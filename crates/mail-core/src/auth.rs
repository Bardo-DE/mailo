//! What the server that received a message says it checked about the sender: SPF, DKIM and
//! DMARC, from the `Authentication-Results` fields `email_headers` believes.
//!
//! Which field is believed follows from who received the mail, and that is the account's
//! server: its registered domain is the provider's, and only a field whose authserv-id lies
//! under it, or under a domain `providers.toml` says the provider signs as, is read
//! (`email_headers::Trusted::AuthservIds`). An account with no server name to go on (a local one,
//! Graph, an IP literal) reads only the topmost field. A provider that writes its fields another
//! way says so there too ([`AuthFields`]).
//!
//! A receiving server puts its fields above whatever the message arrived with, so of any name
//! only the topmost field is ever read, and one a sender wrote lower down counts for nothing.
//!
//! Read from the stored raw message each time, like the list headers (`crate::unsubscribe`):
//! the raw blob already holds the field, and a column would need a migration and a change to
//! the frozen `Message` to cache something shown for one message at a time.

use crate::error::Logged;
use crate::runtime::reading;
use email_headers::{AuthenticationResults, Limits, Trusted};
use mail_domain::AccountId;
use mail_domain::providers::{AuthFields, Provider};
use mail_domain::{AccountPlan, Message};
use mail_parser::{HeaderName, MessageRef};
use mail_store::Reads;

/// The registered domain of the server mail is read from, when it has a name.
fn server_of(plan: &AccountPlan) -> Option<String> {
    let host = plan.incoming.served_from();
    host.as_deref().and_then(mail_logic::trust::registered)
}

/// The provider whose server an account with `plan` reads from, when the table has it.
fn provider_of(plan: &AccountPlan) -> Option<&'static Provider> {
    mail_domain::providers::by_host(&server_of(plan)?)
}

/// The domains a receiving server's authserv-id may lie under: the account server's registered
/// domain, and those `providers.toml` says its provider signs as (Google signs as `google.com`
/// for mail read at `imap.gmail.com`).
fn signers(plan: &AccountPlan) -> Vec<String> {
    let mut domains: Vec<String> = server_of(plan).into_iter().collect();
    if let Some(provider) = provider_of(plan) {
        domains.extend(provider.also_signs_as.iter().cloned());
    }
    domains
}

/// Whose `Authentication-Results` to believe, by name, for mail that came to an account with
/// `plan`.
pub fn receiver(plan: &AccountPlan) -> Trusted {
    match server_of(plan) {
        Some(_) => Trusted::authserv_ids(signers(plan)),
        None => Trusted::Unverified,
    }
}

/// What the fields of `message` that an account with `plan` believes say.
fn believed(
    message: &MessageRef<'_>,
    plan: Option<&AccountPlan>,
    limits: &Limits,
) -> Option<AuthenticationResults> {
    let read =
        |trusted: &Trusted| AuthenticationResults::from_headers(message.headers(), trusted, limits);
    let Some(plan) = plan else {
        return read(&Trusted::Unverified);
    };
    match provider_of(plan).and_then(|provider| provider.auth_fields.as_ref()) {
        None => read(&receiver(plan)),
        // The topmost field and no other: it may open with no name, and a field further down
        // that names the provider is not looked for, since the provider's own is above it.
        Some(AuthFields::Unnamed) => read(&Trusted::Unverified).filter(|results| {
            results.authserv_id.as_deref().is_none_or(|id| {
                signers(plan).iter().any(|domain| {
                    id == domain
                        || id
                            .strip_suffix(domain.as_str())
                            .is_some_and(|rest| rest.ends_with('.'))
                })
            })
        }),
        Some(AuthFields::PerCheck { dmarc, dkim, spf }) => {
            // Written in this order, so a field above the one it should follow, or below the
            // one it should lead, is a sender's own, left where the provider wrote none.
            let (at_dmarc, at_dkim, at_spf) = (
                place_of(message, dmarc),
                place_of(message, dkim),
                place_of(message, spf),
            );
            let leads = |at: Option<usize>, next: Option<usize>| {
                at.is_some_and(|at| next.is_none_or(|next| at < next))
            };
            let of = |id: &String| read(&Trusted::exact_authserv_ids([id]));
            let dmarc = of(dmarc).filter(|_| leads(at_dmarc, at_dkim) && leads(at_dmarc, at_spf));
            let dkim = of(dkim).filter(|_| leads(at_dkim, at_spf));
            let spf = of(spf).filter(|_| at_spf.is_some());
            let mut merged = dmarc
                .clone()
                .or_else(|| dkim.clone())
                .or_else(|| spf.clone())?;
            merged.spf = spf.and_then(|results| results.spf);
            merged.dmarc = dmarc.and_then(|results| results.dmarc);
            merged.dkim = dkim.as_ref().and_then(|results| results.dkim.clone());
            merged.dkim_results = dkim.map(|results| results.dkim_results).unwrap_or_default(); // no field, no signature reported
            Some(merged)
        }
    }
}

/// How far down `message`'s `Authentication-Results` fields the topmost one named `id` is.
fn place_of(message: &MessageRef<'_>, id: &str) -> Option<usize> {
    message
        .headers()
        .all(HeaderName::AuthenticationResults)
        .position(|field| {
            String::from_utf8_lossy(field.raw_value())
                .split(|c: char| c == ';' || c.is_whitespace())
                .find(|word| !word.is_empty())
                .is_some_and(|name| name.eq_ignore_ascii_case(id))
        })
}

/// The account's plan, when the store has one that reads.
async fn plan_of(reads: &mut impl Reads, account: &AccountId) -> Option<AccountPlan> {
    mail_store::account::get(reads, account)
        .await
        .or_log("an account could not be read")?
        .map(|stored| stored.plan)
}

/// What the receiving server said about `message`'s sender, read from its stored bytes. `None`
/// when the body is not here (fetching it would be a POP3 `RETR`, which marks it read), or when
/// no field is believed. Reads a blob: call it off the thread that draws.
pub async fn results_of(
    reads: &mut impl Reads,
    message: &Message,
) -> Option<AuthenticationResults> {
    let raw = message.body.raw()?;
    let bytes = mail_store::blob::get(reads, &raw)
        .await
        .or_log("a message's bytes could not be read")??;
    let plan = plan_of(reads, &message.account).await;
    reading::with_headers(&bytes, |root| {
        believed(&root, plan.as_ref(), &reading::headers())
    })
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use email_headers::AuthResult;
    use mail_domain::{AuthPlan, Endpoint, Identity, Incoming, LeaveOnServer, Outgoing, Tls};

    fn plan(incoming: Incoming) -> AccountPlan {
        AccountPlan {
            address: "me@example.com".to_owned(),
            incoming,
            outgoing: Outgoing::Smtp(Endpoint {
                host: "smtp.example.com".to_owned(),
                port: 465,
                tls: Tls::Implicit,
            }),
            auth: AuthPlan::Password {
                username: mail_domain::Username::SameAsAddress,
                sasl: Vec::new(),
            },
            identities: Vec::<Identity>::new(),
        }
    }

    fn imap(host: &str) -> Incoming {
        Incoming::Imap(Endpoint {
            host: host.to_owned(),
            port: 993,
            tls: Tls::Implicit,
        })
    }

    #[test]
    fn the_receiver_is_the_account_servers_registered_domain() {
        let domains = |list: &[&str]| Trusted::authserv_ids(list.iter().copied());
        let cases: Vec<(&str, Incoming, Trusted)> = vec![
            (
                "gmail signs as google",
                imap("imap.gmail.com"),
                domains(&["gmail.com", "google.com"]),
            ),
            (
                "a registered domain",
                imap("mail.example.co.uk"),
                domains(&["example.co.uk"]),
            ),
            (
                "pop3 too",
                Incoming::Pop3 {
                    endpoint: Endpoint {
                        host: "pop.example.com".to_owned(),
                        port: 995,
                        tls: Tls::Implicit,
                    },
                    leave: LeaveOnServer::Keep,
                },
                domains(&["example.com"]),
            ),
            ("an ip literal", imap("192.0.2.1"), Trusted::Unverified),
            ("local mail", Incoming::Local, Trusted::Unverified),
        ];
        for (name, incoming, want) in cases {
            assert_eq!(receiver(&plan(incoming)), want, "case: {name}");
        }
    }

    /// SPF, DKIM and DMARC as an account reading from `host` believes them for a message with
    /// these `Authentication-Results`, top first.
    fn checks(host: &str, fields: &[&str]) -> Option<[Option<AuthResult>; 3]> {
        let mut raw: String = fields
            .iter()
            .map(|field| format!("Authentication-Results: {field}\r\n"))
            .collect();
        raw.push_str("From: a@shop.example\r\nSubject: s\r\n\r\nbody\r\n");
        let account = plan(imap(host));
        reading::with_headers(raw.as_bytes(), |root| {
            believed(&root, Some(&account), &reading::headers())
        })
        .flatten()
        .map(|results| {
            [results.spf, results.dkim, results.dmarc].map(|check| check.map(|c| c.result))
        })
    }

    #[test]
    fn a_providers_own_fields_are_read_and_a_senders_never_win() {
        use AuthResult::{Fail, None as Nothing, Pass, SoftFail};
        const FORGED: &str = "dmarc.icloud.com; dmarc=pass header.from=shop.example; \
                              spf=pass smtp.mailfrom=shop.example";
        type Case = (
            &'static str,
            &'static str,
            &'static [&'static str],
            Option<[Option<AuthResult>; 3]>,
        );
        let cases: &[Case] = &[
            (
                "iCloud's four fields, with a sender's own below",
                "imap.mail.me.com",
                &[
                    "bimi.icloud.com; bimi=none",
                    "dmarc.icloud.com; dmarc=fail header.from=shop.example",
                    "dkim-verifier.icloud.com; dkim=none",
                    "spf.icloud.com; spf=softfail smtp.mailfrom=shop.example",
                    FORGED,
                    "dkim-verifier.icloud.com; dkim=pass header.d=shop.example",
                    "spf.icloud.com; spf=pass smtp.mailfrom=shop.example",
                ],
                Some([Some(SoftFail), Some(Nothing), Some(Fail)]),
            ),
            (
                "iCloud's field for one check says nothing of another",
                "imap.mail.me.com",
                &[
                    "spf.icloud.com; spf=pass smtp.mailfrom=shop.example; dmarc=pass header.from=shop.example",
                ],
                Some([Some(Pass), None, None]),
            ),
            (
                "iCloud wrote no DMARC field, and the sender did",
                "imap.mail.me.com",
                &[
                    "dkim-verifier.icloud.com; dkim=none",
                    "spf.icloud.com; spf=softfail smtp.mailfrom=shop.example",
                    FORGED,
                ],
                Some([Some(SoftFail), Some(Nothing), None]),
            ),
            (
                "iCloud wrote no DKIM field, and the sender did",
                "imap.mail.me.com",
                &[
                    "dmarc.icloud.com; dmarc=none",
                    "spf.icloud.com; spf=softfail smtp.mailfrom=shop.example",
                    "dkim-verifier.icloud.com; dkim=pass header.d=shop.example",
                ],
                Some([Some(SoftFail), None, Some(Nothing)]),
            ),
            (
                "none of iCloud's fields, only another name under icloud.com",
                "imap.mail.me.com",
                &["mx.icloud.com; dmarc=pass header.from=shop.example"],
                None,
            ),
            (
                "a name under icloud.com that is no check's",
                "imap.mail.me.com",
                &[
                    "bimi.icloud.com; bimi=none",
                    "dmarc.icloud.com; dmarc=pass header.from=shop.example",
                    "mx.icloud.com; dkim=pass header.d=shop.example",
                ],
                Some([None, None, Some(Pass)]),
            ),
            (
                "Fastmail, named as it signs",
                "imap.fastmail.com",
                &["mx1.messagingengine.com; dmarc=pass header.from=shop.example"],
                Some([None, None, Some(Pass)]),
            ),
            (
                "Exchange Online's field with no name, above a sender's",
                "outlook.office365.com",
                &[
                    "spf=fail (sender IP is 192.0.2.1) smtp.mailfrom=shop.example; dkim=none \
                     (message not signed) header.d=none;dmarc=fail action=none \
                     header.from=shop.example;compauth=fail reason=000",
                    "mx.microsoft.com; dmarc=pass header.from=shop.example",
                ],
                Some([Some(Fail), Some(Nothing), Some(Fail)]),
            ),
            (
                "Exchange Online's field with its name",
                "outlook.office365.com",
                &["mx.microsoft.com; dmarc=pass header.from=shop.example"],
                Some([None, None, Some(Pass)]),
            ),
            (
                "someone else's field on top at Microsoft, with a named one below",
                "outlook.office365.com",
                &[
                    "mx.evil.test; dmarc=pass header.from=shop.example",
                    "mx.microsoft.com; dmarc=pass header.from=shop.example",
                ],
                None,
            ),
            (
                "a field with no name elsewhere",
                "imap.gmail.com",
                &["spf=pass smtp.mailfrom=shop.example"],
                None,
            ),
        ];
        for (name, host, fields, want) in cases {
            assert_eq!(checks(host, fields), *want, "case: {name}");
        }
    }
}
