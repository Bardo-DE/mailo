-- A message queued work names, or a move lost, is looked at again by a later listing.
DELETE FROM relisting
WHERE folder = ?
  AND message NOT IN (SELECT message FROM unplaced)
  AND message NOT IN (SELECT message FROM outbox_message)
