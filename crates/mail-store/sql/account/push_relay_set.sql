INSERT INTO graph_push (account, relay)
SELECT ?, ? WHERE EXISTS (SELECT 1 FROM account WHERE id = ?)
ON CONFLICT (account) DO UPDATE SET relay = excluded.relay
