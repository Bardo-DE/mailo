# mailo-bimi

Brand Indicators for Message Identification, with no I/O: the BIMI assertion record a domain
publishes at `default._bimi.<domain>`, and the rule that says whether the DMARC policy behind a
message is strict enough to show its sender's logo. The DNS lookups, the fetch of the logo and
the check of its certificate are yours; this reads the TXT strings you give it.

```rust
use mail_bimi::{BimiRecord, DmarcPolicy, DmarcRecord, enforced};

let txts = ["v=BIMI1; l=https://brand.example/logo.svg; a=https://brand.example/vmc.pem".to_owned()];
let record = BimiRecord::select(&txts).expect("one BIMI record").expect("a usable one");
assert_eq!(record.location.unwrap().as_str(), "https://brand.example/logo.svg");

let dmarc: DmarcRecord = "v=DMARC1; p=reject".parse().unwrap();
assert_eq!(dmarc.policy, DmarcPolicy::Reject);
assert!(enforced(Some(&dmarc), Some(&dmarc), true));
```

## What is decided

- `v=BIMI1` must come first and be exact; tag names are any case; tags this crate does not know
  are ignored; `l` and `a` appear at most once and are each empty or one `https:` URL with a host
  and no credentials. A comma-separated list (an older draft) is refused rather than guessed at.
- Several BIMI records at one name are none, as the draft has it; so are several DMARC records
  (RFC 7489 §6.6.3).
- A logo needs a DMARC policy at enforcement: `reject`, or `quarantine` applied to all mail
  (`pct=100`), for the author domain and the organisational domain ([`enforced`]). Whether the
  message passed DMARC for that domain is
  [`AuthenticationResults::dmarc_passed_for`](https://docs.rs/mailo-headers) in `mailo-headers`.
- A TXT string longer than [`MAX_RECORD_LEN`] is refused unread, and a name with more than
  [`MAX_RECORDS`] strings is read as having no record.

Part of [mailo](https://github.com/Bardo-DE/mailo). Licensed under MIT or Apache-2.0, at your
option.
