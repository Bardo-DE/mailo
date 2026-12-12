-- The row at one address: its message, thread id, the deletion it waits on and whether it is a tombstone.
SELECT message, thrid, deleting, gone FROM remote_imap WHERE folder = ? AND uidvalidity = ? AND uid = ?
