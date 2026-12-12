INSERT INTO template (id, account, identity, name, subject, body_text, body_html, receipt, openpgp, smime, updated_at)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (id) DO UPDATE SET
  account = excluded.account, identity = excluded.identity, name = excluded.name,
  subject = excluded.subject, body_text = excluded.body_text, body_html = excluded.body_html,
  receipt = excluded.receipt, openpgp = excluded.openpgp, smime = excluded.smime,
  updated_at = excluded.updated_at
