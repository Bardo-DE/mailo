-- Which ending of a conversation's snooze has been claimed for a notification, and which failure of
-- a draft's send, so that each is said once. What had ended or failed before counts as said.
ALTER TABLE thread ADD COLUMN snooze_said INTEGER;
UPDATE thread SET snooze_said = snoozed_until WHERE snoozed_until <= unixepoch() * 1000;

ALTER TABLE draft ADD COLUMN failure_said TEXT;
UPDATE draft SET failure_said = failed_retry WHERE state = 'failed';
