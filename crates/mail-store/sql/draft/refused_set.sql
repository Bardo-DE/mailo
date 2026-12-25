INSERT INTO draft_refused (account, remote, version, waits_message, waits_identities)
VALUES (?, ?, ?, ?, ?)
ON CONFLICT (account, remote) DO UPDATE SET
  version = excluded.version,
  waits_message = excluded.waits_message, waits_identities = excluded.waits_identities
