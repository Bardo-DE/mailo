UPDATE contact_source SET
  ran_at = ?,
  done_at = COALESCE(?, done_at),
  failure = ?,
  why = ?,
  failures = CASE WHEN ? IS NULL THEN 0 ELSE failures + 1 END,
  claimed_till = NULL
WHERE id = ?
