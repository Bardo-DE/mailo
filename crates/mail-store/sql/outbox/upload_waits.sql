SELECT EXISTS (
  SELECT 1 FROM outbox
  WHERE account = ? AND kind = 'keep_draft' AND draft = ? AND superseded = 0 AND next_attempt > ?
)
