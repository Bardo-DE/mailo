//! The client discovery reads configuration documents through, against a server in this process.
//!
//! The server is on loopback, which no public address is: that these requests arrive at all is the
//! promise that a server on the person's own network can be found.

use http_core::http::{Request, Response};
use http_core::{Http, HttpError};
use mail_core::net::lookup::{DOCUMENT_LIMIT, Documents, client_builder};
use mail_core::net::testing::tls::{header, ok, read_request, reply, root, serve_tls};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

/// What each request asked for, and whether it carried a credential.
type Seen = Arc<Mutex<Vec<(String, bool)>>>;

/// A server for `example.test` and `wkd.test` that answers a path from `redirects` with a redirect
/// (`{port}` standing for its own), `/long` with more than is read, and any other with `found`.
async fn server(redirects: &'static [(&'static str, &'static str)]) -> (SocketAddr, Seen) {
    let seen: Seen = Arc::default();
    let recording = seen.clone();
    let at = serve_tls(move |mut stream| {
        let recording = recording.clone();
        async move {
            let Some(text) = read_request(&mut stream).await else {
                return;
            };
            let path = text.split_whitespace().nth(1).unwrap_or("");
            let host = header(&text, "host").unwrap_or_default();
            let (name, port) = host.split_once(':').unwrap_or((host.as_str(), ""));
            let signed = header(&text, "authorization").is_some();
            let asked = format!("{name}{path}");
            recording.lock().unwrap().push((asked.clone(), signed));
            let to = redirects.iter().find(|(from, _)| *from == asked);
            let answer = match to {
                Some((_, to)) => format!(
                    "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\n\
                     Connection: close\r\n\r\n",
                    to.replace("{port}", port)
                )
                .into_bytes(),
                None if path == "/long" => ok(None, &vec![b'x'; DOCUMENT_LIMIT + 1]),
                None => ok(None, b"found"),
            };
            reply(&mut stream, &answer).await;
        }
    })
    .await;
    (at, seen)
}

async fn get(at: SocketAddr, path: &str) -> Result<Response<Vec<u8>>, HttpError> {
    let client = client_builder()
        .add_root_certificate(root())
        .resolve("example.test", at)
        .resolve("wkd.test", at)
        .build()
        .unwrap();
    let request = Request::builder()
        .uri(format!("https://example.test:{}{path}", at.port()))
        .header("Authorization", "Basic eDp5")
        .body(Vec::new())
        .unwrap();
    Documents::over(client).send(request).await
}

fn asked(seen: &Seen) -> Vec<String> {
    let seen = seen.lock().unwrap();
    seen.iter().map(|(asked, _)| asked.clone()).collect()
}

#[tokio::test]
async fn three_redirects_are_followed_and_a_fourth_is_the_answer() {
    const HOPS: &[(&str, &str)] = &[
        ("example.test/0", "/1"),
        ("example.test/1", "/2"),
        ("example.test/2", "/3"),
        ("example.test/3", "/4"),
    ];
    let (at, seen) = server(HOPS).await;
    let three = get(at, "/1").await.unwrap();
    assert_eq!(
        (three.status().as_u16(), &three.body()[..]),
        (200, &b"found"[..])
    );
    seen.lock().unwrap().clear();
    let four = get(at, "/0").await.unwrap();
    assert_eq!(four.status().as_u16(), 302);
    assert_eq!(
        asked(&seen),
        [
            "example.test/0",
            "example.test/1",
            "example.test/2",
            "example.test/3"
        ]
    );
}

#[tokio::test]
async fn a_redirect_out_of_https_is_the_answer() {
    const DOWN: &[(&str, &str)] = &[("example.test/a", "http://example.test:{port}/b")];
    let (at, seen) = server(DOWN).await;
    let answer = get(at, "/a").await.unwrap();
    assert_eq!(answer.status().as_u16(), 302);
    assert_eq!(asked(&seen), ["example.test/a"]);
}

#[tokio::test]
async fn a_credential_goes_to_the_origin_it_was_written_for_and_no_other() {
    const AWAY: &[(&str, &str)] = &[
        ("example.test/a", "/b"),
        ("example.test/b", "https://wkd.test:{port}/c"),
    ];
    let (at, seen) = server(AWAY).await;
    assert_eq!(get(at, "/a").await.unwrap().status().as_u16(), 200);
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ("example.test/a".to_owned(), true),
            ("example.test/b".to_owned(), true),
            ("wkd.test/c".to_owned(), false),
        ]
    );
}

#[tokio::test]
async fn a_document_past_the_limit_is_refused_and_no_server_is_unreachable() {
    let (at, _) = server(&[]).await;
    assert_eq!(get(at, "/long").await.unwrap_err(), HttpError::TooLarge);

    let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = gone.local_addr().unwrap();
    drop(gone);
    assert_eq!(
        get(at, "/").await.unwrap_err(),
        HttpError::Unreachable(None)
    );
}
