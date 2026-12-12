DELETE FROM thread_label
WHERE thread = ?1
  AND label NOT IN (
    SELECT l.label FROM message m JOIN message_label l ON l.message = m.id WHERE m.thread = ?1
  )
