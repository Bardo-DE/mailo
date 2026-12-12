-- As mark_folder, for the whole account.
UPDATE sync_state SET
  flags_swept_at = coalesce(?2, flags_swept_at),
  expunges_swept_at = coalesce(?3, expunges_swept_at),
  held_through = coalesce(?4, held_through)
WHERE account = ?1 AND folder IS NULL
