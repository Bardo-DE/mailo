-- Those parked for the person to sign in or allow Mail again (park.sql), due now. One never
-- tried, a message to be sent later among them, has no error and keeps its time.
UPDATE outbox SET next_attempt = ?2
WHERE account = ?1 AND superseded = 0 AND attempts = 0 AND last_error IS NOT NULL
  AND next_attempt > ?2
