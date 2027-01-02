-- A draft taken up again, or sent, has its next failure to say.
UPDATE draft SET state = ?1, state_at = ?2, failed_reason = ?3, failed_retry = ?4, sent_message = ?5, updated_at = ?6,
  failure_said = CASE WHEN ?1 IN ('editing','queued','scheduled','sent') THEN NULL ELSE failure_said END
WHERE id = ?7
