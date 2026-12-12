-- Rewritten when the cursor moved, or when the time it was written has gone stale (?5): a pass that
-- finds nothing new still says it ran, but not on every poll.
INSERT INTO sync_state (account, folder, cursor, synced_at) VALUES (?1, ?2, ?3, ?4)
ON CONFLICT (account, folder) WHERE folder IS NOT NULL DO UPDATE SET
  cursor = excluded.cursor, synced_at = excluded.synced_at
WHERE sync_state.cursor IS NOT excluded.cursor OR sync_state.synced_at < ?5
