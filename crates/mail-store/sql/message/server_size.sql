UPDATE message SET server_size = ?2, size = max(size, ?2) WHERE id = ?1 RETURNING thread
