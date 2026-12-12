SELECT fingerprint
FROM smime_cert
WHERE secret = 'held'
ORDER BY fingerprint
