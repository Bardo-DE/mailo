# mailo-reader

How a received message becomes what is read in mailo, with no I/O: untrusted HTML sanitized for
a sandboxed frame and lowered to blocks, plain text and `format=flowed` read as the sender
meant, a reply's quoted tail folded, the script a message is written in, and the printed page.
Nothing here opens a file, reads a clock or draws a window.

This is mailo's policy over two libraries any mail program can use on their own:
[`mailo-sanitize`](https://crates.io/crates/mailo-sanitize) makes untrusted HTML safe, and
[`mailo-quote`](https://crates.io/crates/mailo-quote) finds a reply's quoted tail. What is
mailo's, and so is here: the names it reserves for its own elements, the few styles its composer
keeps, the words on the fold's toggle, block lowering, the reader's frame and the printed page.

The sanitizer is built for showing untrusted mail. Its output carries no script, no event
handler, no `javascript:` URL, and, with remote images blocked, nothing that fetches from the
network.

```rust
use mail_mime::parse;
use mail_reader::{SanitizePolicy, sanitize};

let raw = b"From: Ada <ada@example.test>\r\n\
Subject: Minutes\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p onclick=\"steal()\">See <img src=\"https://tracker.test/p.gif\"> the notes.</p>\r\n";

let message = parse(raw).expect("a message");
assert_eq!(message.subject, "Minutes");

let html = message.html.expect("an HTML body");
let safe = sanitize(&html, SanitizePolicy::CURRENT).expect("within the limits");
assert!(!safe.as_str().contains("onclick"));
assert!(!safe.as_str().contains("tracker.test"));
```

Part of [mailo](https://github.com/Bardo-DE/mailo). Licensed under MIT or Apache-2.0, at your
option.
