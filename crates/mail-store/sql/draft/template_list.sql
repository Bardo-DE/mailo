SELECT id, account, identity, name, subject, body_text, body_html, receipt, openpgp, smime, updated_at
FROM template
WHERE account = ?
ORDER BY name COLLATE NOCASE, id
