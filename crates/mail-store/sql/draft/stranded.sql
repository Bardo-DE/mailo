SELECT id FROM draft
WHERE account = ? AND state = 'sending'
  AND NOT EXISTS (SELECT 1 FROM outbox WHERE outbox.draft = draft.id)
