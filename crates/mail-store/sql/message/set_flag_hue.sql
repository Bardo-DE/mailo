UPDATE message SET flag_hue = ?2 WHERE id = ?1 AND flag_hue <> ?2 RETURNING thread
