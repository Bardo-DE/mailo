-- The drafts the person wrote whose send failed, with a failure not yet claimed for a notification.
SELECT id FROM draft
WHERE state = 'failed' AND automatic = 0 AND failure_said IS NOT failed_retry
ORDER BY updated_at, id
