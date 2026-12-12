SELECT cursor, held_through, synced_at, flags_swept_at, expunges_swept_at FROM sync_state WHERE account = ? AND folder IS NULL
