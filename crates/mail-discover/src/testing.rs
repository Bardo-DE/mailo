//! What an address comes to, for every domain the provider table lists and for a spread of real
//! ones, and documents to read.
//!
//! `testdata/outcomes.txt` is the answer mailo gives, one line an address: which source gave it,
//! both servers with their security, and the sign-in.

use crate::{Failed, Found, Gap};
use mail_domain::{AuthPlan, Endpoint, HttpAuth, Incoming, OAuthIssuer, Outgoing, Tls, Username};

const OUTCOMES: &str = include_str!("testdata/outcomes.txt");

fn endpoint(at: &Endpoint) -> String {
    let tls = match at.tls {
        Tls::Implicit => "tls",
        Tls::StartTlsRequired => "starttls",
        Tls::Plaintext => "plaintext",
    };
    format!("{}:{} {tls}", at.host, at.port)
}

/// An answer as `testdata/outcomes.txt` writes it.
pub fn written(answer: &Result<Found, Failed>) -> String {
    let found = match answer {
        Ok(found) => found,
        Err(Failed::NoServers { gap, .. }) => {
            return match gap {
                Gap::Nothing => "none".to_owned(),
                Gap::StartTlsOnly => "none, starttls only".to_owned(),
                Gap::PersonalMicrosoft => "none, a personal microsoft mailbox".to_owned(),
            };
        }
        Err(Failed::Unreachable { .. }) => return "unreachable".to_owned(),
        Err(Failed::Broken(why)) => panic!("{why}"),
    };
    let plan = &found.preset.plan;
    let incoming = match &plan.incoming {
        Incoming::Imap(at) => format!("imap {}", endpoint(at)),
        Incoming::Pop3 { endpoint: at, .. } => format!("pop3 {}", endpoint(at)),
        Incoming::Graph => "graph".to_owned(),
        Incoming::Jmap { session, auth } => match auth {
            HttpAuth::Basic => format!("jmap {session} basic"),
            HttpAuth::Bearer => format!("jmap {session} bearer"),
        },
        Incoming::Local => "local".to_owned(),
    };
    let outgoing = match &plan.outgoing {
        Outgoing::Smtp(at) => format!("smtp {}", endpoint(at)),
        Outgoing::Graph => "graph".to_owned(),
        Outgoing::Jmap => "jmap".to_owned(),
        Outgoing::Nowhere => "nowhere".to_owned(),
    };
    let auth = match &plan.auth {
        AuthPlan::OAuth { issuer, scopes } => {
            let issuer = match issuer {
                OAuthIssuer::Google => "google",
                OAuthIssuer::Microsoft => "microsoft",
            };
            format!("oauth {issuer} {}", scopes.join(" "))
        }
        AuthPlan::Password { username, sasl } => {
            let login = match username {
                Username::SameAsAddress => "address".to_owned(),
                Username::LocalPart => "local part".to_owned(),
                Username::Literal(name) => format!("{name:?}"),
            };
            format!("password as {login} {sasl:?}")
        }
    };
    format!("{} | {incoming} | {outgoing} | {auth}", found.source)
}

/// Each line's address, the mail exchanger its domain is given, if any, and its answer.
pub fn outcomes() -> impl Iterator<Item = (&'static str, Option<&'static str>, &'static str)> {
    OUTCOMES
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (asked, answer) = line.split_once(" => ").expect("an address and its answer");
            match asked.split_once(" at ") {
                Some((address, exchanger)) => (address, Some(exchanger), answer),
                None => (asked, None, answer),
            }
        })
}

/// A configuration document with these servers in it.
pub fn document(servers: &[String]) -> String {
    format!(
        r#"<?xml version="1.0"?>
<clientConfig version="1.1"><emailProvider id="example.test">{}</emailProvider></clientConfig>"#,
        servers.concat()
    )
}

/// One server of a document: outgoing for `smtp`, incoming for any other kind.
pub fn server(
    kind: &str,
    (host, port, socket): (&str, u16, &str),
    user: &str,
    auth: &[&str],
) -> String {
    let side = if kind == "smtp" {
        "outgoingServer"
    } else {
        "incomingServer"
    };
    let auth: String = auth
        .iter()
        .map(|way| format!("<authentication>{way}</authentication>"))
        .collect();
    format!(
        "<{side} type=\"{kind}\"><hostname>{host}</hostname><port>{port}</port>\
         <socketType>{socket}</socketType><username>{user}</username>{auth}</{side}>"
    )
}
