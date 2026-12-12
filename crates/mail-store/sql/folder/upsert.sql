-- What a listing says of a folder; its role and whether the person picked it are not the listing's.
INSERT INTO folder (account, path, delimiter, special_use, subscribed, holds_mail, listed)
VALUES (?, ?, ?, ?, ?, ?, 1)
ON CONFLICT (account, path) DO UPDATE SET
  delimiter = excluded.delimiter,
  special_use = excluded.special_use,
  subscribed = excluded.subscribed,
  holds_mail = excluded.holds_mail,
  listed = 1
