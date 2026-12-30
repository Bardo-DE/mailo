-- One that waits on the person. No attempt is counted, so it is the only kind of row with an
-- error and none, which is how signing in finds it (unpark.sql); and its backoff starts afresh
-- once they have answered.
UPDATE outbox SET attempts = 0, next_attempt = ?, last_error = ?, begun = 0 WHERE id = ?
