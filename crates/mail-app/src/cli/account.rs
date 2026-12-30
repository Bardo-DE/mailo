//! `account remove <address> [--yes]`: what it would take with it, and then, asked again with
//! `--yes`, taking it.
//!
//! Without `--yes` nothing is removed and the run fails, so a script that forgot it does not read
//! a removal into a success. The words are the window's sheet's, said for a terminal.

use super::{Consent, account_named, accounts_of};
use mail_core::account::{Added, Listed, Readiness};
use mail_core::{Mail, Store};
use mail_domain::presets::PasswordWarning;
use mail_domain::{AccountPlan, GraphReach, OAuthIssuer, SaslMech};
use mail_logic::account::{ClientRecord, MicrosoftRoute, Outcome};
use mail_logic::offline::may_be_only_copy;
use mail_ui_model::settings::{Assisted, SettingsFile, change, load};

/// Remove the account at `address`, or say what removing it would take.
pub(super) async fn remove(mail: &Mail, address: &str, consent: Consent) -> Result<String, String> {
    let store: &Store = mail.store();
    let id = account_named(store, address).await?;
    match consent {
        Consent::Ask => {
            let held = held_by(store, id.clone(), address).await;
            let unsent = unsent_of(store, &id).await;
            let incoming = plan_of(store, address).await.map(|plan| plan.incoming);
            // No config directory keeps no choice: the default.
            let removes = mail
                .config_dir()
                .map(|dir| mail_core::offline::load(dir).remove_of(&id))
                .unwrap_or_default();
            let only_copy = incoming
                .as_ref()
                .is_some_and(|incoming| may_be_only_copy(incoming, removes));
            Err(asking(address, held, unsent, only_copy))
        }
        Consent::Given => {
            let removed = mail
                .accounts()
                .remove(id.clone())
                .await
                .map_err(|e| e.to_string())?;
            // Added again, it is closed to assistants until opened again.
            if let Some(file) = mail.config_dir().map(SettingsFile::in_dir)
                && load(&file).assistants.of(&removed.address) == Assisted::Open
            {
                change(&file, |settings| {
                    settings.assistants.set(&removed.address, Assisted::Closed);
                })?;
            }
            Ok(format!("removed {}\n", removed.address))
        }
    }
}

/// How many messages the account at `address` holds here; none when that cannot be read.
async fn held_by(store: &Store, id: mail_domain::AccountId, address: &str) -> u64 {
    let Ok(mut read) = store.read().await else {
        return 0;
    };
    mail_core::offline::standing(
        None,
        &mut read,
        &[(id, address.to_owned())],
        Some(address),
        None,
    )
    .await
    .map_or(0, |standing| {
        standing.first().map_or(0, |one| one.counted.messages)
    })
}

/// How many drafts of the account are not sent; none when that cannot be read.
async fn unsent_of(store: &Store, id: &mail_domain::AccountId) -> usize {
    let Ok(mut read) = store.read().await else {
        return 0;
    };
    // As `held_by`: a count that cannot be read is none.
    mail_core::read::unsent(&mut read, id)
        .await
        .unwrap_or_default()
}

async fn plan_of(store: &Store, address: &str) -> Option<AccountPlan> {
    accounts_of(store)
        .await
        .and_then(|accounts| accounts.by_address(&address.to_lowercase()).cloned())
        .map(|account| account.plan)
}

/// What removing `address`, which holds `held` messages here and `unsent` drafts not sent,
/// would take, and how to go on. `only_copy` is [`may_be_only_copy`].
fn asking(address: &str, held: u64, unsent: usize, only_copy: bool) -> String {
    let mail = match held {
        1 => "1 message".to_owned(),
        n => format!("{n} messages"),
    };
    let server = if only_copy {
        "Some of the mail here may be the only copy."
    } else {
        "Mail on the server isn't deleted."
    };
    let unsent = match unsent {
        0 => String::new(),
        1 => " 1 draft or unsent message is removed too.".to_owned(),
        n => format!(" {n} drafts or unsent messages are removed too."),
    };
    format!(
        "removing {address} takes its {mail} on this computer, its folders and rules and its \
         saved sign-in. {server}{unsent} Keys and certificates aren't removed.\nNothing was removed. Add --yes to \
         remove it."
    )
}

/// What the command line says when a sign-in needs a browser: the address to open, then that it
/// is waiting. Written to `out` so a test can read it.
fn print_signin(url: &str, out: &mut dyn std::io::Write) -> std::io::Result<()> {
    writeln!(out, "Open this in a browser to sign in:\n\n  {url}\n")?;
    writeln!(out, "Waiting for the redirect…")
}

/// [`print_signin`] to standard output, for `account add` to hand the sign-in.
pub(super) fn announce_sign_in(url: &str) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "as `println!` would, but a closed stdout is not worth a panic mid-sign-in"
    )]
    let _ = print_signin(url, &mut std::io::stdout().lock());
}

/// Where a sign-in's client id went, after the sign-in itself.
fn recorded(out: &mut String, client: &ClientRecord) {
    match client {
        ClientRecord::NotRecorded => {
            putln!(out, "signed in; token stored in the keyring");
        }
        ClientRecord::Recorded(path) => {
            putln!(
                out,
                "signed in; token stored in the keyring, client id in {}",
                path.display()
            );
        }
        ClientRecord::Failed(why) => {
            putln!(
                out,
                "signed in; token stored in the keyring\n\
                         warning: couldn't record the client id ({why}); renewing this \
                         sign-in needs MAILO_OAUTH_CLIENT_ID set again"
            );
        }
    }
}

/// What `account add` prints once the account is stored.
pub(super) fn added(added: &Added) -> String {
    let Added {
        address,
        account,
        updated,
        outcome,
    } = added;
    let mut out = format!(
        "{} {address} as {account}\n",
        if *updated { "updated" } else { "added" }
    );
    match outcome {
        Outcome::PasswordStored {
            bearer,
            login,
            warning,
        } => {
            if *bearer {
                putln!(out, "token stored in the keyring");
            } else {
                putln!(out, "password stored in the keyring for login {login:?}");
            }
            if let Some(warning) = warning {
                putln!(out, "\nwarning: {}", password_warning_words(*warning));
            }
        }
        Outcome::SendingRefused { host, why } => {
            putln!(out, "password stored in the keyring");
            putln!(
                out,
                "\nwarning: receiving works, but the server for sending ({host}) refused the \
                 sign-in: {why}"
            );
        }
        Outcome::PasswordMissing { jmap, login, sasl } => {
            if *jmap {
                putln!(
                    out,
                    "no password stored. Re-run with MAILO_PASSWORD set (the login name \
                     will be {login:?}), or with MAILO_JMAP_TOKEN for a bearer token."
                );
            } else {
                putln!(
                    out,
                    "no password stored. Re-run with MAILO_PASSWORD set; \
                     the login name will be {login:?} and the server offers {}.",
                    sasl_named(sasl)
                );
            }
        }
        Outcome::SignedIn { graph, client } => {
            match graph {
                Some(GraphReach::ReadAndSend) => {
                    putln!(out, "reading and sending go through Microsoft Graph");
                }
                Some(GraphReach::Send) => {
                    putln!(out, "sending goes through Microsoft Graph");
                }
                None => {}
            }
            recorded(&mut out, client);
        }
        Outcome::MailRefused { reach, why, client } => {
            match reach {
                GraphReach::Send => putln!(
                    out,
                    "warning: signed in, but Graph won't issue a sending token \
                     ({why}). Receiving works; sending needs the Mail.Send permission, with \
                     consent, on the app registration."
                ),
                GraphReach::ReadAndSend => putln!(
                    out,
                    "warning: signed in, but Graph won't issue a token ({why}). Reading and \
                     sending are refused; they need the Mail.ReadWrite and Mail.Send \
                     permissions, with consent, on the app registration."
                ),
            }
            recorded(&mut out, client);
        }
        Outcome::NeedsClientId {
            issuer,
            scopes,
            route,
        } => {
            let flags = match route {
                MicrosoftRoute::ReceiveThroughGraph => " --microsoft --receive graph",
                MicrosoftRoute::SendThroughGraph => " --microsoft --send graph",
                MicrosoftRoute::Microsoft => " --microsoft",
                MicrosoftRoute::Imap => " --microsoft --receive imap",
                MicrosoftRoute::Other => "",
            };
            putln!(
                out,
                "this account uses OAuth ({issuer}) and needs a client id.\n\
                 \n{where}\n\
                 \nThen re-run:\n\
                 \n  MAILO_OAUTH_CLIENT_ID=… {secret}mailo account add {address}{flags}\n\
                 \nThey are recorded after the first sign-in, so the variables are needed \
                 once.",
                // Named, because two bare `{}` fill in source order and these two read
                // perfectly plausibly the wrong way round.
                where = where_to_get_one(issuer),
                secret = if matches!(issuer, OAuthIssuer::Google) {
                    "MAILO_OAUTH_CLIENT_SECRET=… "
                } else {
                    ""
                },
                issuer = mail_domain::providers::issuer_label(issuer),
            );
            if !scopes.is_empty() {
                putln!(out, "\nScopes it will request: {}", scopes.join(", "));
            }
        }
    }
    out
}

/// The sign-in mechanisms a server offers, by the names its own reply gives them.
fn sasl_named(sasl: &[SaslMech]) -> String {
    if sasl.is_empty() {
        return "no sign-in mechanism mailo knows".to_owned();
    }
    sasl.iter()
        .map(|mech| match mech {
            SaslMech::Plain => "PLAIN",
            SaslMech::Login => "LOGIN",
            SaslMech::XOauth2 => "XOAUTH2",
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `account list`: each account and what it still needs.
pub(super) fn listed(accounts: &[Listed]) -> String {
    let mut out = String::new();
    for Listed {
        address,
        description,
        syncing,
        state,
        syncs,
    } in accounts
    {
        let called = description
            .as_ref()
            .map_or_else(String::new, |name| format!(", called {name}"));
        let waiting = match state {
            Readiness::Local => {
                putln!(
                    out,
                    "{address:<28} kept on this computer; nothing to sync{called}"
                );
                continue;
            }
            Readiness::Ready => "ready",
            Readiness::NotSignedIn => "not signed in",
            Readiness::NoCredential => "no credential stored",
            Readiness::KeyringUnreachable { why } => *why,
        };
        let paused = match syncing {
            mail_core::account::Syncing::On => "",
            mail_core::account::Syncing::Paused => ", paused",
        };
        putln!(out, "{address:<28} {waiting}{paused}{called}");
        if let Some(paths) = syncs {
            putln!(out, "{:<28} syncs {}", "", paths.join(", "));
        }
    }
    if out.is_empty() {
        out.push_str("no accounts. Add one with: mailo account add <address>\n");
    }
    out
}

/// Where an installed-application client id comes from, per issuer.
///
/// Named rather than left as "register an installed application with the issuer", which is a
/// research task standing between someone and their own mail. It is read when the registry at
/// hand has no client for the issuer: one registered against the person's account with the
/// issuer, typed in the environment or recorded in a clients file.
///
/// Deliberately names the durable things — the product, the credential type, the consent
/// requirement — and not a path through a menu, because console navigation is rewritten far more
/// often than any of those.
fn where_to_get_one(issuer: &OAuthIssuer) -> &'static str {
    match issuer {
        OAuthIssuer::Google => concat!(
            "Create one in the Google Cloud console (console.cloud.google.com) as an OAuth ",
            "client ID of application type \"Desktop app\", and download its JSON. While the ",
            "consent screen is still in Testing, the address above has to be listed as a test ",
            "user or the sign-in is refused — that is the step most people miss.\n",
            "\nGoogle issues a client *secret* with that client and will not exchange a code ",
            "without it, PKCE or no PKCE, so set MAILO_OAUTH_CLIENT_SECRET as well. Both are ",
            "in the downloaded JSON, as client_id and client_secret."
        ),
        OAuthIssuer::Microsoft => concat!(
            "Register an application in the Microsoft Entra admin centre (entra.microsoft.com) ",
            "under App registrations, with a redirect URI of type \"Public client/native\". A ",
            "managed tenant may also require an administrator to consent to the scopes below ",
            "before any sign-in succeeds."
        ),
        OAuthIssuer::Named(_) => concat!(
            "It is an issuer of your own: name its sign-in page, token address and client_id under ",
            "[provider.oauth] in providers.toml in mailo's config folder."
        ),
    }
}

/// What to tell someone about to store a password where the host will not take one.
///
/// Advice, not a refusal. A tenant may have re-enabled something, an app password may exist, and
/// the user knows their own account better than a table does, so this explains and proceeds.
fn password_warning_words(warning: PasswordWarning) -> &'static str {
    match warning {
        PasswordWarning::Microsoft365 => {
            "Microsoft 365 turned off password authentication for IMAP, POP and SMTP, so a \
             password is rejected however it's stored. These mailboxes need OAuth, which isn't \
             supported yet."
        }
        PasswordWarning::Google => {
            "Google stopped accepting account passwords for IMAP and SMTP. An App Password (which \
             needs two-factor authentication switched on) still works here; the account's own \
             password won't."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{asking, remove};
    use crate::cli::Consent;
    use mail_core::Store;
    use mail_core::fixtures::seed::{self, Table};
    use mail_domain::presets;

    const ADDRESS: &str = "me@nowhere.example";

    async fn accounts(store: &Store) -> u64 {
        seed::count(store, Table::Account).await
    }

    #[tokio::test]
    async fn without_yes_nothing_is_removed_and_with_it_the_account_goes() {
        let (_dir, store) = seed::open().await;
        let manual = presets::Manual {
            imap: mail_domain::Endpoint {
                host: "imap.nowhere.example".to_owned(),
                port: 993,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: "smtp.nowhere.example".to_owned(),
                port: 465,
                tls: mail_domain::Tls::Implicit,
            },
            login: None,
        };
        let preset = presets::manual(ADDRESS, &manual, jiff::Timestamp::now());
        seed::add_planned(
            &store,
            &mail_domain::id::new_account_id(),
            &preset.plan,
            None,
        )
        .await;
        let store = std::sync::Arc::new(store);
        let mail = mail_os::process::mail(&store, None).with_vault(mail_core::Vault::in_memory());

        let asked = remove(&mail, ADDRESS, Consent::Ask).await.unwrap_err();
        assert!(asked.contains("Nothing was removed"), "{asked}");
        assert!(asked.contains("its 0 messages"), "{asked}");
        assert_eq!(accounts(&store).await, 1);

        let said = remove(&mail, ADDRESS, Consent::Given).await.unwrap();
        assert!(said.starts_with("removed me@nowhere.example"), "{said}");
        assert_eq!(accounts(&store).await, 0);

        let again = remove(&mail, ADDRESS, Consent::Given).await.unwrap_err();
        assert!(again.contains("no account for"), "{again}");
    }

    #[test]
    fn asking_names_the_mail_the_copy_on_the_server_and_what_is_unsent() {
        // (held, unsent, only copy, words it has, words it lacks)
        let cases = [
            (1, 0, false, "its 1 message on this computer", "only copy"),
            (12, 0, false, "isn't deleted", "unsent"),
            (12, 0, true, "may be the only copy", "isn't deleted"),
            (
                12,
                1,
                false,
                "1 draft or unsent message is removed too.",
                "only copy",
            ),
            (
                12,
                3,
                true,
                "3 drafts or unsent messages are removed too.",
                "isn't deleted",
            ),
        ];
        for (held, unsent, only_copy, has, lacks) in cases {
            let said = asking("me@example.test", held, unsent, only_copy);
            assert!(said.contains(has), "{said}");
            assert!(!said.contains(lacks), "{said}");
            assert!(said.contains("Nothing was removed"), "{said}");
            assert!(said.contains("--yes"), "{said}");
        }
    }
}

#[cfg(test)]
mod render_tests {
    use super::{added, listed, print_signin};
    use mail_core::account::{Added, Listed, Readiness};
    use mail_domain::{GraphReach, OAuthIssuer, SaslMech};
    use mail_logic::account::{ClientRecord, MicrosoftRoute, Outcome};

    /// The command line's sign-in prompt is byte for byte what `authorize` printed itself before
    /// the address went through `on_url`: scripts that read it keep working.
    #[test]
    fn the_command_line_prints_the_sign_in_address_as_it_always_has() {
        let url = "https://accounts.example.test/o/oauth2/auth?client_id=abc&state=xyz";
        let mut out = Vec::new();
        print_signin(url, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Open this in a browser to sign in:\n\n  \
             https://accounts.example.test/o/oauth2/auth?client_id=abc&state=xyz\n\n\
             Waiting for the redirect…\n"
        );
    }

    fn done(address: &str, updated: bool, outcome: Outcome) -> Added {
        Added {
            address: address.to_owned(),
            account: mail_domain::id::new_account_id(),
            updated,
            outcome,
        }
    }

    #[test]
    fn re_running_says_updated_and_names_the_address() {
        let said = added(&done(
            "someone@example.test",
            true,
            Outcome::PasswordMissing {
                jmap: false,
                login: "someone@example.test".to_owned(),
                sasl: vec![SaslMech::Plain],
            },
        ));
        assert!(
            said.starts_with("updated someone@example.test as "),
            "{said}"
        );
        assert!(!said.contains("UNIQUE constraint"), "{said}");
    }

    #[test]
    fn with_no_client_at_hand_an_oauth_account_says_how_to_supply_one() {
        // Rather than appearing configured and failing at first connect with something less
        // obvious. With no client at hand (a registry without one, or a person who wants their
        // own) the advice is the command to run once they have one.
        let said = added(&done(
            "someone@gmail.com",
            false,
            Outcome::NeedsClientId {
                issuer: OAuthIssuer::Google,
                scopes: vec!["https://mail.google.com/".to_owned()],
                route: MicrosoftRoute::Other,
            },
        ));
        assert!(said.contains("client id"), "{said}");
        assert!(
            said.contains(
                "MAILO_OAUTH_CLIENT_ID=… MAILO_OAUTH_CLIENT_SECRET=… \
                 mailo account add someone@gmail.com"
            ),
            "it should print the command to re-run: {said}"
        );
        // Google issues a secret with every Desktop-app client and refuses the exchange without
        // it. Naming only the client id is what sent the first real sign-in into
        // `invalid_request: client_secret is missing`.
        assert!(
            said.contains("client_secret"),
            "it should say where the secret comes from: {said}"
        );
        assert!(
            said.contains("https://mail.google.com/"),
            "and the scopes: {said}"
        );
    }

    #[test]
    fn a_microsoft_account_keeps_its_flags_in_the_command_to_re_run() {
        for (route, flags) in [
            (MicrosoftRoute::Microsoft, " --microsoft\n"),
            (MicrosoftRoute::Imap, " --microsoft --receive imap\n"),
            (
                MicrosoftRoute::SendThroughGraph,
                " --microsoft --send graph\n",
            ),
            (
                MicrosoftRoute::ReceiveThroughGraph,
                " --microsoft --receive graph\n",
            ),
        ] {
            let said = added(&done(
                "ada@example.test",
                false,
                Outcome::NeedsClientId {
                    issuer: OAuthIssuer::Microsoft,
                    scopes: Vec::new(),
                    route,
                },
            ));
            assert!(
                said.contains(&format!("mailo account add ada@example.test{flags}")),
                "{said}"
            );
            assert!(!said.contains("MAILO_OAUTH_CLIENT_SECRET"), "{said}");
        }
    }

    #[test]
    fn a_password_account_names_the_login_it_resolved() {
        // Some servers log in with a student or staff number, not the address. Getting that
        // wrong is a failed authentication with no explanation, so the CLI says which name it
        // will use.
        let said = added(&done(
            "s1234567@example.edu",
            false,
            Outcome::PasswordMissing {
                jmap: false,
                login: "s1234567".to_owned(),
                sasl: vec![SaslMech::Plain],
            },
        ));
        assert!(
            said.contains("the login name will be \"s1234567\""),
            "{said}"
        );
        assert!(!said.contains("s1234567@example.edu\""), "{said}");
    }

    #[test]
    fn the_issuer_and_the_mechanisms_are_named_as_their_owners_name_them() {
        // Not as Rust spells its enums: `[Plain, XOauth2]` is nothing a person typed or read.
        let said = added(&done(
            "s1234567@example.edu",
            false,
            Outcome::PasswordMissing {
                jmap: false,
                login: "s1234567".to_owned(),
                sasl: vec![SaslMech::Plain, SaslMech::XOauth2],
            },
        ));
        assert!(said.contains("the server offers PLAIN, XOAUTH2."), "{said}");
        let said = added(&done(
            "someone@gmail.com",
            false,
            Outcome::NeedsClientId {
                issuer: OAuthIssuer::Google,
                scopes: vec!["https://mail.google.com/".to_owned(), "openid".to_owned()],
                route: MicrosoftRoute::Other,
            },
        ));
        assert!(said.contains("uses OAuth (Google)"), "{said}");
        assert!(
            said.contains("Scopes it will request: https://mail.google.com/, openid"),
            "{said}"
        );
        assert!(!said.contains('['), "{said}");
    }

    #[test]
    fn a_signed_in_account_says_what_became_of_graph_and_the_client_id() {
        let said = added(&done(
            "ada@example.test",
            false,
            Outcome::SignedIn {
                graph: Some(GraphReach::ReadAndSend),
                client: ClientRecord::Recorded("/home/ada/oauth.json".into()),
            },
        ));
        assert!(
            said.ends_with(
                "reading and sending go through Microsoft Graph\n\
                 signed in; token stored in the keyring, client id in /home/ada/oauth.json\n"
            ),
            "{said}"
        );
        let said = added(&done(
            "ada@example.test",
            false,
            Outcome::SignedIn {
                graph: None,
                client: ClientRecord::NotRecorded,
            },
        ));
        assert!(
            said.ends_with("signed in; token stored in the keyring\n"),
            "{said}"
        );
    }

    #[test]
    fn listing_nothing_explains_how_to_add_one() {
        assert!(listed(&[]).contains("mailo account add"));
    }

    #[test]
    fn the_listing_says_what_each_account_waits_for() {
        let account = |state| Listed {
            address: "ada@example.test".to_owned(),
            description: None,
            syncing: mail_core::account::Syncing::On,
            state,
            syncs: None,
        };
        // An OAuth account must not be told a credential is missing: that reads as "find a
        // password", which is the one thing that will not work.
        assert!(listed(&[account(Readiness::NotSignedIn)]).contains("not signed in"));
        assert!(listed(&[account(Readiness::NoCredential)]).contains("no credential stored"));
        assert_eq!(
            listed(&[Listed {
                syncs: Some(vec!["INBOX".to_owned(), "Sent".to_owned()]),
                ..account(Readiness::Ready)
            }]),
            format!(
                "{:<28} ready\n{:<28} syncs INBOX, Sent\n",
                "ada@example.test", ""
            )
        );
        assert_eq!(
            listed(&[account(Readiness::Local)]),
            format!(
                "{:<28} kept on this computer; nothing to sync\n",
                "ada@example.test"
            )
        );
    }
}
