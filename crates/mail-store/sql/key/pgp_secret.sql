SELECT fingerprint
FROM pgp_key
WHERE secret = 'held'
ORDER BY fingerprint
