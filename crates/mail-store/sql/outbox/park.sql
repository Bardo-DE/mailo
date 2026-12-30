-- One that waits on the person, marked so signing in finds it (unpark.sql). No attempt is
-- counted: the count says whether the server may already have heard of it (withdrawable.sql).
UPDATE outbox SET parked = 1, next_attempt = ?, last_error = ?, begun = 0 WHERE id = ?
