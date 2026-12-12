//! What the server that received a message says it checked about the sender: SPF, DKIM and
//! DMARC, from the `Authentication-Results` field `email_headers` believes.
//!
//! Which field is believed follows from who received the mail, and that is the account's
//! server: its registered domain is the provider's, and only a field whose authserv-id lies
//! under it is read (`email_headers::Trusted::AuthservIds`). An account with no server name to go on (a
//! local one, Graph, an IP literal) reads only the topmost field.
//!
//! Read from the stored raw message each time, like the list headers (`crate::unsubscribe`):
//! the raw blob already holds the field, and a column would need a migration and a change to
//! the frozen `Message` to cache something shown for one message at a time.

use crate::error::Logged;
use crate::runtime::reading;
use email_headers::{AuthenticationResults, Trusted};
use mail_domain::AccountId;
use mail_domain::{AccountPlan, Message};
use mail_store::Reads;

/// Whose `Authentication-Results` to believe for mail that came to an account with `plan`.
pub fn receiver(plan: &AccountPlan) -> Trusted {
    let host = plan.incoming.served_from();
    let Some(registered) = host.as_deref().and_then(mail_logic::trust::registered) else {
        return Trusted::Unverified;
    };
    // A provider whose receiving servers sign as a domain other than the one its mail is read
    // from names it in `providers.toml` (Google signs as `google.com` for mail read at
    // `imap.gmail.com`).
    let mut domains = vec![registered.clone()];
    if let Some(provider) = mail_domain::providers::by_host(&registered) {
        domains.extend(provider.also_signs_as.iter().cloned());
    }
    Trusted::authserv_ids(domains)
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
    let receiver = plan_of(reads, &message.account)
        .await
        .as_ref()
        .map_or(Trusted::Unverified, receiver);
    reading::with_headers(&bytes, |root| {
        AuthenticationResults::from_headers(root.headers(), &receiver, &reading::headers())
    })
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
