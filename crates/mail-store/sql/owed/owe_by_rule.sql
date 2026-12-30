INSERT INTO server_owed (account, what, change) SELECT account, 'rules', 1 FROM rule WHERE id = ?
ON CONFLICT (account, what) DO UPDATE SET
  change = change + 1, failures = 0, again = 'now', retry_at = NULL, detail = NULL,
  refusal = CASE refusal WHEN 'no_service' THEN refusal END
