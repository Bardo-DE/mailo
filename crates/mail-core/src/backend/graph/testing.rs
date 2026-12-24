//! Graph played by a listener in this process, for the tests beside each part.

use super::Graph;
use crate::secrets::{Credential, Held, SecretText};
use jiff::Timestamp;
use mail_domain::{AccountCaps, presets};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What was asked, each as `(METHOD path, the whole request)`.
pub(super) type Asked = Arc<Mutex<Vec<(String, String)>>>;

pub(super) fn now() -> Timestamp {
    Timestamp::UNIX_EPOCH
}

pub(super) fn caps() -> AccountCaps {
    presets::receive_through_graph(presets::microsoft_preset("me@example.test", now()))
        .expected_caps
}

pub(super) fn requests(asked: &Asked) -> Vec<String> {
    let asked = asked.lock().unwrap();
    asked.iter().map(|(line, _)| line.clone()).collect()
}

/// A mailbox with `caps` behind `script`, which answers `METHOD path` with a status and a body.
pub(super) async fn graph(
    caps: AccountCaps,
    script: impl Fn(&str) -> (&'static str, String) + Send + Sync + 'static,
) -> (Graph, Asked) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let me = format!("http://{}/v1.0/me", listener.local_addr().unwrap());
    let asked = Asked::default();
    let seen = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let request = whole(&mut sock).await;
            let line: Vec<&str> = request.split_whitespace().take(2).collect();
            let line = line.join(" ");
            let (status, body) = script(&line);
            seen.lock().unwrap().push((line, request));
            let answer = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    let account =
        mail_domain::id::account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"));
    let token = Credential::OAuth {
        access: SecretText::new("token-1".to_owned()),
        refresh: SecretText::new("r1".to_owned()),
        expires_at: Timestamp::MAX,
        granted: None,
    };
    let graph = Graph::new(account, caps, Arc::new(Held::new(token))).unwrap();
    (graph.at(me), asked)
}

/// One request, read to the end of the body its head declares.
async fn whole(sock: &mut tokio::net::TcpStream) -> String {
    let mut seen = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = sock.read(&mut buf).await.unwrap();
        seen.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&seen).into_owned();
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|n| n.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if seen.len() >= end + 4 + length {
                return text;
            }
        }
        assert!(n > 0, "the request ended before it was whole");
    }
}
