UPDATE message SET raw = ?2, body_text = ?3 WHERE id = ?1 RETURNING thread
