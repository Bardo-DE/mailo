INSERT INTO smime_cert (fingerprint, subject, issuer, serial, not_before, not_after, der, source, trust, secret, first_seen, last_seen)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (fingerprint) DO UPDATE SET
  subject = excluded.subject,
  issuer = excluded.issuer,
  serial = excluded.serial,
  not_before = excluded.not_before,
  not_after = excluded.not_after,
  der = excluded.der,
  source = excluded.source,
  trust = excluded.trust,
  secret = excluded.secret,
  first_seen = excluded.first_seen,
  last_seen = excluded.last_seen
