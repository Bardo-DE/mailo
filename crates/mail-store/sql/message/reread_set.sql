UPDATE message SET subject = ?2, from_name = ?3, body_text = ?4 WHERE id = ?1 RETURNING thread
