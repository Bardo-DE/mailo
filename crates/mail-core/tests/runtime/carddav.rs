//! CardDAV against a server in this process.
//!
//! No network. The "server" is a `TcpListener` behind TLS with the certificate `mail_net::testing::tls`
//! serves, at `dav.test`, and the client is told to trust it and to resolve that name to the
//! listener. It keeps an address book in memory and answers the requests RFC 6352,
//! RFC 6578 and RFC 6764 describe — well-known redirect, principal, home set, `sync-collection`
//! with tokens, `addressbook-multiget` and an etag `PROPFIND` — from that book, so a test can
//! change a card between syncs and watch the change arrive.

use mail_auth::{Credential, Held, SecretText};
use mail_backends::carddav::{CardDavFailure, Dav};
use mail_backends::{Books, How, Login};
use mail_core::Store;
use mail_core::contacts::{merge, people, sources};
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::RuntimeError;
use mail_core::runtime::books;
use mail_domain::id::account_id_from_uuid;
use mail_domain::pim::vcard::{Details, details_of, parse};
use mail_domain::{HttpAuth, Retry, Retryable};
use mail_net::testing::tls::{header, read_request, reply, root, serve_tls};
use mail_store::contact::{
    self, AddressBook, Card, CardId, Contact, Edit, Group, GroupId, Home, Origin, Source,
    SourceKind,
};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use url::Url;

const HOST: &str = "dav.test";
/// `Basic` for `ada:secret`.
const GOOD: &str = "Basic YWRhOnNlY3JldA==";

const BOOK: &str = "/home/ada/contacts/";

/// What the fake server holds, and how it behaves.
#[derive(Debug, Default)]
struct Server {
    /// Card path to (etag, vCard).
    cards: BTreeMap<String, (String, String)>,
    /// Every change, in order, as (path, present?). A sync token is an index into this.
    log: Vec<(String, bool)>,
    /// Refuse `sync-collection`, like a server without RFC 6578.
    no_sync: bool,
    /// Requests seen, as `METHOD path`.
    seen: Vec<String>,
    /// The `Authorization` header of every request.
    auth: Vec<Option<String>>,
    /// The `If-Match` header of the request being answered.
    if_match: Option<String>,
    /// The `If-None-Match` header of the request being answered.
    if_none_match: Option<String>,
    /// Every `DELETE`: its path and its `If-Match`.
    deletes: Vec<(String, Option<String>)>,
    /// Every `PUT`: its path, its `If-Match`, its body.
    puts: Vec<(String, Option<String>, String)>,
    /// Answer every `PUT` `412`, as a server does whose card changed after the listing.
    stale_on_put: bool,
    /// Answer a sync from nothing with only the first card, a `507` for the book and a token to
    /// go on from (RFC 6578 §3.6).
    truncate_first: bool,
    /// Answer every `PUT` `403`, as a read-only book does.
    read_only: bool,
    /// The book says it takes vCard 4.0.
    takes_v4: bool,
    /// Card paths whose row in a sync report is `403`, as a member the server cannot report on.
    unreadable: Vec<String>,
}

impl Server {
    fn put(&mut self, name: &str, vcard: &str) {
        let path = format!("{BOOK}{name}.vcf");
        let etag = format!("\"{}\"", self.log.len() + 1);
        self.cards.insert(path.clone(), (etag, vcard.to_owned()));
        self.log.push((path, true));
    }

    fn remove(&mut self, name: &str) {
        let path = format!("{BOOK}{name}.vcf");
        self.cards.remove(&path);
        self.log.push((path, false));
    }

    fn token(&self) -> String {
        format!("https://{HOST}/sync/{}", self.log.len())
    }

    fn answer(&mut self, method: &str, path: &str, auth: Option<&str>, body: &str) -> String {
        self.seen.push(format!("{method} {path}"));
        self.auth.push(auth.map(str::to_owned));
        if path == "/.well-known/carddav" {
            return "HTTP/1.1 301 Moved Permanently\r\nLocation: /dav/\r\nContent-Length: 0\r\n\
                    Connection: close\r\n\r\n"
                .to_owned();
        }
        if auth != Some(GOOD) {
            return status("401 Unauthorized", "");
        }
        match (method, path) {
            ("PROPFIND", "/dav/") => multistatus(&response(
                "/dav/",
                "<d:current-user-principal><d:href>/principals/ada/</d:href></d:current-user-principal>\
                 <d:resourcetype><d:collection/></d:resourcetype>",
            )),
            ("PROPFIND", "/principals/ada/") => multistatus(&response(
                "/principals/ada/",
                "<c:addressbook-home-set><d:href>/home/ada/</d:href></c:addressbook-home-set>",
            )),
            ("PROPFIND", "/home/ada/") => multistatus(&format!(
                "{}{}{}",
                response(
                    "/home/ada/",
                    "<d:resourcetype><d:collection/></d:resourcetype>"
                ),
                response(
                    BOOK,
                    "<d:resourcetype><d:collection/><c:addressbook/></d:resourcetype>\
                     <d:displayname>Contacts</d:displayname>"
                ),
                response(
                    "/home/ada/calendar/",
                    "<d:resourcetype><d:collection/><x:calendar xmlns:x=\"urn:x\"/></d:resourcetype>"
                ),
            )),
            ("PROPFIND", BOOK) if body.contains("supported-address-data") => {
                let kind = |version| {
                    format!(
                        "<c:address-data-type content-type=\"text/vcard\" version=\"{version}\"/>"
                    )
                };
                let newer = if self.takes_v4 {
                    kind("4.0")
                } else {
                    String::new()
                };
                multistatus(&response(
                    BOOK,
                    &format!(
                        "<c:supported-address-data>{}{newer}</c:supported-address-data>",
                        kind("3.0")
                    ),
                ))
            }
            ("PROPFIND", BOOK) => {
                let mut all = response(
                    BOOK,
                    "<d:resourcetype><d:collection/><c:addressbook/></d:resourcetype>",
                );
                for (path, (etag, _)) in &self.cards {
                    all.push_str(&response(path, &format!("<d:getetag>{etag}</d:getetag>")));
                }
                multistatus(&all)
            }
            ("REPORT", BOOK) if body.contains("sync-collection") => {
                if self.no_sync {
                    return status("403 Forbidden", "");
                }
                self.sync_report(body)
            }
            ("REPORT", BOOK) if body.contains("addressbook-multiget") => {
                let doc = roxmltree::Document::parse(body).unwrap();
                let mut all = String::new();
                for href in doc
                    .descendants()
                    .filter(|n| n.has_tag_name(("DAV:", "href")))
                {
                    // An href with no text names no card.
                    let href = href.text().unwrap_or_default();
                    match self.cards.get(href) {
                        Some((etag, card)) => all.push_str(&response(
                            href,
                            &format!(
                                "<d:getetag>{etag}</d:getetag><c:address-data><![CDATA[{card}]]></c:address-data>"
                            ),
                        )),
                        None => all.push_str(&gone(href)),
                    }
                }
                multistatus(&all)
            }
            ("PUT", path) => self.store_put(path, body),
            ("DELETE", path) => self.store_delete(path),
            _ => status("404 Not Found", ""),
        }
    }

    /// A `PUT` of a card, only over the etag it names (RFC 6352 §6.3.2, RFC 9110 §13.1.1).
    fn store_put(&mut self, path: &str, body: &str) -> String {
        let if_match = self.if_match.clone();
        self.puts
            .push((path.to_owned(), if_match.clone(), body.to_owned()));
        let current = self.cards.get(path).map(|(etag, _)| etag.clone());
        if self.read_only {
            return status("403 Forbidden", "");
        }
        if self.stale_on_put
            || (if_match.is_some() && if_match != current)
            || (self.if_none_match.is_some() && current.is_some())
        {
            return status("412 Precondition Failed", "");
        }
        let etag = format!("\"{}\"", self.log.len() + 1);
        self.cards
            .insert(path.to_owned(), (etag.clone(), body.to_owned()));
        self.log.push((path.to_owned(), true));
        format!(
            "HTTP/1.1 204 No Content\r\nETag: {etag}\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n"
        )
    }

    /// A `DELETE` of a card, only of the etag it names.
    fn store_delete(&mut self, path: &str) -> String {
        let if_match = self.if_match.clone();
        self.deletes.push((path.to_owned(), if_match.clone()));
        let Some(current) = self.cards.get(path).map(|(etag, _)| etag.clone()) else {
            return status("404 Not Found", "");
        };
        if self.read_only {
            return status("403 Forbidden", "");
        }
        if if_match.is_some_and(|etag| etag != current) {
            return status("412 Precondition Failed", "");
        }
        self.cards.remove(path);
        self.log.push((path.to_owned(), false));
        "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
    }

    /// Changes since the token in `body`, or everything for an empty one.
    fn sync_report(&self, body: &str) -> String {
        let doc = roxmltree::Document::parse(body).unwrap();
        let token = doc
            .descendants()
            .find(|n| n.has_tag_name(("DAV:", "sync-token")))
            .and_then(|n| n.text())
            // A request with no token asks from nothing.
            .unwrap_or_default();
        let from = if token.is_empty() {
            None
        } else {
            match token
                .rsplit('/')
                .next()
                // A token that is no number is one this server never gave.
                .and_then(|n| n.parse::<usize>().ok())
            {
                Some(n)
                    if token.starts_with(&format!("https://{HOST}/sync/"))
                        && n <= self.log.len() =>
                {
                    Some(n)
                }
                _ => {
                    return status(
                        "403 Forbidden",
                        "<d:error xmlns:d=\"DAV:\"><d:valid-sync-token/></d:error>",
                    );
                }
            }
        };
        let mut all = String::new();
        if from.is_none() && self.truncate_first {
            if let Some((path, (etag, _))) = self.cards.iter().next() {
                all.push_str(&response(path, &format!("<d:getetag>{etag}</d:getetag>")));
            }
            all.push_str(&format!(
                "<d:response><d:href>{BOOK}</d:href>\
                 <d:status>HTTP/1.1 507 Insufficient Storage</d:status></d:response>\
                 <d:sync-token>https://{HOST}/sync/0</d:sync-token>"
            ));
            return multistatus(&all);
        }
        match from {
            None => {
                for (path, (etag, _)) in &self.cards {
                    all.push_str(&response(path, &format!("<d:getetag>{etag}</d:getetag>")));
                }
            }
            Some(n) => {
                let mut latest: BTreeMap<&str, bool> = BTreeMap::new();
                for (path, present) in &self.log[n..] {
                    latest.insert(path, *present);
                }
                for (path, present) in latest {
                    match (present, self.cards.get(path)) {
                        (true, Some(_)) if self.unreadable.iter().any(|p| p == path) => {
                            all.push_str(&refused(path))
                        }
                        (true, Some((etag, _))) => {
                            all.push_str(&response(path, &format!("<d:getetag>{etag}</d:getetag>")))
                        }
                        _ => all.push_str(&gone(path)),
                    }
                }
            }
        }
        all.push_str(&format!("<d:sync-token>{}</d:sync-token>", self.token()));
        multistatus(&all)
    }
}

fn status(line: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {line}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    )
}

fn multistatus(inner: &str) -> String {
    status(
        "207 Multi-Status",
        &format!(
            "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" \
             xmlns:c=\"urn:ietf:params:xml:ns:carddav\">{inner}</d:multistatus>"
        ),
    )
}

fn response(href: &str, props: &str) -> String {
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{props}</d:prop>\
         <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

fn gone(href: &str) -> String {
    format!(
        "<d:response><d:href>{href}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>"
    )
}

fn refused(href: &str) -> String {
    format!(
        "<d:response><d:href>{href}</d:href><d:status>HTTP/1.1 403 Forbidden</d:status></d:response>"
    )
}

type Shared = Arc<Mutex<Server>>;

/// Start the server; every connection is one request, answered from `server`.
async fn serve(server: Shared) -> SocketAddr {
    serve_tls(move |mut stream| {
        let server = server.clone();
        async move {
            let Some(text) = read_request(&mut stream).await else {
                return;
            };
            let (head, body) = text.split_once("\r\n\r\n").unwrap();
            let mut words = head.split_whitespace();
            let (Some(method), Some(path)) = (words.next(), words.next()) else {
                return;
            };
            let answer = {
                let mut server = server.lock().unwrap();
                server.if_match = header(head, "if-match");
                server.if_none_match = header(head, "if-none-match");
                server.answer(method, path, header(head, "authorization").as_deref(), body)
            };
            reply(&mut stream, answer.as_bytes()).await;
        }
    })
    .await
}

fn dav(addr: SocketAddr, auth: Login) -> Dav {
    let http = mail_backends::carddav::client_builder()
        .add_root_certificate(root())
        .resolve(HOST, addr)
        .build()
        .unwrap();
    Dav::new(http, &base(addr, "/"), auth).unwrap()
}

fn base(addr: SocketAddr, path: &str) -> Url {
    Url::parse(&format!("https://{HOST}:{}{path}", addr.port())).unwrap()
}

fn ada() -> Login {
    password("secret")
}

/// Ada's sign-in with `password`.
fn password(password: &str) -> Login {
    let password = Credential::Password(SecretText::new(password.to_owned()));
    let tokens = Arc::new(Held::new(password));
    Login::new(tokens, HttpAuth::Basic, "ada".to_owned())
}

fn bearer() -> Login {
    let token = Credential::Bearer(SecretText::new("tok".to_owned()));
    Login::new(Arc::new(Held::new(token)), HttpAuth::Bearer, String::new())
}

fn card(name: &str, emails: &[&str]) -> String {
    let mut out = format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:{name}\r\n");
    for email in emails {
        out.push_str(&format!("EMAIL;TYPE=INTERNET:{email}\r\n"));
    }
    out.push_str("END:VCARD\r\n");
    out
}

async fn names(store: &Store) -> Vec<(String, Option<String>)> {
    let mut all: Vec<_> = contacts(store)
        .await
        .into_iter()
        .map(|c| (c.address, c.name))
        .collect();
    all.sort();
    all
}

async fn contacts(store: &Store) -> Vec<Contact> {
    in_read!(store, |read| contact::list(&mut read).await.unwrap())
}

async fn contact_of(store: &Store, address: &str) -> Option<Contact> {
    in_read!(store, |read| contact::get(&mut read, address)
        .await
        .unwrap())
}

async fn groups_of(store: &Store) -> Vec<Group> {
    in_read!(store, |read| contact::groups(&mut read).await.unwrap())
}

async fn group_of(store: &Store, id: &GroupId) -> Option<Group> {
    in_read!(store, |read| contact::group(&mut read, id).await.unwrap())
}

async fn card_of_id(store: &Store, id: &CardId) -> Option<Card> {
    in_read!(store, |read| contact::card(&mut read, id).await.unwrap())
}

async fn card_for(store: &Store, address: &str) -> Option<Card> {
    in_read!(store, |read| contact::card_of(&mut read, address)
        .await
        .unwrap())
}

async fn book_at(addr: SocketAddr, store: &Store) -> AddressBook {
    let url = base(addr, BOOK).to_string();
    in_read!(store, |read| contact::book(&mut read, &url).await.unwrap()).unwrap_or(AddressBook {
        url,
        ..AddressBook::default()
    })
}

#[tokio::test]
async fn discovery_follows_well_known_to_the_principal_home_and_its_address_books() {
    let server: Shared = Arc::default();
    let addr = serve(server.clone()).await;
    let found = dav(addr, ada())
        .find(base(addr, "/").as_str())
        .await
        .unwrap();
    assert_eq!(found.len(), 1, "the calendar is not an address book");
    assert_eq!(found[0].url, base(addr, BOOK).as_str());
    assert_eq!(found[0].name.as_deref(), Some("Contacts"));
    let seen = server.lock().unwrap().seen.clone();
    assert_eq!(
        seen,
        [
            "PROPFIND /.well-known/carddav",
            "PROPFIND /dav/",
            "PROPFIND /principals/ada/",
            "PROPFIND /home/ada/",
        ]
    );
}

/// A page that is no address book, and no DAV resource either, sends the search to the server's
/// well-known address; a principal's own URL is gone on from where it is.
#[tokio::test]
async fn a_url_that_is_no_address_book_still_leads_to_them() {
    for (start, asked) in [
        (
            "/webmail/",
            vec![
                "PROPFIND /webmail/",
                "PROPFIND /webmail/",
                "PROPFIND /.well-known/carddav",
                "PROPFIND /dav/",
                "PROPFIND /principals/ada/",
                "PROPFIND /home/ada/",
            ],
        ),
        (
            "/principals/ada/",
            vec![
                "PROPFIND /principals/ada/",
                "PROPFIND /principals/ada/",
                "PROPFIND /home/ada/",
            ],
        ),
    ] {
        let server: Shared = Arc::default();
        let addr = serve(server.clone()).await;
        let found = dav(addr, ada())
            .find(base(addr, start).as_str())
            .await
            .unwrap();
        assert_eq!(found.len(), 1, "{start}");
        assert_eq!(found[0].url, base(addr, BOOK).as_str());
        assert_eq!(server.lock().unwrap().seen, asked, "{start}");
    }
}

#[tokio::test]
async fn an_address_book_url_is_its_own_answer() {
    let server: Shared = Arc::default();
    let addr = serve(server.clone()).await;
    let found = dav(addr, ada())
        .find(base(addr, BOOK).as_str())
        .await
        .unwrap();
    assert_eq!(found[0].url, base(addr, BOOK).as_str());
    assert_eq!(
        server.lock().unwrap().seen,
        ["PROPFIND /home/ada/contacts/"]
    );
}

#[tokio::test]
async fn a_sync_brings_cards_in_and_the_next_one_only_what_changed() {
    let server: Shared = Arc::default();
    {
        let mut s = server.lock().unwrap();
        s.put(
            "ada",
            &card(
                "Ada Lovelace",
                &["Ada@example.test", "ada@work.example.test"],
            ),
        );
        s.put("bob", &card("Bob", &["bob@example.test"]));
    }
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let dav = dav(addr, ada());

    let first = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((first.changed, first.removed, first.how), (2, 0, How::Full));
    assert_eq!(
        names(&store).await,
        [
            (
                "ada@example.test".to_owned(),
                Some("Ada Lovelace".to_owned())
            ),
            (
                "ada@work.example.test".to_owned(),
                Some("Ada Lovelace".to_owned())
            ),
            ("bob@example.test".to_owned(), Some("Bob".to_owned())),
        ]
    );
    let source = format!("carddav:{}", base(addr, BOOK));
    assert_eq!(
        contact_of(&store, "bob@example.test").await.unwrap().origin,
        Origin::Book(source)
    );

    // Ada drops her work address and Bob goes.
    {
        let mut s = server.lock().unwrap();
        s.put("ada", &card("Ada King", &["ada@example.test"]));
        s.remove("bob");
        s.seen.clear();
    }
    let second = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!(
        (second.changed, second.removed, second.how),
        (1, 1, How::Incremental)
    );
    assert_eq!(
        names(&store).await,
        [("ada@example.test".to_owned(), Some("Ada King".to_owned()))]
    );
    let seen = server.lock().unwrap().seen.clone();
    assert_eq!(
        seen,
        ["REPORT /home/ada/contacts/", "REPORT /home/ada/contacts/"],
        "one sync report and one multiget of the one changed card"
    );

    // Nothing changed: nothing fetched.
    server.lock().unwrap().seen.clear();
    let third = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((third.changed, third.removed), (0, 0));
    assert_eq!(server.lock().unwrap().seen.len(), 1);
}

#[tokio::test]
async fn a_member_the_report_cannot_read_keeps_its_copy_and_holds_the_token_back() {
    let server: Shared = Arc::default();
    {
        let mut s = server.lock().unwrap();
        s.put("ada", &card("Ada", &["ada@example.test"]));
        s.put("bob", &card("Bob", &["bob@example.test"]));
    }
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let dav = dav(addr, ada());
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    let held = book_at(addr, &store).await.token;
    assert!(held.is_some());

    // Ada changes and is read; Bob changes too, but his row in the report is a 403.
    {
        let mut s = server.lock().unwrap();
        s.put("ada", &card("Ada King", &["ada@example.test"]));
        s.put("bob", &card("Robert", &["bob@example.test"]));
        s.unreadable.push(format!("{BOOK}bob.vcf"));
        s.seen.clear();
    }
    let second = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!(
        (second.changed, second.removed, second.how),
        (1, 0, How::Incremental)
    );
    assert_eq!(
        names(&store).await,
        [
            ("ada@example.test".to_owned(), Some("Ada King".to_owned())),
            ("bob@example.test".to_owned(), Some("Bob".to_owned())),
        ],
        "Bob's stored copy stays and is not fetched; Ada's changed one is"
    );
    assert_eq!(
        book_at(addr, &store).await.token,
        held,
        "the token does not move past a member that could not be read"
    );

    // The next sync reads him: he is fetched and the token goes on.
    {
        let mut s = server.lock().unwrap();
        s.unreadable.clear();
        s.seen.clear();
    }
    let third = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    // Ada is listed again from the held token but her etag is the one stored: only Bob is fetched.
    assert_eq!((third.changed, third.how), (1, How::Incremental));
    assert_eq!(
        names(&store).await,
        [
            ("ada@example.test".to_owned(), Some("Ada King".to_owned())),
            ("bob@example.test".to_owned(), Some("Robert".to_owned())),
        ]
    );
    let after = book_at(addr, &store).await.token;
    assert_ne!(after, held);
    assert_eq!(after, Some(server.lock().unwrap().token()));
}

#[tokio::test]
async fn a_first_part_of_a_listing_is_gone_on_from_and_deletes_no_card() {
    let server: Shared = Arc::default();
    {
        let mut s = server.lock().unwrap();
        s.put("ada", &card("Ada", &["ada@example.test"]));
        s.put("bob", &card("Bob", &["bob@example.test"]));
        s.put("cy", &card("Cy", &["cy@example.test"]));
    }
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let dav = dav(addr, ada());
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();

    // The token is lost and the server now answers a sync from nothing in parts.
    server.lock().unwrap().truncate_first = true;
    let mut book = book_at(addr, &store).await;
    book.token = None;
    let synced = books::sync(&dav, &store, book).await.unwrap();
    assert_eq!(synced.removed, 0, "the cards the first part left out stay");
    assert_eq!(names(&store).await.len(), 3);
    assert!(book_at(addr, &store).await.token.is_some());
}

#[tokio::test]
async fn a_token_the_server_no_longer_honours_starts_the_sync_over() {
    let server: Shared = Arc::default();
    server
        .lock()
        .unwrap()
        .put("ada", &card("Ada", &["ada@example.test"]));
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let mut book = book_at(addr, &store).await;
    book.token = Some("https://elsewhere.test/sync/99".to_owned());
    let synced = books::sync(&dav(addr, ada()), &store, book).await.unwrap();
    assert_eq!((synced.changed, synced.how), (1, How::Full));
    assert!(contact_of(&store, "ada@example.test").await.is_some());
}

#[tokio::test]
async fn a_server_without_sync_collection_is_synced_by_etags() {
    let server: Shared = Arc::default();
    {
        let mut s = server.lock().unwrap();
        s.no_sync = true;
        s.put("ada", &card("Ada", &["ada@example.test"]));
        s.put("bob", &card("Bob", &["bob@example.test"]));
    }
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let dav = dav(addr, ada());
    let first = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((first.changed, first.how), (2, How::Etags));

    {
        let mut s = server.lock().unwrap();
        s.put("bob", &card("Robert", &["bob@example.test"]));
        s.remove("ada");
    }
    let second = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((second.changed, second.removed), (1, 1));
    assert_eq!(
        names(&store).await,
        [("bob@example.test".to_owned(), Some("Robert".to_owned()))]
    );
}

#[tokio::test]
async fn a_card_leaving_the_book_hands_an_address_back_to_mail_and_spares_a_hand_edit() {
    use mail_domain::*;

    let server: Shared = Arc::default();
    {
        let mut s = server.lock().unwrap();
        s.put("ada", &card("Ada (book)", &["ada@example.test"]));
        s.put("zed", &card("Zed (book)", &["zed@example.test"]));
    }
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    // Zed was typed in by hand before the book knew him; Ada had written to the user.
    in_write!(store, |write| contact::put(
        &mut write,
        "zed@example.test",
        Some("Zed"),
        &Origin::Manual
    )
    .await
    .unwrap());
    let account = account_id_from_uuid(uuid::Uuid::from_u128(1));
    seed::add(&store, &account, "me@example.test").await;
    let mailbox = MailboxRef {
        account: account.clone(),
        path: "INBOX".to_owned(),
    };
    mail_core::runtime::pass::hold_folder(&store, &mailbox)
        .await
        .unwrap();
    let raw = in_write!(store, |write| mail_store::blob::put(
        &mut write,
        b"raw message"
    )
    .await
    .unwrap());
    let message = Message {
        id: MessageId::from_uuid(uuid::Uuid::from_u128(2)),
        thread: ThreadId::from_uuid(uuid::Uuid::from_u128(3)),
        account: account.clone(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("m@example.test").unwrap()),
        date: jiff::Timestamp::from_second(1_700_000_000).unwrap(),
        from: Some(Address {
            name: Some("Ada L.".to_owned()),
            email: "ada@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "hi".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: None,
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    };
    mail_core::write::ingest(
        &store,
        &account,
        Ingest {
            mailbox,
            validity: UidValidity::Same,
            cursor: None,
            messages: vec![Fetched {
                remote: RemoteRef::Pop {
                    uidl: "1".to_owned(),
                },
                key: message.key.clone(),
                raw,
                message: message.clone(),
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            reply_marks: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();

    let dav = dav(addr, ada());
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!(
        contact_of(&store, "ada@example.test")
            .await
            .unwrap()
            .name
            .as_deref(),
        Some("Ada (book)")
    );
    assert_eq!(
        contact_of(&store, "zed@example.test")
            .await
            .unwrap()
            .name
            .as_deref(),
        Some("Zed"),
        "a hand edit outranks the book"
    );

    {
        let mut s = server.lock().unwrap();
        s.remove("ada");
        s.remove("zed");
    }
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    let ada = contact_of(&store, "ada@example.test").await.unwrap();
    assert_eq!(
        ada.origin,
        Origin::History,
        "mail knew her before the book did"
    );
    assert_eq!(ada.received.count, 1);
    assert!(
        contact_of(&store, "zed@example.test").await.is_some(),
        "the book never owned Zed"
    );
}

#[tokio::test]
async fn a_refused_password_is_a_reauth_and_the_book_is_left_as_it_was() {
    let server: Shared = Arc::default();
    server
        .lock()
        .unwrap()
        .put("ada", &card("Ada", &["ada@example.test"]));
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let err = books::sync(
        &dav(addr, password("wrong")),
        &store,
        book_at(addr, &store).await,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, RuntimeError::CardDav(CardDavFailure::Unauthorized)),
        "{err:?}"
    );
    assert_eq!(err.retry(), Retry::NeedsReauth);
    assert_eq!(contacts(&store).await, vec![]);
    let held = in_read!(store, |read| contact::book(
        &mut read,
        base(addr, BOOK).as_str()
    )
    .await
    .unwrap());
    assert_eq!(held, None);
}

#[tokio::test]
async fn a_bearer_token_is_presented_as_one() {
    let server: Shared = Arc::default();
    let addr = serve(server.clone()).await;
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the server answers nothing useful; the test reads what the request carried"
    )]
    let _ = dav(addr, bearer()).find(base(addr, BOOK).as_str()).await;
    let auth = server.lock().unwrap().auth.clone();
    assert_eq!(auth, [Some("Bearer tok".to_owned())]);
}

#[test]
fn a_credential_is_never_in_debug_output() {
    let shown = format!("{:?} {:?}", ada(), bearer());
    assert!(
        !shown.contains("secret") && !shown.contains("tok\""),
        "{shown}"
    );
}

#[test]
fn an_http_url_is_refused_before_anything_is_sent() {
    let err = Dav::new(
        mail_backends::carddav::client().unwrap(),
        &Url::parse("http://dav.example.test/").unwrap(),
        ada(),
    )
    .map_err(RuntimeError::from)
    .unwrap_err();
    assert!(
        matches!(err, RuntimeError::CardDav(CardDavFailure::Insecure(_))),
        "{err:?}"
    );
}

/// A group card: `KIND:group` with a `UID` and these `MEMBER`s, and a property nothing reads.
fn group_card(name: &str, uid: &str, members: &[&str]) -> String {
    let mut out = format!("BEGIN:VCARD\r\nVERSION:4.0\r\nKIND:group\r\nUID:{uid}\r\nFN:{name}\r\n");
    for member in members {
        out.push_str(&format!("MEMBER:{member}\r\n"));
    }
    out.push_str("X-KEPT:yes\r\nEND:VCARD\r\n");
    out
}

/// A member naming a card no book here holds.
const NOBODY_HERE: &str = "urn:uuid:ffffffff-0000-4000-8000-000000000000";

/// Rename the group `id` and add `add` to it, as the window does.
async fn edit_group(store: &Store, id: &GroupId, name: &str, add: &str) {
    let held = group_of(store, id).await.unwrap();
    let group = Group {
        name: name.to_owned(),
        members: [held.members.clone(), vec![add.to_owned()]].concat(),
        home: held.home.clone().marked(Edit::Edited),
        ..held
    };
    in_write!(store, |write| contact::put_group(&mut write, &group)
        .await
        .unwrap());
}

fn team_path() -> String {
    format!("{BOOK}team.vcf")
}

/// A book of one group card, synced once; the group's id.
async fn one_group(
    server: &Shared,
    members: &[&str],
) -> (SocketAddr, TempDir, Store, Dav, GroupId) {
    server
        .lock()
        .unwrap()
        .put("team", &group_card("Team", "team-1", members));
    let addr = serve(server.clone()).await;
    let (dir, store) = seed::open().await;
    let dav = dav(addr, ada());
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    let id = groups_of(&store).await[0].id.clone();
    (addr, dir, store, dav, id)
}

#[tokio::test]
async fn a_group_card_is_synced_as_a_group_and_goes_with_its_card() {
    let server: Shared = Arc::default();
    {
        let mut s = server.lock().unwrap();
        s.put("ada", &card("Ada", &["ada@example.test"]));
        s.put(
            "team",
            &group_card(
                "Team",
                "urn:uuid:03a0e51f-d1aa-4385-8a53-e29025acd8af",
                &["mailto:bob@example.test", NOBODY_HERE],
            ),
        );
    }
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let dav = dav(addr, ada());
    let before = groups_of(&store).await.len();
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    let groups = groups_of(&store).await;
    assert_eq!(
        (before, groups.len()),
        (0, 1),
        "only the group card is a group"
    );
    let team = &groups[0];
    assert_eq!(team.id, GroupId(base(addr, &team_path()).to_string()));
    assert_eq!(team.name, "Team");
    assert_eq!(team.members, ["mailto:bob@example.test", NOBODY_HERE]);
    assert_eq!(
        team.uid.as_deref(),
        Some("urn:uuid:03a0e51f-d1aa-4385-8a53-e29025acd8af")
    );

    server.lock().unwrap().remove("team");
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!(groups_of(&store).await, []);
}

#[tokio::test]
async fn a_group_edited_here_is_written_back_as_a_group_over_the_etag_it_came_with() {
    let server: Shared = Arc::default();
    let (addr, _dir, store, dav, id) =
        one_group(&server, &["mailto:bob@example.test", NOBODY_HERE]).await;
    let etag = server.lock().unwrap().cards[&team_path()].0.clone();
    assert_eq!(
        server.lock().unwrap().puts.len(),
        0,
        "nothing edited, nothing sent"
    );

    edit_group(&store, &id, "The team", "mailto:cy@example.test").await;
    let done = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((done.written, done.unwritten.len()), (1, 0));

    let (path, if_match, body) = server.lock().unwrap().puts[0].clone();
    assert_eq!(path, team_path());
    assert_eq!(
        if_match,
        Some(etag),
        "sent only over the card it was edited from"
    );
    assert!(body.contains("\r\nKIND:group\r\n"), "{body}");
    let written = mail_domain::pim::vcard::parse(&body).remove(0);
    assert!(written.is_group(), "{body}");
    assert_eq!(written.uid.as_deref(), Some("team-1"));
    assert_eq!(written.formatted_name.as_deref(), Some("The team"));
    assert_eq!(
        written.members,
        [
            "mailto:bob@example.test",
            NOBODY_HERE,
            "mailto:cy@example.test"
        ],
        "a member naming no card here is written back, not dropped"
    );
    assert!(
        body.contains("\r\nX-KEPT:yes\r\n"),
        "what the edit does not decide rides along: {body}"
    );
    let group = group_of(&store, &id).await.unwrap();
    assert!(matches!(
        group.home,
        Home::Book {
            edit: Edit::Synced,
            ..
        }
    ));

    // The next sync sees its own write under the etag the server gave it: nothing to fetch,
    // nothing to send, and the edit stands.
    let next = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((next.changed, next.written), (0, 0));
    assert_eq!(server.lock().unwrap().puts.len(), 1);
    assert_eq!(group_of(&store, &id).await.unwrap().name, "The team");
}

#[tokio::test]
async fn a_group_changed_on_the_server_too_keeps_the_edit_and_goes_onto_the_newer_card() {
    let server: Shared = Arc::default();
    let (addr, _dir, store, dav, id) = one_group(&server, &["mailto:bob@example.test"]).await;
    edit_group(&store, &id, "Mine", "mailto:cy@example.test").await;
    // Someone else changes the card between the sync that read it and the one that writes.
    let theirs = group_card("Theirs", "team-1", &["mailto:dee@example.test"])
        .replace("X-KEPT:yes", "NOTE:theirs");
    let newer = {
        let mut s = server.lock().unwrap();
        s.put("team", &theirs);
        s.cards[&team_path()].0.clone()
    };

    let done = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((done.changed, done.written), (1, 1));
    let s = server.lock().unwrap();
    assert_eq!(s.puts.len(), 1);
    let (_, if_match, body) = s.puts[0].clone();
    assert_eq!(if_match, Some(newer), "over the newer card's etag");
    let written = mail_domain::pim::vcard::parse(&body).remove(0);
    assert_eq!(
        written.formatted_name.as_deref(),
        Some("Mine"),
        "the edit is kept"
    );
    assert_eq!(
        written.members,
        ["mailto:bob@example.test", "mailto:cy@example.test"]
    );
    assert_eq!(
        written.note.as_deref(),
        Some("theirs"),
        "and the rest is the newer card's"
    );
}

#[tokio::test]
async fn a_group_listed_under_the_etag_held_is_not_fetched_again() {
    let server: Shared = Arc::default();
    server.lock().unwrap().no_sync = true;
    let (addr, _dir, store, dav, id) = one_group(&server, &["mailto:bob@example.test"]).await;
    assert!(
        group_of(&store, &id).await.unwrap().etag.is_some(),
        "the group keeps the etag it was fetched under"
    );

    let next = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((next.changed, next.how), (0, How::Etags));
}

#[tokio::test]
async fn an_exported_synced_group_keeps_what_mailo_does_not_read() {
    let server: Shared = Arc::default();
    server.lock().unwrap().put(
        "team",
        &group_card("Team", "team-1", &["mailto:bob@example.test"])
            .replace("X-KEPT:yes", "X-ODDITY:1"),
    );
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let dav = dav(addr, ada());
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    let group = groups_of(&store).await.remove(0);
    let exported = books::group_card(&group);
    assert!(exported.contains("\r\nX-ODDITY:1\r\n"), "{exported}");
    assert!(exported.contains("\r\nKIND:group\r\n"), "{exported}");
}

#[tokio::test]
async fn a_write_refused_as_stale_leaves_the_edit_for_the_next_sync() {
    let server: Shared = Arc::default();
    let (addr, _dir, store, dav, id) = one_group(&server, &["mailto:bob@example.test"]).await;
    edit_group(&store, &id, "Mine", "mailto:cy@example.test").await;
    server.lock().unwrap().stale_on_put = true;

    let done = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!(done.written, 0);
    assert_eq!(done.unwritten.len(), 1);
    assert_eq!(done.unwritten[0].name, "Mine");
    let group = group_of(&store, &id).await.unwrap();
    assert!(matches!(
        group.home,
        Home::Book {
            edit: Edit::Edited,
            ..
        }
    ));
    assert_eq!(group.name, "Mine");

    // Once the server takes it, it is sent and settled.
    server.lock().unwrap().stale_on_put = false;
    let again = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!(again.written, 1);
    assert_eq!(server.lock().unwrap().puts.len(), 2);
}

#[tokio::test]
async fn an_edit_a_read_only_book_refuses_is_said_once_and_not_sent_again() {
    let server: Shared = Arc::default();
    let (addr, _dir, store, dav, id) = one_group(&server, &["mailto:bob@example.test"]).await;
    edit_group(&store, &id, "Mine", "mailto:cy@example.test").await;
    server.lock().unwrap().read_only = true;

    let first = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((first.written, first.unwritten.len()), (0, 1));
    let group = group_of(&store, &id).await.unwrap();
    assert!(matches!(
        group.home,
        Home::Book {
            edit: Edit::Refused,
            ..
        }
    ));
    assert_eq!(group.name, "Mine", "the edit is kept");

    let second = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((second.written, second.unwritten.len()), (0, 0));
    assert_eq!(server.lock().unwrap().puts.len(), 1, "not sent again");
}

/// A person's card comes down whole, with what nothing here reads; one edited here goes back
/// over the etag it came with and is synced again; one gone from the server goes from here.
#[tokio::test]
async fn a_persons_card_is_kept_whole_written_back_when_edited_and_goes_with_its_card() {
    let server: Shared = Arc::default();
    server.lock().unwrap().put(
        "ada",
        "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:ada-1\r\nFN:Ada\r\nEMAIL:ada@example.test\r\n\
         TEL:+44 1\r\nADR;TYPE=home:;;1 Road;Bath;;;\r\nEND:VCARD\r\n",
    );
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let dav = dav(addr, ada());
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    let id = CardId(base(addr, &format!("{BOOK}ada.vcf")).to_string());
    let held = card_of_id(&store, &id).await.expect("the card is kept");
    assert_eq!(held.name, "Ada");
    assert_eq!(held.addresses, ["ada@example.test"]);
    assert_eq!(
        card_for(&store, "ADA@example.test").await,
        Some(held.clone())
    );
    let card = mail_domain::pim::vcard::parse(&held.vcard).remove(0);
    assert_eq!(card.phones[0].number, "+44 1");
    assert_eq!(card.postal()[0].locality, "Bath");
    let etag = server.lock().unwrap().cards[&format!("{BOOK}ada.vcf")]
        .0
        .clone();

    let mut edited = card.clone();
    edited.note = Some("met at the society".to_owned());
    let person = Card {
        name: edited.list_name(),
        addresses: edited.addresses(),
        vcard: mail_domain::pim::vcard::write(&edited),
        home: held.home.clone().marked(Edit::Edited),
        ..held.clone()
    };
    in_write!(store, |write| contact::put_card(&mut write, &person)
        .await
        .unwrap());
    let done = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((done.written, done.unwritten.len()), (1, 0));
    let (path, if_match, body) = server.lock().unwrap().puts[0].clone();
    assert_eq!(
        (path.as_str(), if_match),
        (format!("{BOOK}ada.vcf").as_str(), Some(etag))
    );
    let sent = mail_domain::pim::vcard::parse(&body).remove(0);
    assert_eq!(sent.note.as_deref(), Some("met at the society"));
    assert_eq!(
        sent.postal()[0].street,
        "1 Road",
        "what the edit did not touch rides along"
    );
    assert!(matches!(
        card_of_id(&store, &id).await.unwrap().home,
        Home::Book {
            edit: Edit::Synced,
            ..
        }
    ));

    server.lock().unwrap().remove("ada");
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!(card_of_id(&store, &id).await, None);
    assert_eq!(card_for(&store, "ada@example.test").await, None);
}

/// A card edited here, while the server's copy has changed in what the editor does not show, goes
/// back as the server's card with the edit's fields on it: the server's change is not put back.
#[tokio::test]
async fn an_edited_card_is_sent_over_the_servers_newer_one_not_over_the_one_edited_from() {
    let server: Shared = Arc::default();
    server.lock().unwrap().put(
        "ada",
        "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:ada-1\r\nFN:Ada\r\nEMAIL:ada@example.test\r\nEND:VCARD\r\n",
    );
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let dav = dav(addr, ada());
    books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    let id = CardId(base(addr, &format!("{BOOK}ada.vcf")).to_string());
    let held = card_of_id(&store, &id).await.expect("the card is kept");

    // Edited here, from the card as it was.
    let mut edited = mail_domain::pim::vcard::parse(&held.vcard).remove(0);
    edited.note = Some("met at the society".to_owned());
    let person = Card {
        name: edited.list_name(),
        addresses: edited.addresses(),
        vcard: mail_domain::pim::vcard::write(&edited),
        home: held.home.clone().marked(Edit::Edited),
        ..held.clone()
    };
    in_write!(store, |write| contact::put_card(&mut write, &person)
        .await
        .unwrap());

    // Meanwhile the server's gained a birthday, which the editor does not show.
    server.lock().unwrap().put(
        "ada",
        "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:ada-1\r\nFN:Ada\r\nEMAIL:ada@example.test\r\nBDAY:19151210\r\nEND:VCARD\r\n",
    );
    let done = books::sync(&dav, &store, book_at(addr, &store).await)
        .await
        .unwrap();
    assert_eq!((done.written, done.unwritten.len()), (1, 0));
    let (_, _, body) = server.lock().unwrap().puts[0].clone();
    assert!(
        body.contains("BDAY:19151210"),
        "the server's change was put back:\n{body}"
    );
    assert!(
        body.contains("met at the society"),
        "the edit was lost:\n{body}"
    );
}

/// `store` set up to keep the book at `addr` in step, as adding a server does.
async fn set_up(store: &Store, addr: SocketAddr) {
    let url = base(addr, BOOK).to_string();
    let source = Source {
        id: "5a0d1c9e".to_owned(),
        kind: SourceKind::Server {
            url: url.clone(),
            account: None,
            login: Some("ada".to_owned()),
        },
        enabled: true,
        ran_at: None,
        done_at: None,
        failure: None,
        failures: 0,
    };
    let book = AddressBook {
        url,
        source: Some(source.id.clone()),
        ..AddressBook::default()
    };
    in_write!(store, |write| {
        contact::put_source(&mut write, &source).await.unwrap();
        contact::put_book(&mut write, &book).await.unwrap();
    });
}

async fn made(store: &Store, name: &str, address: &str) -> Card {
    in_write!(store, |write| people::create(
        &mut write,
        &Details::of(name, address)
    )
    .await
    .unwrap())
}

async fn synced(dav: &Dav, store: &Store, addr: SocketAddr) -> books::Synced {
    books::sync(dav, store, book_at(addr, store).await)
        .await
        .unwrap()
}

/// What was on this computer before a book was set up stays on it: neither setting the book up,
/// nor syncing it, nor editing or importing afterwards sends any of it.
#[tokio::test]
async fn setting_up_a_book_uploads_nothing_that_was_here_already() {
    let server: Shared = Arc::default();
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    let old = made(&store, "Old", "old@example.test").await;
    assert_eq!(old.home, Home::Local);
    set_up(&store, addr).await;
    let dav = dav(addr, ada());
    synced(&dav, &store, addr).await;

    let mut details = people::details(&old);
    details.note = "edited since".to_owned();
    let file = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:From A File\r\n\
                EMAIL:file@example.test\r\nEND:VCARD\r\n";
    in_write!(store, |write| {
        people::save(&mut write, &old.id, &details).await.unwrap();
        mail_core::contacts::import(&mut write, file.as_bytes())
            .await
            .unwrap();
    });
    let done = synced(&dav, &store, addr).await;

    assert_eq!(done.written, 0);
    let server = server.lock().unwrap();
    assert!(server.puts.is_empty(), "{:?}", server.puts);
    assert!(server.cards.is_empty());
}

#[tokio::test]
async fn a_contact_made_here_is_created_on_the_server_and_deleted_there() {
    let server: Shared = Arc::default();
    // By etags every listing is the whole book: a card not there yet must not be dropped.
    server.lock().unwrap().no_sync = true;
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    set_up(&store, addr).await;
    let dav = dav(addr, ada());
    let new = made(&store, "New", "new@example.test").await;
    assert!(new.home.is_unsent());

    let done = synced(&dav, &store, addr).await;
    assert_eq!((done.written, done.unwritten.len()), (1, 0));
    let held = card_of_id(&store, &new.id).await.expect("still here");
    assert!(!held.home.is_edited());
    assert_eq!(server.lock().unwrap().cards.len(), 1);
    // The next sync finds the card it made, and sends nothing.
    synced(&dav, &store, addr).await;
    assert_eq!(server.lock().unwrap().puts.len(), 1);

    in_write!(store, |write| people::forget(&mut write, &new.id)
        .await
        .unwrap());
    let done = synced(&dav, &store, addr).await;
    assert_eq!((done.written, done.unwritten.len()), (1, 0));
    assert!(server.lock().unwrap().cards.is_empty());
    assert!(server.lock().unwrap().deletes[0].1.is_some(), "If-Match");
    assert_eq!(card_of_id(&store, &new.id).await, None);
}

#[tokio::test]
async fn a_merge_reaches_the_server_as_one_update_and_a_delete_and_can_be_undone() {
    let server: Shared = Arc::default();
    {
        let mut server = server.lock().unwrap();
        server.put(
            "a",
            "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:a\r\nFN:Ada\r\nEMAIL:ada@example.test\r\n\
             END:VCARD\r\n",
        );
        server.put(
            "b",
            "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:b\r\nFN:Ada K\r\nEMAIL:ada@example.test\r\n\
             TEL:2\r\nURL:https://example.test\r\nEND:VCARD\r\n",
        );
    }
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    set_up(&store, addr).await;
    let dav = dav(addr, ada());
    synced(&dav, &store, addr).await;
    let id = |name: &str| CardId(base(addr, &format!("{BOOK}{name}.vcf")).to_string());

    let done = in_write!(store, |write| merge::merge(&mut write, &[id("a"), id("b")])
        .await
        .unwrap());
    assert!(
        server.lock().unwrap().puts.is_empty(),
        "nothing before a sync"
    );
    let sync = synced(&dav, &store, addr).await;
    assert_eq!((sync.written, sync.unwritten.len()), (2, 0));
    {
        let server = server.lock().unwrap();
        assert_eq!(server.cards.len(), 1);
        let (_, kept) = &server.cards[&format!("{BOOK}a.vcf")];
        for said in [
            "ada@example.test",
            "TEL",
            "URL:https://example.test",
            "Ada K",
        ] {
            assert!(kept.contains(said), "{said:?} missing from {kept}");
        }
        assert!(!kept.contains("X-MAILO"), "{kept}");
    }

    in_write!(store, |write| merge::unmerge(&mut write, &done)
        .await
        .unwrap());
    let sync = synced(&dav, &store, addr).await;
    assert_eq!(sync.unwritten.len(), 0);
    let server = server.lock().unwrap();
    assert_eq!(server.cards.len(), 2, "{:?}", server.cards);
    let (_, first) = &server.cards[&format!("{BOOK}a.vcf")];
    assert!(!first.contains("https://example.test"), "{first}");
    assert!(server.cards[&format!("{BOOK}b.vcf")].1.contains("Ada K"));
}

#[tokio::test]
async fn undoing_a_merge_keeps_what_the_server_changed_since() {
    let server: Shared = Arc::default();
    {
        let mut server = server.lock().unwrap();
        server.put(
            "a",
            "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:a\r\nFN:Ada\r\nEMAIL:ada@example.test\r\n\
             END:VCARD\r\n",
        );
        server.put(
            "b",
            "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:b\r\nFN:Ada K\r\nEMAIL:ada@example.test\r\n\
             TEL:2\r\nURL:https://example.test\r\nEND:VCARD\r\n",
        );
    }
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    set_up(&store, addr).await;
    let dav = dav(addr, ada());
    synced(&dav, &store, addr).await;
    let id = |name: &str| CardId(base(addr, &format!("{BOOK}{name}.vcf")).to_string());
    let done = in_write!(store, |write| merge::merge(&mut write, &[id("a"), id("b")])
        .await
        .unwrap());
    synced(&dav, &store, addr).await;

    // Another device adds a number, which a sync brings in, and then a nickname, which none
    // has yet.
    let added = |line: &str| {
        let mut server = server.lock().unwrap();
        let (_, kept) = &server.cards[&format!("{BOOK}a.vcf")];
        let changed = kept.replace("END:VCARD", &format!("{line}\r\nEND:VCARD"));
        server.put("a", &changed);
    };
    added("TEL:9");
    synced(&dav, &store, addr).await;
    added("NICKNAME:Countess");

    in_write!(store, |write| merge::unmerge(&mut write, &done)
        .await
        .unwrap());
    let sync = synced(&dav, &store, addr).await;
    assert_eq!(sync.unwritten.len(), 0);
    let server = server.lock().unwrap();
    let (_, first) = &server.cards[&format!("{BOOK}a.vcf")];
    let shown = details_of(&parse(first).remove(0));
    assert_eq!(
        shown.phones,
        ["9"],
        "the server's number, and not the merged one"
    );
    assert!(
        first.contains("NICKNAME:Countess"),
        "what no sync had brought in was undone too: {first}"
    );
    for brought in ["https://example.test", "X-MAILO"] {
        assert!(!first.contains(brought), "{brought:?} left in {first}");
    }
}

/// Two people's cards that are one, `a` and `b`, on a server each, both books synced.
async fn two_books() -> (Shared, Shared, SocketAddr, SocketAddr, TempDir, Store) {
    let one: Shared = Arc::default();
    let other: Shared = Arc::default();
    one.lock()
        .unwrap()
        .put("a", &card("Ada", &["ada@example.test"]));
    other
        .lock()
        .unwrap()
        .put("b", &card("Ada K", &["ada@example.test", "ada@home.test"]));
    let (at_one, at_other) = (serve(one.clone()).await, serve(other.clone()).await);
    let (dir, store) = seed::open().await;
    set_up(&store, at_one).await;
    set_up(&store, at_other).await;
    synced(&dav(at_one, ada()), &store, at_one).await;
    synced(&dav(at_other, ada()), &store, at_other).await;
    (one, other, at_one, at_other, dir, store)
}

fn at(addr: SocketAddr, name: &str) -> CardId {
    CardId(base(addr, &format!("{BOOK}{name}.vcf")).to_string())
}

/// `b` merged into `a`, and not yet sent.
async fn merged_into_a(store: &Store, at_one: SocketAddr, at_other: SocketAddr) {
    let ids = [at(at_one, "a"), at(at_other, "b")];
    in_write!(store, |write| merge::merge(&mut write, &ids).await.unwrap());
}

/// `b` is still on its server and, here, a card again.
async fn assert_b_is_back(other: &Shared, store: &Store, at_other: SocketAddr) {
    synced(&dav(at_other, ada()), store, at_other).await;
    {
        let server = other.lock().unwrap();
        assert!(server.deletes.is_empty(), "{:?}", server.deletes);
        assert!(server.cards.contains_key(&format!("{BOOK}b.vcf")));
    }
    let id = at(at_other, "b");
    let held = in_read!(store, |read| contact::card(&mut read, &id).await.unwrap());
    assert!(held.is_some(), "the card did not come back");
}

#[tokio::test]
async fn a_merge_whose_card_another_device_deleted_deletes_nothing_else() {
    let server: Shared = Arc::default();
    {
        let mut server = server.lock().unwrap();
        server.put("a", &card("Ada", &["ada@example.test"]));
        server.put("b", &card("Ada K", &["ada@example.test"]));
    }
    let addr = serve(server.clone()).await;
    let (_dir, store) = seed::open().await;
    set_up(&store, addr).await;
    let dav = dav(addr, ada());
    synced(&dav, &store, addr).await;
    merged_into_a(&store, addr, addr).await;
    server.lock().unwrap().remove("a");

    synced(&dav, &store, addr).await;
    assert_b_is_back(&server, &store, addr).await;
}

#[tokio::test]
async fn a_merge_whose_book_is_removed_before_it_was_sent_deletes_nothing_else() {
    let (_one, other, at_one, at_other, _dir, store) = two_books().await;
    merged_into_a(&store, at_one, at_other).await;
    sources::remove(
        &store,
        &mail_auth::Vault::in_memory(),
        &sources::Target::Book(base(at_one, BOOK).to_string()),
        sources::OnRemove::Remove,
    )
    .await
    .unwrap();

    assert_b_is_back(&other, &store, at_other).await;
}

#[tokio::test]
async fn a_merge_the_server_refused_deletes_nothing_once_its_card_changes_there() {
    let (one, other, at_one, at_other, _dir, store) = two_books().await;
    merged_into_a(&store, at_one, at_other).await;
    one.lock().unwrap().read_only = true;
    let refused = synced(&dav(at_one, ada()), &store, at_one).await;
    assert_eq!(refused.unwritten.len(), 2, "{:?}", refused.unwritten);
    {
        let mut one = one.lock().unwrap();
        one.read_only = false;
        one.put("a", &card("Ada L", &["ada@example.test"]));
    }
    synced(&dav(at_one, ada()), &store, at_one).await;

    assert_b_is_back(&other, &store, at_other).await;
}

#[tokio::test]
async fn deleting_a_merged_card_deletes_what_was_merged_into_it() {
    let (one, other, at_one, at_other, _dir, store) = two_books().await;
    merged_into_a(&store, at_one, at_other).await;
    let id = at(at_one, "a");
    in_write!(store, |write| people::forget(&mut write, &id)
        .await
        .unwrap());

    synced(&dav(at_one, ada()), &store, at_one).await;
    synced(&dav(at_other, ada()), &store, at_other).await;
    assert!(one.lock().unwrap().cards.is_empty());
    assert!(other.lock().unwrap().cards.is_empty());
}

#[tokio::test]
async fn a_card_is_sent_as_4_0_only_to_a_book_that_takes_it() {
    for (takes_v4, version) in [(false, "3.0"), (true, "4.0")] {
        let server: Shared = Arc::default();
        server.lock().unwrap().takes_v4 = takes_v4;
        let addr = serve(server.clone()).await;
        let (_dir, store) = seed::open().await;
        set_up(&store, addr).await;
        let dav = dav(addr, ada());
        let card = made(&store, "New", "new@example.test").await;
        synced(&dav, &store, addr).await;
        let body = server.lock().unwrap().puts[0].2.clone();
        assert!(
            body.contains(&format!("\r\nVERSION:{version}\r\n")),
            "{body}"
        );
        let shown = details_of(&parse(&body).remove(0));
        assert_eq!(shown, people::details(&card), "{body}");
    }
}

#[tokio::test]
async fn an_edit_keeps_the_version_of_the_card_on_the_server() {
    for version in ["3.0", "4.0"] {
        let server: Shared = Arc::default();
        server.lock().unwrap().put(
            "a",
            &format!(
                "BEGIN:VCARD\r\nVERSION:{version}\r\nUID:a\r\nFN:Ada\r\nN:;Ada;;;\r\n\
                 EMAIL:ada@example.test\r\nEND:VCARD\r\n"
            ),
        );
        let addr = serve(server.clone()).await;
        let (_dir, store) = seed::open().await;
        set_up(&store, addr).await;
        let dav = dav(addr, ada());
        synced(&dav, &store, addr).await;
        let id = at(addr, "a");
        let details = Details::of("Ada L", "ada@example.test");
        in_write!(store, |write| people::save(&mut write, &id, &details)
            .await
            .unwrap());
        synced(&dav, &store, addr).await;
        let body = server.lock().unwrap().puts[0].2.clone();
        assert!(
            body.contains(&format!("\r\nVERSION:{version}\r\n")),
            "{body}"
        );
        assert!(body.contains("\r\nFN:Ada L\r\n"), "{body}");
    }
}
