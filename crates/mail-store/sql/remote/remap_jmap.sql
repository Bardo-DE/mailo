-- Moves a row, with its message, thread id and tombstone, to another address; a row already there goes.
UPDATE OR REPLACE remote_jmap SET account = ?, email_id = ? WHERE account = ? AND email_id = ?
