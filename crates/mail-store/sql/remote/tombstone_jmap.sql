-- A message deleted here: its address stays, as a tombstone, until the server drops it.
UPDATE remote_jmap SET message = NULL, gone = 1, deleting = ?1 WHERE message = ?2
