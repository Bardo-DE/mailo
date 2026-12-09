//! Discovery at the terminal: the question put to a person before an account is added at a server
//! that was only found, and `account discover`.
//!
//! The lookup is [`mail_core::discover`]'s. This is the part between the answer and the command:
//! showing what was found, where it came from, and getting a yes before any of it is used,
//! because a configuration from a DNS record or a database is a guess, and a wrong guess sends a
//! password to a host the user never named.
//!
//! The rule for asking, in [`next`]: `--yes` proceeds; a terminal is asked, and anything but a
//! yes is a no; anywhere else — a script, a pipe — the finding is printed and the command fails,
//! since there is nobody to ask and silence is not consent.

use super::{Command, Consent};
use mail_accounts::discover::{Failed, Found, Gap};
use mail_domain::presets::Preset;
use mail_domain::{AuthPlan, Endpoint, Incoming, OAuthIssuer, Outgoing, Tls, Username};
use mail_logic::account::Setup;
use std::fmt::Write as _;

/// What was found, for the user to judge.
pub fn describe(address: &str, origin: &str, found: &Preset) -> String {
    let plan = &found.plan;
    let mut out = format!("for {address}, {origin}:\n");
    let incoming = match &plan.incoming {
        Incoming::Imap(Endpoint { host, port, tls }) => {
            format!("IMAP {host}:{port}, {}", tls_said(*tls))
        }
        Incoming::Pop3 {
            endpoint: Endpoint { host, port, tls },
            ..
        } => format!(
            "POP3 {host}:{port}, {} (mail is left on the server)",
            tls_said(*tls)
        ),
        Incoming::Local => "none".to_owned(),
        Incoming::Graph => "Microsoft Graph".to_owned(),
        Incoming::Jmap { session, auth } => format!(
            "JMAP at {session}, {}",
            match auth {
                mail_domain::HttpAuth::Basic => "signing in with a password",
                mail_domain::HttpAuth::Bearer => "signing in with a token",
            }
        ),
    };
    let outgoing = match &plan.outgoing {
        Outgoing::Smtp(Endpoint { host, port, tls }) => {
            format!("SMTP {host}:{port}, {}", tls_said(*tls))
        }
        Outgoing::Graph => "Microsoft Graph".to_owned(),
        Outgoing::Jmap => "JMAP submission, on the same server".to_owned(),
        Outgoing::Nowhere => "none".to_owned(),
    };
    let sign_in = match &plan.auth {
        AuthPlan::Password { username, .. } => format!(
            "a password, logging in as {:?}{}",
            username.resolve(address),
            match username {
                Username::SameAsAddress => " (the whole address)",
                Username::LocalPart => " (the part before the @)",
                Username::Literal(_) => "",
            }
        ),
        AuthPlan::OAuth { issuer, .. } => format!(
            "OAuth, signing in with {} in a browser; no password is stored",
            issuer_named(*issuer)
        ),
    };
    let _ = writeln!(out, "  incoming  {incoming}");
    let _ = writeln!(out, "  outgoing  {outgoing}");
    let _ = writeln!(out, "  sign-in   {sign_in}");
    out
}

/// The issuer a sign-in goes through, by the name its own page gives it.
pub(super) fn issuer_named(issuer: OAuthIssuer) -> &'static str {
    match issuer {
        OAuthIssuer::Google => "Google",
        OAuthIssuer::Microsoft => "Microsoft",
    }
}

fn tls_said(tls: Tls) -> &'static str {
    match tls {
        Tls::Implicit => "TLS from the first byte",
        Tls::StartTlsRequired => "STARTTLS, required",
        Tls::Plaintext => "no TLS",
    }
}

/// What to say at a terminal when no servers were found: why, and the way to configure the account
/// by hand.
pub fn failed(failure: &Failed) -> String {
    let (address, why, gap) = match failure {
        Failed::Broken(why) => return why.clone(),
        Failed::NoServers {
            address,
            gap,
            tried,
        } => (address, tried, *gap),
        Failed::Unreachable { address, why, .. } => (address, why, Gap::Nothing),
    };
    let mut out = format!("could not find servers for {address}: {why}\n");
    match gap {
        Gap::PersonalMicrosoft => return out,
        Gap::StartTlsOnly => out.push_str(
            "\nThis domain's servers use STARTTLS, which mailo doesn't: anyone on the path can \
             strip the upgrade and read the password. Ask the provider for IMAP on port 993 \
             (or POP3 on 995) and submission on port 465, then name them:\n",
        ),
        Gap::Nothing => out.push_str("\nName the servers yourself:\n"),
    }
    let _ = write!(
        out,
        "\n  mailo account add {address} --imap HOST[:993] --smtp HOST[:465] [--login NAME]\n\
         \nor --pop3 HOST[:995] in place of --imap for a POP3-only server."
    );
    out
}

/// The servers of `address`, looked up over the network, or what to tell the person when there are
/// none. The `lookup` of [`show`] and [`before_add`].
pub fn lookup(address: &str) -> Result<Found, String> {
    use mail_accounts::discover::offer::Looked;
    match mail_os::process::block_on(mail_core::discover::resolve(
        address,
        jiff::Timestamp::now(),
    )) {
        Looked::Found(found) => Ok(*found),
        Looked::Jmap(session) => Err(format!(
            "could not find IMAP or POP3 servers for {address}, but there is a JMAP server at \
             {session}; add the account there with:\n\n  mailo account add {address} --jmap {session}"
        )),
        Looked::Ask(why) | Looked::PersonalMicrosoft(why) | Looked::Unreachable(why) => {
            Err(failed(&why))
        }
    }
}

/// Whether anyone can be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    /// Standard input is a terminal: a person can answer.
    Interactive,
    /// A pipe, a file, a script.
    Not,
}

impl Terminal {
    /// This process's standard input.
    pub fn of_stdin() -> Terminal {
        use std::io::IsTerminal as _;
        if std::io::stdin().is_terminal() {
            Terminal::Interactive
        } else {
            Terminal::Not
        }
    }
}

/// What to do with a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Use it.
    Proceed,
    /// Show it and ask.
    Ask,
    /// Show it and stop: nobody said yes and nobody can be asked.
    Refuse,
}

/// The rule for asking.
pub fn next(consent: Consent, terminal: Terminal) -> Next {
    match (consent, terminal) {
        (Consent::Given, _) => Next::Proceed,
        (Consent::Ask, Terminal::Interactive) => Next::Ask,
        (Consent::Ask, Terminal::Not) => Next::Refuse,
    }
}

/// Whether a typed answer is a yes. Only `y` or `yes`, in any case: the default is no.
pub fn accepted(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// The address to look up, when `command` is an `account add` that needs discovery: no servers
/// named, not `--microsoft`, and a domain the preset table does not cover.
pub fn needed(command: &Command) -> Option<String> {
    let Command::AccountAdd {
        address,
        manual: None,
        microsoft: false,
        ..
    } = command
    else {
        return None;
    };
    // Lowercased the way `account::add` stores it, so what is shown is what is saved.
    let address = address.to_lowercase();
    mail_accounts::discover::known(&address, jiff::Timestamp::now())
        .is_none()
        .then_some(address)
}

/// `account add` with discovery in front of it.
///
/// `lookup` finds the servers and `ask` puts a question to the person and returns their answer
/// (`None` when there is none to read); both are parameters so the rule can be tested without a
/// network or a terminal. `say` prints as it goes, because the finding must be on screen before
/// the question is. Returns the command to run: the same `account add`, with the servers
/// filled in.
pub fn before_add(
    command: Command,
    lookup: impl FnOnce(&str) -> Result<Found, String>,
    terminal: Terminal,
    mut say: impl FnMut(&str),
    ask: impl FnOnce(&str) -> Option<String>,
) -> Result<Command, String> {
    let Some(address) = needed(&command) else {
        return Ok(command);
    };
    let Command::AccountAdd {
        microsoft,
        graph,
        receive,
        consent,
        ..
    } = command
    else {
        return Ok(command);
    };
    say(&format!("looking up the servers for {address}…\n"));
    let found = lookup(&address)?;
    let shown = describe(&address, &found.source.to_string(), &found.preset);
    match next(consent, terminal) {
        Next::Proceed => say(&shown),
        Next::Ask => {
            say(&shown);
            let answer = ask("Use these servers? [y/N] ");
            if !answer.as_deref().is_some_and(accepted) {
                return Err("not added; nothing was sent anywhere".to_owned());
            }
        }
        Next::Refuse => {
            return Err(format!(
                "{shown}\nnot added: no terminal to confirm these servers. Check them, \
                 then re-run with --yes:\n\n  mailo account add {address} --yes"
            ));
        }
    }
    Ok(Command::AccountAdd {
        address,
        manual: Some(Setup::Discovered(Box::new(found.preset))),
        microsoft,
        graph,
        receive,
        consent,
    })
}

/// `account discover`: what would be used, and from where. Adds nothing.
pub fn show(
    address: &str,
    lookup: impl FnOnce(&str) -> Result<Found, String>,
) -> Result<String, String> {
    let address = address.to_lowercase();
    if let Some(preset) = mail_accounts::discover::known(&address, jiff::Timestamp::now()) {
        return Ok(describe(&address, "from the built-in table", &preset));
    }
    let found = lookup(&address)?;
    Ok(describe(&address, &found.source.to_string(), &found.preset))
}

/// Fill in the session URL of a `--jmap` account that named none.
///
/// `find` follows `https://<domain>/.well-known/jmap` to wherever it leads, sending nothing but
/// the request; the answer is shown, and a password goes there only after a yes (or `--yes`).
/// Any other command passes through untouched.
pub fn before_add_jmap(
    command: Command,
    find: impl FnOnce(&str) -> Result<String, String>,
    terminal: Terminal,
    mut say: impl FnMut(&str),
    ask: impl FnOnce(&str) -> Option<String>,
) -> Result<Command, String> {
    let Command::AccountAdd {
        address,
        manual:
            Some(Setup::Jmap {
                session: None,
                login,
                auth,
            }),
        microsoft,
        graph,
        receive,
        consent,
    } = command
    else {
        return Ok(command);
    };
    let address = address.to_lowercase();
    let url = mail_domain::presets::well_known(&address)
        .ok_or_else(|| format!("{address:?} has no domain to look for a JMAP server on"))?;
    say(&format!("looking for a JMAP session at {url}…\n"));
    let found = find(&url).map_err(|why| {
        format!(
            "{why}\n\nName the session URL yourself:\n\n  \
             mailo account add {address} --jmap https://jmap.example.com/.well-known/jmap"
        )
    })?;
    let shown = format!(
        "for {address}, from {url}:\n  JMAP session at {found}\n  sign-in   {}\n",
        match auth {
            mail_domain::HttpAuth::Bearer => "a bearer token",
            // The command line decides on a token only when it adds the account.
            mail_domain::HttpAuth::Basic => {
                "a password (HTTP Basic), or the bearer token in MAILO_JMAP_TOKEN if set"
            }
        }
    );
    match next(consent, terminal) {
        Next::Proceed => say(&shown),
        Next::Ask => {
            say(&shown);
            let answer = ask("Use this server? [y/N] ");
            if !answer.as_deref().is_some_and(accepted) {
                return Err("not added; nothing was sent anywhere".to_owned());
            }
        }
        Next::Refuse => {
            return Err(format!(
                "{shown}\nnot added: no terminal to confirm this server. Check it, \
                 then re-run with --yes:\n\n  \
                 mailo account add {address} --jmap --yes"
            ));
        }
    }
    Ok(Command::AccountAdd {
        address,
        manual: Some(Setup::Jmap {
            session: Some(found),
            login,
            auth,
        }),
        microsoft,
        graph,
        receive,
        consent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_accounts::discover::Source;

    pub(super) fn now() -> jiff::Timestamp {
        "2026-09-24T12:00:00Z".parse().unwrap()
    }

    fn add(address: &str, consent: Consent) -> Command {
        Command::AccountAdd {
            address: address.to_owned(),
            manual: None,
            microsoft: false,
            graph: false,
            receive: mail_core::account::Receive::Imap,
            consent,
        }
    }

    fn found(address: &str) -> Found {
        Found {
            source: Source::Autoconfig,
            preset: mail_domain::presets::manual(
                address,
                &mail_domain::presets::Manual {
                    imap: mail_domain::Endpoint {
                        host: "imap.example.test".to_owned(),
                        port: 993,
                        tls: mail_domain::Tls::Implicit,
                    },
                    smtp: mail_domain::Endpoint {
                        host: "smtp.example.test".to_owned(),
                        port: 465,
                        tls: mail_domain::Tls::Implicit,
                    },
                    login: None,
                },
                now(),
            ),
        }
    }

    /// Runs `before_add` with a lookup that answers `found` and a person who answers `answer`.
    fn run(
        command: Command,
        terminal: Terminal,
        answer: Option<&str>,
    ) -> (Result<Command, String>, String, bool) {
        let mut said = String::new();
        let mut asked = false;
        let result = before_add(
            command,
            |address| Ok(found(address)),
            terminal,
            |text| said.push_str(text),
            |_| {
                asked = true;
                answer.map(str::to_owned)
            },
        );
        (result, said, asked)
    }

    #[test]
    fn yes_and_discover_parse() {
        let args = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert!(matches!(
            crate::parse(&args("account add me@example.test --yes")).unwrap(),
            Command::AccountAdd {
                consent: Consent::Given,
                manual: None,
                ..
            }
        ));
        assert!(matches!(
            crate::parse(&args("account add me@example.test")).unwrap(),
            Command::AccountAdd {
                consent: Consent::Ask,
                ..
            }
        ));
        assert_eq!(
            crate::parse(&args("account discover me@example.test")).unwrap(),
            Command::AccountDiscover {
                address: "me@example.test".to_owned()
            }
        );
        assert!(crate::parse(&args("account discover")).is_err());
    }

    #[test]
    fn the_rule_for_asking() {
        let table = [
            (Consent::Given, Terminal::Interactive, Next::Proceed),
            (Consent::Given, Terminal::Not, Next::Proceed),
            (Consent::Ask, Terminal::Interactive, Next::Ask),
            (Consent::Ask, Terminal::Not, Next::Refuse),
        ];
        for (consent, terminal, want) in table {
            assert_eq!(next(consent, terminal), want, "{consent:?} {terminal:?}");
        }
    }

    #[test]
    fn only_a_yes_is_a_yes() {
        for yes in ["y", "Y", "yes", " YES\n"] {
            assert!(accepted(yes), "{yes:?}");
        }
        for no in ["", "\n", "n", "no", "yeah", "sure", "y es"] {
            assert!(!accepted(no), "{no:?}");
        }
    }

    #[test]
    fn without_a_terminal_or_yes_nothing_is_added_and_the_finding_is_shown() {
        let (result, _, asked) = run(add("me@example.test", Consent::Ask), Terminal::Not, None);
        let err = result.unwrap_err();
        assert!(!asked);
        assert!(err.contains("imap.example.test:993"), "{err}");
        assert!(err.contains("from autoconfig"), "{err}");
        assert!(err.contains("--yes"), "{err}");
    }

    #[test]
    fn yes_accepts_what_was_found_and_shows_it() {
        let (result, said, asked) =
            run(add("Me@Example.test", Consent::Given), Terminal::Not, None);
        assert!(!asked);
        assert!(said.contains("smtp.example.test:465"), "{said}");
        let Command::AccountAdd {
            address,
            manual: Some(Setup::Discovered(preset)),
            ..
        } = result.unwrap()
        else {
            panic!("the servers were not filled in")
        };
        assert_eq!(
            address, "me@example.test",
            "lowercased as it will be stored"
        );
        assert_eq!(preset.plan.address, "me@example.test");
    }

    #[test]
    fn a_terminal_is_asked_and_the_default_is_no() {
        let (result, said, asked) = run(
            add("me@example.test", Consent::Ask),
            Terminal::Interactive,
            Some(""),
        );
        assert!(asked);
        assert!(
            said.contains("imap.example.test"),
            "shown before asking: {said}"
        );
        assert!(result.is_err());
        let (result, _, _) = run(
            add("me@example.test", Consent::Ask),
            Terminal::Interactive,
            None,
        );
        assert!(result.is_err(), "no answer at all is a no");
        let (result, _, _) = run(
            add("me@example.test", Consent::Ask),
            Terminal::Interactive,
            Some("y\n"),
        );
        assert!(matches!(
            result.unwrap(),
            Command::AccountAdd {
                manual: Some(Setup::Discovered(_)),
                ..
            }
        ));
    }

    #[test]
    fn named_servers_and_known_domains_are_not_looked_up() {
        let looked = std::cell::Cell::new(false);
        for command in [
            add("me@gmail.com", Consent::Ask),
            Command::AccountAdd {
                address: "me@firm.example".to_owned(),
                manual: None,
                microsoft: true,
                graph: false,
                receive: mail_core::account::Receive::Imap,
                consent: Consent::Ask,
            },
        ] {
            let same = command.clone();
            let out = before_add(
                command,
                |_| {
                    looked.set(true);
                    Err("looked".to_owned())
                },
                Terminal::Not,
                |_| {},
                |_| None,
            )
            .unwrap();
            assert_eq!(out, same);
        }
        assert!(!looked.get());
    }
}

#[cfg(test)]
mod jmap_tests {
    use super::*;
    use mail_accounts::discover::Source;

    fn add(consent: Consent) -> Command {
        Command::AccountAdd {
            address: "Me@Example.com".to_owned(),
            manual: Some(Setup::Jmap {
                session: None,
                login: None,
                auth: mail_domain::HttpAuth::Basic,
            }),
            microsoft: false,
            graph: false,
            receive: mail_core::account::Receive::Imap,
            consent,
        }
    }

    fn session_of(command: &Command) -> Option<String> {
        match command {
            Command::AccountAdd {
                manual: Some(Setup::Jmap { session, .. }),
                ..
            } => session.clone(),
            _ => None,
        }
    }

    #[test]
    fn the_well_known_url_is_followed_and_what_it_found_is_used_after_a_yes() {
        let mut asked_about = String::new();
        let command = before_add_jmap(
            add(Consent::Ask),
            |url| {
                assert_eq!(url, "https://example.com/.well-known/jmap");
                Ok("https://jmap.example.net/session".to_owned())
            },
            Terminal::Interactive,
            |text| asked_about.push_str(text),
            |_| Some("yes\n".to_owned()),
        )
        .unwrap();
        assert!(
            asked_about.contains("https://jmap.example.net/session"),
            "{asked_about}"
        );
        assert_eq!(
            session_of(&command).as_deref(),
            Some("https://jmap.example.net/session")
        );
    }

    #[test]
    fn anything_but_a_yes_adds_nothing_and_nobody_to_ask_is_a_no() {
        let found = |_: &str| Ok("https://jmap.example.net/session".to_owned());
        let no = before_add_jmap(
            add(Consent::Ask),
            found,
            Terminal::Interactive,
            |_| {},
            |_| Some("\n".to_owned()),
        );
        assert!(no.is_err());
        let script = before_add_jmap(add(Consent::Ask), found, Terminal::Not, |_| {}, |_| None);
        assert!(script.unwrap_err().contains("--yes"));
        let given = before_add_jmap(add(Consent::Given), found, Terminal::Not, |_| {}, |_| None);
        assert!(session_of(&given.unwrap()).is_some());
    }

    #[test]
    fn a_named_url_is_not_looked_up() {
        let named = Command::AccountAdd {
            address: "me@example.com".to_owned(),
            manual: Some(Setup::Jmap {
                session: Some("https://jmap.example.com/s".to_owned()),
                login: None,
                auth: mail_domain::HttpAuth::Basic,
            }),
            microsoft: false,
            graph: false,
            receive: mail_core::account::Receive::Imap,
            consent: Consent::Ask,
        };
        let out = before_add_jmap(
            named.clone(),
            |_| panic!("looked up a URL the user named"),
            Terminal::Not,
            |_| {},
            |_| None,
        )
        .unwrap();
        assert_eq!(out, named);
    }

    #[test]
    fn a_pop3_server_is_named_with_its_port() {
        let preset = mail_domain::presets::manual_pop3(
            "me@example.test",
            &mail_domain::presets::ManualPop3 {
                pop3: mail_domain::Endpoint {
                    host: "pop.example.test".to_owned(),
                    port: 995,
                    tls: mail_domain::Tls::Implicit,
                },
                smtp: mail_domain::Endpoint {
                    host: "smtp.example.test".to_owned(),
                    port: 465,
                    tls: mail_domain::Tls::Implicit,
                },
                login: None,
            },
        );
        let text = describe("me@example.test", &Source::Autoconfig.to_string(), &preset);
        assert!(text.contains("POP3 pop.example.test:995"), "{text}");
    }

    fn no_servers(gap: Gap, tried: &str) -> Failed {
        Failed::NoServers {
            address: "me@example.test".to_owned(),
            gap,
            tried: tried.to_owned(),
        }
    }

    /// A personal Microsoft mailbox no longer takes a password, so it is not told to name servers.
    #[test]
    fn a_personal_microsoft_mailbox_is_not_told_to_name_servers() {
        let said = failed(&no_servers(
            Gap::PersonalMicrosoft,
            "this is a personal mailbox",
        ));
        assert_eq!(
            said,
            "could not find servers for me@example.test: this is a personal mailbox\n"
        );
        assert!(!said.contains("mailo account add"), "{said}");
    }

    #[test]
    fn a_starttls_only_domain_is_told_how_to_configure_it_by_hand() {
        let said = failed(&no_servers(
            Gap::StartTlsOnly,
            "the servers offered use only STARTTLS or no TLS: imap.example.test:143",
        ));
        assert!(said.contains("STARTTLS"), "{said}");
        assert!(said.contains("imap.example.test:143"), "{said}");
        assert!(said.contains("--imap HOST[:993]"), "{said}");
    }

    #[test]
    fn a_miss_is_told_unchanged_at_the_terminal() {
        assert_eq!(
            failed(&no_servers(Gap::Nothing, "nothing")),
            "could not find servers for me@example.test: nothing\n\nName the servers \
             yourself:\n\n  mailo account add me@example.test --imap HOST[:993] --smtp \
             HOST[:465] [--login NAME]\n\nor --pop3 HOST[:995] in place of --imap for a \
             POP3-only server."
        );
        assert_eq!(
            failed(&Failed::Broken("no runtime".to_owned())),
            "no runtime"
        );
    }
}
