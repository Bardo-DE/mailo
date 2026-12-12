SELECT key_id
FROM pgp_key_id
WHERE fingerprint = ?
ORDER BY rowid
