DELETE FROM opened WHERE opened_at < ? RETURNING thread
