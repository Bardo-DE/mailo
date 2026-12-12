SELECT fingerprint, key, source, trust, secret, first_seen, last_seen, created, expires
FROM pgp_key
ORDER BY fingerprint
