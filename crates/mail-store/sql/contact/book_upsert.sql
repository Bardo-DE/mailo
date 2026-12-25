INSERT INTO address_book (url, token, account, login, name, source, read_only)
VALUES (?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (url) DO UPDATE SET
  token = excluded.token,
  account = excluded.account,
  login = excluded.login,
  name = excluded.name,
  source = excluded.source,
  read_only = excluded.read_only
