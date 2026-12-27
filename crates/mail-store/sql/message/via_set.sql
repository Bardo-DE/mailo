-- A list's copy stands over any other, and either over none.
UPDATE message SET via_list = ?2
WHERE id = ?1 AND (via_list IS NULL OR via_list < ?2)
RETURNING thread
