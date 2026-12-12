UPDATE message SET starred = ?2 WHERE id = ?1 AND starred <> ?2 RETURNING thread
