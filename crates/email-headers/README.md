# email-headers

What an email's header block says, with no I/O: the fields as bytes (so a message can be given
back byte for byte), header fields written in a legacy 8-bit charset, `List-Unsubscribe` and
`List-Post` (RFC 2369, 8058, 2919), `Authentication-Results` (RFC 8601), read-receipt requests
(RFC 8098) and `mailto:` links (RFC 6068). Every reader takes bytes or text and returns plain
values; nothing here opens a socket, reads a file or sends anything.

```rust
use email_headers::{AuthResult, AuthenticationResults, ListHeaders, Trusted, Unsubscribe};

let raw = b"Authentication-Results: mx.example.test; dkim=pass header.d=news.test;\r\n \
            dmarc=pass header.from=news.test\r\n\
            From: News <hello@news.test>\r\n\
            List-Unsubscribe: <https://news.test/u/1>, <mailto:leave@news.test>\r\n\
            List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\
            \r\n\
            body\r\n";

// Believe only the field the receiving provider wrote.
let results = AuthenticationResults::read(raw, &Trusted::authserv_ids(["example.test"])).unwrap();
assert_eq!(results.dkim.as_ref().unwrap().result, AuthResult::Pass);
assert!(results.dmarc_passed_for("news.test"));

// The ways out of a list: a page is shown, never fetched.
let list = ListHeaders::from_message(raw);
assert!(matches!(list.preferred(), Some(Unsubscribe::OneClick { .. })));
```

## What is decided

- **Whose word it is.** An `Authentication-Results` field is plain text anyone can write.
  [`Trusted`] names which server's field to believe, by authserv-id, and every other field is
  ignored whatever it says.
- **One-click unsubscribe** is offered only for an `https:` URL with a host and no credentials
  ([`HttpsUrl`]), and only when the message says `List-Unsubscribe=One-Click`. A link that is
  only a page is reported and never fetched. This crate does not make requests: a program that
  `POST`s to a sender's URL should refuse private and loopback addresses itself, since the URL
  came from a stranger.
- **`mailto:` links** keep `to`, `cc`, `bcc`, `subject` and `body` and drop every other field,
  as RFC 6068 advises. A line break in a subject becomes a space.
- **A request for a receipt** that names more than four addresses is read as no request, and a
  disposition notification is never answered (RFC 8098 §3).
- **Limits.** [`Limits`] bounds what is read: header bytes, URIs per field, the length of a link,
  recipients, `Authentication-Results` fields, receipt addresses and the bytes the charset
  detector is shown. The defaults are generous for real mail.

Never a panic: every byte reaching this crate came from a stranger. Errors are one [`Error`]
with a [`kind`](Error::kind) to branch on.

Part of [mailo](https://github.com/Bardo-DE/mailo). Licensed under MIT or Apache-2.0, at your
option.
