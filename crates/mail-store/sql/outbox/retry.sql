UPDATE outbox SET attempts = attempts + 1, next_attempt = ?, last_error = ?, begun = 0 WHERE id = ?
