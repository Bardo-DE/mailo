SELECT der
FROM smime_cert_chain
WHERE cert = ?
ORDER BY position
