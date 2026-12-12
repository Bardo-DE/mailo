INSERT INTO pgp_key (fingerprint, key, source, trust, secret, first_seen, last_seen, created, expires)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (fingerprint) DO UPDATE SET
  key = excluded.key,
  source = excluded.source,
  trust = excluded.trust,
  secret = excluded.secret,
  first_seen = excluded.first_seen,
  last_seen = excluded.last_seen,
  created = excluded.created,
  expires = excluded.expires
