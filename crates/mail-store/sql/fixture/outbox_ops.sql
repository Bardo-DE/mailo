-- The operations queued for an account and still offered: an entry a later one replaced is not.
SELECT op FROM outbox WHERE account = ? AND superseded = 0 ORDER BY id
