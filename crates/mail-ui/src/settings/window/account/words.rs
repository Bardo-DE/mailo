//! What an account's page says: the account's servers and sign-in as rows, what Remove takes
//! with it, and why a removal did not happen. Pure, so each is a table test.

use mail_core::client::Storage;
use mail_core::client::account::RemoveError;
use mail_domain::{
    AccountPlan, AuthPlan, Endpoint, HttpAuth, Incoming, OAuthIssuer, Outgoing, Tls,
};
use mail_logic::offline::{Remove, may_be_only_copy};
use mail_ui_kit::files::work::messages;
use mail_ui_model::copy;
use mail_ui_model::copy::controls::REMOVE;
use mail_ui_model::copy::fields::account as row;
use mail_ui_model::copy::status::account as said;

/// What the Status row says while an account waits for the person.
pub const WAITING: &str = said::WAITING;

/// One row of the page's settings: what it is, and how the account has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub label: &'static str,
    pub value: String,
}

fn line(label: &'static str, value: impl Into<String>) -> Line {
    Line {
        label,
        value: value.into(),
    }
}

fn security(tls: Tls) -> &'static str {
    match tls {
        Tls::Implicit => said::TLS,
        Tls::StartTlsRequired => said::STARTTLS,
        Tls::Plaintext => said::NOT_ENCRYPTED,
    }
}

fn server(protocol: &str, host: &str, port: u16, tls: Tls) -> String {
    said::server(protocol, host, port, security(tls))
}

fn issuer(issuer: &OAuthIssuer) -> &str {
    match issuer {
        OAuthIssuer::Google => said::GOOGLE,
        OAuthIssuer::Microsoft => said::MICROSOFT,
        OAuthIssuer::Named(name) => name.as_str(),
    }
}

/// The account's settings as the page lists them, in order: receiving, what POP3 does with what
/// it downloads, sending, and signing in. The addresses it sends as are their own group, which
/// edits them (`sends_as`).
pub fn settings(plan: &AccountPlan) -> Vec<Line> {
    let mut lines = Vec::new();
    let token = match &plan.incoming {
        Incoming::Imap(Endpoint { host, port, tls }) => {
            lines.push(line(row::RECEIVING, server("IMAP", host, *port, *tls)));
            false
        }
        // What becomes of the server's copies is the page's Remove from Server, which a pass
        // reads; the plan's `leave` never decided it.
        Incoming::Pop3 {
            endpoint: Endpoint { host, port, tls },
            ..
        } => {
            lines.push(line(row::RECEIVING, server("POP3", host, *port, *tls)));
            false
        }
        Incoming::Graph => {
            lines.push(line(row::RECEIVING, said::GRAPH));
            false
        }
        Incoming::Jmap { session, auth } => {
            lines.push(line(row::RECEIVING, said::jmap(session.as_ref())));
            *auth == HttpAuth::Bearer
        }
        Incoming::Local => {
            lines.push(line(row::RECEIVING, said::KEPT_HERE));
            false
        }
    };
    lines.push(line(
        row::SENDING,
        match &plan.outgoing {
            Outgoing::Smtp(Endpoint { host, port, tls }) => server("SMTP", host, *port, *tls),
            Outgoing::Graph => said::GRAPH.to_owned(),
            Outgoing::Jmap => said::JMAP_SAME_SERVER.to_owned(),
            Outgoing::Nowhere => said::DOES_NOT_SEND.to_owned(),
        },
    ));
    lines.push(line(
        row::SIGNS_IN,
        match (&plan.auth, token) {
            (AuthPlan::OAuth { issuer: by, .. }, _) => said::in_the_browser(issuer(by)),
            (AuthPlan::Password { .. }, true) => said::with_a_token(&plan.username().to_string()),
            (AuthPlan::Password { .. }, false) => {
                said::with_a_password(&plan.username().to_string())
            }
        },
    ));
    lines
}

/// The share of its storage past which an account is said to be nearly full.
const NEARLY_FULL: f64 = 0.9;

/// The Storage row, from what the account's server said it uses.
pub fn storage(storage: &Storage) -> Line {
    let (used, limit) = (
        mail_domain::human_size(storage.used),
        mail_domain::human_size(storage.limit),
    );
    line(
        row::STORAGE,
        if storage.share() >= NEARLY_FULL {
            said::storage_nearly_full(&used, &limit)
        } else {
            said::storage_used(&used, &limit)
        },
    )
}

/// What the confirmation says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    /// The question, which is also the confirmation's accessible name.
    pub title: String,
    /// What goes, what stays.
    pub body: String,
    /// The button that removes.
    pub confirm: &'static str,
}

// What the confirming button says is `REMOVE`, short on purpose: the question's title already
// names the account, and the alert's two buttons share a 260px sheet, where "Remove Account" does
// not fit its button.

/// The confirmation for removing `address`, which holds `held` messages here and `unsent` drafts
/// not sent. Where the account removes mail from its server ([`may_be_only_copy`]), the alert
/// says so rather than that the server's mail stays.
pub fn asking(
    address: &str,
    held: usize,
    unsent: usize,
    incoming: &Incoming,
    remove: Remove,
) -> Asking {
    let mail = messages(held);
    let mut server = if may_be_only_copy(incoming, remove) {
        copy::confirm::SOME_ONLY_COPY.to_owned()
    } else {
        copy::confirm::MAIL_STAYS_ON_SERVER.to_owned()
    };
    if unsent > 0 {
        server = format!("{server} {}", copy::confirm::unsent_removed(unsent));
    }
    Asking {
        title: copy::confirm::remove_account(address),
        body: copy::confirm::remove_account_body(&mail, &server),
        confirm: REMOVE,
    }
}

/// Why nothing was removed, as the page says it.
pub fn refused(error: &RemoveError) -> String {
    match error {
        RemoveError::Unknown => copy::errors::ACCOUNT_ALREADY_GONE.to_owned(),
        RemoveError::Local => copy::errors::LOCAL_NOT_REMOVABLE.to_owned(),
        RemoveError::Keyring(_) => copy::errors::KEYRING_WOULD_NOT_FORGET.to_owned(),
        RemoveError::Sending => copy::errors::STILL_SENDING.to_owned(),
        RemoveError::Store(why) => copy::errors::nothing_removed(why),
    }
}

#[cfg(test)]
#[path = "words_tests.rs"]
mod tests;
