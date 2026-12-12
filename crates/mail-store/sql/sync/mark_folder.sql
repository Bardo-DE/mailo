-- Sets the marks given (not NULL) of a scope that has a cursor.
UPDATE sync_state SET
  flags_swept_at = coalesce(?3, flags_swept_at),
  expunges_swept_at = coalesce(?4, expunges_swept_at),
  held_through = coalesce(?5, held_through)
WHERE account = ?1 AND folder = ?2
