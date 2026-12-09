# email-crypto

OpenPGP (RFC 9580) with PGP/MIME (RFC 3156), S/MIME 4.0 (RFC 8551), and the Verified Mark
Certificate check behind BIMI logos, for email. Sans-I/O: bytes in, values out. Nothing here
opens a socket, reads a file or asks the clock; the random number generator and every instant
are arguments.

A message is built and parsed with the mail library of your choice (it reads and writes the
header block through [`email-headers`](https://crates.io/crates/email-headers)); this
crate signs, encrypts, verifies and opens the bytes it made, as PGP/MIME or as S/MIME. It reports
facts (a good signature names its signer; every verdict and reason is a typed value that also
prints as plain words); whom to trust, where a key came from and what to do
about a failure are the caller's.

```rust
# #[cfg(feature = "openpgp")]
# fn main() -> email_crypto::Result<()> {
use email_crypto::Timestamp;
use email_crypto::openpgp::{self, Keys, Options, Unlocking, Verification};
use rand::rngs::OsRng;

let now = Timestamp::now();
let key = openpgp::generate("Ada <ada@example.org>", now, &mut OsRng)?;
let message = b"From: ada@example.org\r\nTo: bob@example.org\r\nSubject: Hi\r\n\
                Message-ID: <1@example.org>\r\nMIME-Version: 1.0\r\n\
                Content-Type: text/plain; charset=utf-8\r\n\r\nHello\r\n";

let signer = Unlocking::new(key.clone(), "");
let signed = openpgp::sign(message, &signer, now, &Options::default(), &mut OsRng)?;

let keys = Keys::new(vec![key.public()], vec![]);
let opened = openpgp::open(&signed, &keys).expect("a PGP/MIME message");
assert!(matches!(opened.verification, Verification::Good { .. }));
assert!(opened.verification.to_string().starts_with("good signature from key"));
# Ok(())
# }
# #[cfg(not(feature = "openpgp"))]
# fn main() {}
```

## Features

None is on by default; the crypto stack is about twenty crates, so a dependent names the half it
uses. With none on, the plain types a program keeps are still there: `openpgp::Fingerprint`,
`openpgp::KeyId`, `openpgp::autocrypt::PreferEncrypt`, `smime::Fingerprint` and `Coverage`.

- `openpgp`: keys, `sign`, `encrypt`, `sign_and_encrypt` and `open` for PGP/MIME and inline PGP
  (rPGP), Autocrypt, and Web Key Directory addresses.
- `smime`: the same with S/MIME (CMS) and PKCS#12 identities. Independent of `openpgp`.
- `vmc`: the BIMI Verified Mark Certificate check. Brings `smime` in.
- `serde`: `Serialize` and `Deserialize` for those plain types. The fingerprints and the key id
  are written as upper-case hex text and read back from hex in either case; `Coverage` and
  `PreferEncrypt` as snake_case names. Needs neither format.
- `testing`: throwaway certificate authorities and fixtures for tests. Test-only and outside
  semver: its items may change in any release.

## Untrusted input

Every parser takes bytes a stranger may have sent. Sizes, part counts, key and certificate
counts, RSA modulus sizes and PKCS#12 key-derivation work are bounded by [`Limits`], whose
defaults suit real mail; the `*_with` functions take another. Nesting depth is fixed. No parser
panics: a failure is an [`Error`] whose `kind()` a caller can branch on.

## Secrets

A `Passphrase` is wiped when dropped and never printed. `Debug` of a secret key, a private key
or an identity prints what it is and nothing of its material.

## License

MIT or Apache-2.0, at your option.
