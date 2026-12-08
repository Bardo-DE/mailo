# mailo-crypto

OpenPGP and S/MIME for email, and the Verified Mark Certificate check behind BIMI logos. Bytes
in, values out: nothing here opens a socket, reads a file or asks the clock; the random number
generator and every instant are arguments.

A message is built or parsed with [`mailo-mime`](https://crates.io/crates/mailo-mime); this crate
signs, seals, verifies and opens the bytes it made, as PGP/MIME or as S/MIME.

## Plain types

The crate depends on no application vocabulary. What it reports are facts, in types named by the
standards they come from:

- `openpgp::Fingerprint` and `openpgp::KeyId` (RFC 9580 section 5.5.4); `smime::Fingerprint`, the
  SHA-256 of a certificate's DER encoding.
- `openpgp::Verification` and `openpgp::Encryption`, and `smime::Verification`,
  `smime::Encryption`, `smime::BadSignature` and `smime::CertProblem` (RFC 8551, RFC 8550): what
  checking a signature or opening a message found. A good signature names its signer; whether
  that signer is trusted is the caller's to decide, from its own records.
- `Coverage`: whether a signature covers the whole body or only part of it.
- `Operation`: sign, encrypt, or both, as `Sealing` is asked.
- `openpgp::PreferEncrypt`: Autocrypt Level 1's `prefer-encrypt` attribute.
- `CryptoError`: why a key, certificate or message could not be read or made.

## Features

- `openpgp`: signing, verifying, encrypting and decrypting with OpenPGP (rPGP), and Web Key
  Directory addresses.
- `smime`: the same with S/MIME (CMS), reading PKCS#12 identities, and the mark certificate
  check (`vmc`). Brings `openpgp` in.
- `testing`: throwaway certificate authorities for tests.

All are off by default.

Part of [mailo](https://github.com/Bardo-DE/mailo). Licensed under MIT or Apache-2.0, at your
option.
