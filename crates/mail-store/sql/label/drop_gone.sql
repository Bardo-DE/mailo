DELETE FROM label
WHERE account = ? AND origin = 'provider'
  AND NOT EXISTS (SELECT 1 FROM folder WHERE folder.account = label.account AND folder.path = label.name)
  AND NOT EXISTS (SELECT 1 FROM message_label WHERE message_label.label = label.id)
