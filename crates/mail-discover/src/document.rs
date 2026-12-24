//! Reading a mail client configuration document: the `clientConfig` XML format (version 1.1) that
//! a domain serves at `autoconfig.<domain>` or `/.well-known/autoconfig/`, and that the public
//! ISPDB serves for the domains it knows.
//!
//! The document is a stranger's. A server entry this cannot make sense of (no host name, a port
//! that is not a number) is dropped on its own rather than failing the document, because the entry
//! after it may be the good one. A document type declaration is refused outright (roxmltree's
//! default): nothing here needs one, and entity expansion is how an XML answer is made to eat
//! memory.

use crate::servers::{Accept, Server, Servers};
use mail_domain::Tls;
use mail_domain::presets::{issuer_for_server, issuer_named};
use mail_domain::providers::Provider;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use roxmltree::{Document, Node};

/// Where the public ISPDB is served; the domain is appended.
const ISPDB: &str = "https://autoconfig.thunderbird.net/v1.1/";

/// Everything but RFC 3986's unreserved characters.
const RESERVED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The URLs of the documents for an address at `domain`, in the order they are asked: the domain's
/// own `autoconfig` host, its `.well-known` path, then the ISPDB.
///
/// All HTTPS: a document fetched in the clear could name any server at all. The first two carry
/// the address, because some hosts answer per mailbox; the ISPDB is a third party's and is asked
/// for the domain only.
pub(crate) fn urls(domain: &str, address: &str) -> [String; 3] {
    let query = format!("?emailaddress={}", utf8_percent_encode(address, RESERVED));
    [
        format!("https://autoconfig.{domain}/mail/config-v1.1.xml{query}"),
        format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml{query}"),
        ispdb_url(domain),
    ]
}

/// The ISPDB's document for `domain`.
pub(crate) fn ispdb_url(domain: &str) -> String {
    format!("{ISPDB}{domain}")
}

/// What is not a mail client configuration: no XML, or an error page served with `200`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NotAConfiguration;

/// The servers `xml` names for `address`, when it names some that `accept` takes.
///
/// The first of each kind in the publisher's order, implicit TLS before STARTTLS, that has a
/// sign-in this client can do: a password, or OAuth2 when an issuer mailo reads mail through is
/// the document's.
pub(crate) fn servers(
    xml: &str,
    address: &str,
    accept: Accept,
) -> Result<Option<Servers>, NotAConfiguration> {
    let document = Document::parse(xml).map_err(|_| NotAConfiguration)?;
    let root = document.root_element();
    if root.tag_name().name() != "clientConfig" {
        return Err(NotAConfiguration);
    }
    // The format allows one provider and every publisher writes one.
    let provider = children(root, "emailProvider")
        .next()
        .ok_or(NotAConfiguration)?;
    let entries = |tag| {
        children(provider, tag)
            .filter_map(|node| entry(node, address))
            .collect::<Vec<_>>()
    };
    let (incoming, outgoing) = (entries("incomingServer"), entries("outgoingServer"));
    let issuer = issuer(root, incoming.iter().chain(&outgoing));
    let pick = |entries: &[Entry], kind: &str| {
        accept.socket_order().iter().find_map(|tls| {
            entries
                .iter()
                .find(|entry| {
                    entry.kind == kind
                        && entry.server.at.tls == *tls
                        && (entry.password || (entry.oauth && issuer.is_some()))
                })
                .map(|entry| entry.server.clone())
        })
    };
    Ok(Servers::of(
        pick(&incoming, "imap"),
        pick(&incoming, "pop3"),
        pick(&outgoing, "smtp"),
        issuer,
    ))
}

/// The issuer the document's OAuth2 leads to: the one its `<oAuth2><issuer>` names, else the one
/// whose tokens a server that lists OAuth2 takes. `None` when no server lists it, or only
/// somebody else's do.
fn issuer<'a>(
    root: Node<'_, '_>,
    entries: impl Iterator<Item = &'a Entry>,
) -> Option<&'static Provider> {
    let mut taking = entries.filter(|entry| entry.oauth).peekable();
    taking.peek()?;
    children(root, "oAuth2")
        .next()
        .and_then(|oauth| child_text(oauth, "issuer"))
        .and_then(|host| issuer_named(&host))
        .or_else(|| taking.find_map(|entry| issuer_for_server(&entry.server.at.host)))
}

/// One server entry, its placeholders filled in.
struct Entry {
    /// Its `type`, in lower case. One this client does not speak (`exchange`) matches nothing.
    kind: String,
    server: Server,
    /// Whether it takes a password: `PLAIN` or `LOGIN`, which over TLS is not in the clear.
    password: bool,
    oauth: bool,
}

/// `None` when the entry names no usable host, port or security.
fn entry(node: Node<'_, '_>, address: &str) -> Option<Entry> {
    let host = crate::host::host(&filled(&child_text(node, "hostname")?, address))?;
    // a port that is no number is no server
    let port = child_text(node, "port")?.parse().ok().filter(|p| *p != 0)?;
    // A missing `socketType` is the format's default, no TLS, and this client signs in over none.
    let tls = match child_text(node, "socketType")?
        .to_ascii_lowercase()
        .as_str()
    {
        // `TLS` is not the format's word, but publishers write it for the same thing.
        "ssl" | "tls" => Tls::Implicit,
        "starttls" => Tls::StartTlsRequired,
        _ => return None,
    };
    let login = child_text(node, "username")
        .filter(|name| !name.is_empty())
        .map_or_else(|| address.to_owned(), |name| filled(&name, address));
    let ways: Vec<String> = children(node, "authentication")
        .map(|way| text(way).to_ascii_lowercase())
        .collect();
    let lists = |names: &[&str]| ways.iter().any(|way| names.contains(&way.as_str()));
    Some(Entry {
        // an entry with no type is none this client speaks
        kind: node.attribute("type").unwrap_or_default().to_lowercase(),
        server: Server::new(host, port, tls, login),
        // No `authentication` element is the format's default, a password.
        password: ways.is_empty() || lists(&["password-cleartext", "plain"]),
        oauth: lists(&["oauth2"]),
    })
}

/// `raw` with the format's address placeholders filled in.
fn filled(raw: &str, address: &str) -> String {
    let (local, domain) = address.rsplit_once('@').unwrap_or((address, ""));
    raw.replace("%EMAILADDRESS%", address)
        .replace("%EMAILLOCALPART%", local)
        .replace("%EMAILDOMAIN%", domain)
}

/// Element children named `name`, whatever their namespace: the format has none, and a publisher
/// that adds a default namespace still means the same elements.
fn children<'a, 'input: 'a>(
    node: Node<'a, 'input>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children()
        .filter(move |n| n.is_element() && n.tag_name().name() == name)
}

fn child_text(node: Node<'_, '_>, name: &'static str) -> Option<String> {
    children(node, name).next().map(text)
}

/// An element's text, trimmed: publishers indent their documents.
fn text(node: Node<'_, '_>) -> String {
    // an element with no text has the empty one
    node.text().unwrap_or_default().trim().to_owned()
}

#[cfg(test)]
mod tests;
