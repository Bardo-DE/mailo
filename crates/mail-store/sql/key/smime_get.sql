SELECT fingerprint, subject, issuer, serial, not_before, not_after, der, source, trust, secret, first_seen, last_seen
FROM smime_cert
WHERE fingerprint = ?
