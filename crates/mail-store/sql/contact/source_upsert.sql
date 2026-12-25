INSERT INTO contact_source (id, kind, account, url, login, enabled) VALUES (?, ?, ?, ?, ?, ?)
ON CONFLICT (id) DO UPDATE SET
  account = excluded.account,
  url = excluded.url,
  login = excluded.login,
  enabled = excluded.enabled
