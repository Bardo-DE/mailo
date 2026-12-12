-- As put_folder, for the cursor of the whole account.
INSERT INTO sync_state (account, folder, cursor, synced_at) VALUES (?1, NULL, ?2, ?3)
ON CONFLICT (account) WHERE folder IS NULL DO UPDATE SET
  cursor = excluded.cursor, synced_at = excluded.synced_at
WHERE sync_state.cursor IS NOT excluded.cursor OR sync_state.synced_at < ?4
