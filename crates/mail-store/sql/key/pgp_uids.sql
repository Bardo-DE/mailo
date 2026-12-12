SELECT uid
FROM pgp_key_uid
WHERE fingerprint = ?
ORDER BY position
