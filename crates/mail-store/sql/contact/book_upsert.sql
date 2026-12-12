INSERT INTO address_book (url, token, account, login) VALUES (?, ?, ?, ?)
ON CONFLICT (url) DO UPDATE SET
  token = excluded.token,
  account = excluded.account,
  login = excluded.login
