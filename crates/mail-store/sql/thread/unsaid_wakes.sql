-- The threads whose snooze has ended by the time given and has not been claimed for a notification.
SELECT id FROM thread
WHERE snoozed_until IS NOT NULL AND snoozed_until <= ? AND snooze_said IS NOT snoozed_until
ORDER BY snoozed_until, id
