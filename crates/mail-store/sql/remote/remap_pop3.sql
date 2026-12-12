-- Moves a row, with its message, thread id and tombstone, to another address; a row already there goes.
UPDATE OR REPLACE remote_pop3 SET account = ?, uidl = ? WHERE account = ? AND uidl = ?
