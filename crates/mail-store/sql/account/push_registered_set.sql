-- A new key forgets the subscription made under the old one.
INSERT INTO graph_push (account, registered, key)
SELECT ?, ?, ? WHERE EXISTS (SELECT 1 FROM account WHERE id = ?)
ON CONFLICT (account) DO UPDATE SET
  registered = excluded.registered,
  key = excluded.key,
  subscription = NULL,
  expires = NULL
