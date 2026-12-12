-- Moves a row, with its message, thread id and tombstone, to another address; a row already there goes.
UPDATE OR REPLACE remote_imap SET folder = ?, uidvalidity = ?, uid = ? WHERE folder = ? AND uidvalidity = ? AND uid = ?
