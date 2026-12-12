SELECT email
FROM pgp_key_email
WHERE fingerprint = ?
ORDER BY rowid
