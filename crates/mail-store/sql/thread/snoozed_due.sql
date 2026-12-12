SELECT id FROM thread
WHERE snoozed_until IS NOT NULL AND snoozed_until <= ?
ORDER BY snoozed_until, id
