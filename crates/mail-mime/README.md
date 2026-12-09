# mailo-mime

mailo's side of reading and writing email: MIME parsing into mailo's own values (`Parsed`,
`Posting`, drafts, Graph bodies, the reconstructed message of an IMAP fetch), message building,
and the answers to a read receipt and a calendar invitation. Not published: it names
`mailo-domain`.

What a message's headers say on their own is [`mailo-headers`](../mail-headers)'s, and the BIMI
record [`mailo-bimi`](../mail-bimi)'s. Signing and sealing are `mailo-crypto`'s. Bytes in,
values out: nothing here opens a socket or reads a file.

```rust
use mail_mime::parse;

let raw = b"From: Ada <ada@example.test>\r\n\
Subject: Minutes\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>See the notes.</p>\r\n";

let message = parse(raw).expect("a message");
assert_eq!(message.subject, "Minutes");
assert!(message.html.is_some());
```

What a parsed message shows (sanitizing, blocks, the printed page) is
`mailo-reader`'s.

Part of [mailo](https://github.com/Bardo-DE/mailo). Licensed under MIT or Apache-2.0, at your
option.
