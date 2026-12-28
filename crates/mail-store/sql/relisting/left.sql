SELECT message FROM relisting
WHERE folder = ?
  AND message NOT IN (SELECT message FROM remote_graph WHERE message IS NOT NULL)
  AND message NOT IN (SELECT message FROM unplaced)
  AND message NOT IN (SELECT message FROM outbox_message)
