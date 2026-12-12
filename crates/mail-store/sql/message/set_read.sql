UPDATE message SET read = ?2 WHERE id = ?1 AND read <> ?2 RETURNING thread
