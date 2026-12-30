use super::{asking, refused, settings, storage};
use mail_domain::human_size as amount;
use mail_domain::{
    AccountPlan, Address, AuthPlan, Endpoint, HttpAuth, Identity, Incoming, LeaveOnServer,
    Outgoing, SaslMech, Tls, Username,
};
use mail_logic::account::RemoveError;
use mail_logic::offline::Remove;
use mail_proto::Storage;
use mail_ui_model::copy::status::account::{storage_nearly_full, storage_used};

const ADDRESS: &str = "ada@example.com";

fn password(username: Username) -> AuthPlan {
    AuthPlan::Password {
        username,
        sasl: vec![SaslMech::Plain],
    }
}

fn plan(incoming: Incoming, outgoing: Outgoing, auth: AuthPlan) -> AccountPlan {
    AccountPlan {
        address: ADDRESS.to_owned(),
        incoming,
        outgoing,
        auth,
        identities: Vec::new(),
    }
}

fn smtp(tls: Tls) -> Outgoing {
    Outgoing::Smtp(Endpoint {
        host: "smtp.example.com".to_owned(),
        port: 587,
        tls,
    })
}

fn pop3(leave: LeaveOnServer) -> Incoming {
    Incoming::Pop3 {
        endpoint: Endpoint {
            host: "pop.example.com".to_owned(),
            port: 995,
            tls: Tls::Implicit,
        },
        leave,
    }
}

/// Each row as `label: value`, so a case reads as the page does.
fn said(plan: &AccountPlan) -> Vec<String> {
    settings(plan)
        .into_iter()
        .map(|line| format!("{}: {}", line.label, line.value))
        .collect()
}

#[test]
fn each_kind_of_account_lists_its_servers_and_how_it_signs_in() {
    let cases: Vec<(AccountPlan, &[&str])> = vec![
        (
            plan(
                Incoming::Imap(Endpoint {
                    host: "imap.example.com".to_owned(),
                    port: 993,
                    tls: Tls::Implicit,
                }),
                smtp(Tls::StartTlsRequired),
                password(Username::LocalPart),
            ),
            &[
                "Receiving: IMAP, imap.example.com:993, TLS",
                "Sending: SMTP, smtp.example.com:587, STARTTLS",
                "Signs in: With a password, as ada",
            ],
        ),
        (
            plan(
                pop3(LeaveOnServer::DeleteAfterFetch),
                smtp(Tls::Plaintext),
                password(Username::Literal("s1234567".to_owned())),
            ),
            &[
                "Receiving: POP3, pop.example.com:995, TLS",
                "Sending: SMTP, smtp.example.com:587, not encrypted",
                "Signs in: With a password, as s1234567",
            ],
        ),
        (
            plan(
                Incoming::Graph,
                Outgoing::Graph,
                AuthPlan::OAuth {
                    issuer: mail_domain::OAuthIssuer::Microsoft,
                    scopes: Vec::new(),
                },
            ),
            &[
                "Receiving: Microsoft Graph",
                "Sending: Microsoft Graph",
                "Signs in: With Microsoft, in the browser",
            ],
        ),
        (
            plan(
                Incoming::Jmap {
                    session: "https://jmap.example.com/.well-known/jmap".parse().unwrap(),
                    auth: HttpAuth::Bearer,
                },
                Outgoing::Jmap,
                password(Username::SameAsAddress),
            ),
            &[
                "Receiving: JMAP, https://jmap.example.com/.well-known/jmap",
                "Sending: JMAP, on the same server",
                "Signs in: With a token, as ada@example.com",
            ],
        ),
    ];
    for (plan, expect) in cases {
        assert_eq!(said(&plan), *expect, "{plan:?}");
    }
}

/// The addresses an account sends as are not among its servers: they are the Sending as group's,
/// which edits them (`sends_as`), and the plan's copy of them changes nothing here.
#[test]
fn the_addresses_it_sends_as_are_not_server_lines() {
    let identity = |name: Option<&str>, email: &str| Identity {
        from: Address {
            name: name.map(str::to_owned),
            email: email.parse().unwrap(),
        },
        ..mail_domain::testing::identity()
    };
    let bare = plan(
        Incoming::Graph,
        Outgoing::Graph,
        AuthPlan::OAuth {
            issuer: mail_domain::OAuthIssuer::Google,
            scopes: Vec::new(),
        },
    );
    let mut sending = bare.clone();
    sending.identities = vec![
        identity(Some("Ada Lovelace"), ADDRESS),
        identity(None, "ada@work.example"),
    ];
    assert_eq!(said(&sending), said(&bare));
}

#[test]
fn the_confirmation_counts_the_mail_and_says_when_it_is_the_only_copy() {
    // (incoming, remove, held, words the body must have, words it must not)
    let imap = Incoming::Imap(Endpoint {
        host: "imap.example.com".to_owned(),
        port: 993,
        tls: Tls::Implicit,
    });
    let cases = [
        (
            imap.clone(),
            Remove::Never,
            1,
            "Its 1 message on this computer",
            "only copy",
        ),
        (
            imap,
            Remove::Never,
            1204,
            "Its 1\u{a0}204 messages",
            "only copy",
        ),
        (
            pop3(LeaveOnServer::Keep),
            Remove::Never,
            3,
            "isn’t deleted",
            "only copy",
        ),
        (
            pop3(LeaveOnServer::Keep),
            Remove::AfterDays(7),
            3,
            "may be the only copy",
            "isn’t deleted",
        ),
        (
            pop3(LeaveOnServer::Keep),
            Remove::WhenDeleted,
            3,
            "may be the only copy",
            "isn’t deleted",
        ),
        (
            pop3(LeaveOnServer::DeleteAfterFetch),
            Remove::Never,
            3,
            "may be the only copy",
            "isn’t deleted",
        ),
    ];
    for (incoming, remove, held, has, lacks) in cases {
        let asked = asking(ADDRESS, held, 0, &incoming, remove);
        assert_eq!(asked.title, "Remove ada@example.com?");
        assert_eq!(asked.confirm, mail_ui_model::copy::controls::REMOVE);
        assert!(asked.body.contains(has), "{incoming:?}: {}", asked.body);
        assert!(!asked.body.contains(lacks), "{incoming:?}: {}", asked.body);
        assert!(!asked.body.contains("unsent"), "{}", asked.body);
        assert!(
            asked.body.contains("Keys and certificates aren’t removed"),
            "{}",
            asked.body
        );
    }
}

#[test]
fn the_confirmation_counts_unsent_mail_only_when_there_is_some() {
    let incoming = pop3(LeaveOnServer::Keep);
    for (unsent, has) in [
        (1, "1 draft or unsent message is removed too."),
        (4, "4 drafts or unsent messages are removed too."),
    ] {
        let asked = asking(ADDRESS, 3, unsent, &incoming, Remove::Never);
        assert!(asked.body.contains(has), "{}", asked.body);
    }
}

#[test]
fn a_refusal_says_the_account_was_not_removed_or_already_was() {
    let cases = [
        (RemoveError::Unknown, "already gone"),
        (RemoveError::Local, "can’t be removed"),
        (
            RemoveError::Keyring("locked".to_owned()),
            "nothing was removed",
        ),
        (
            RemoveError::Store("disk full".to_owned()),
            "Nothing was removed. Disk full",
        ),
    ];
    for (error, has) in cases {
        let said = refused(&error);
        assert!(said.contains(has), "{error:?}: {said}");
    }
}

#[test]
fn storage_says_what_is_used_of_the_limit_and_when_it_is_nearly_full() {
    let cases = [
        (
            Storage {
                used: 1 << 30,
                limit: 15 << 30,
            },
            false,
        ),
        (
            Storage {
                used: 14 << 30,
                limit: 15 << 30,
            },
            true,
        ),
        (
            Storage {
                used: 16 << 30,
                limit: 15 << 30,
            },
            true,
        ),
    ];
    for (found, nearly_full) in cases {
        let (used, limit) = (amount(found.used), amount(found.limit));
        let said = if nearly_full {
            storage_nearly_full(&used, &limit)
        } else {
            storage_used(&used, &limit)
        };
        let line = storage(&found);
        assert_eq!(line.label, mail_ui_model::copy::fields::account::STORAGE);
        assert_eq!(line.value, said, "{found:?}");
    }
}
