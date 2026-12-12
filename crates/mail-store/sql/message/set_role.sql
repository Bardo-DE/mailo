UPDATE message
SET role = ?2,
    binned_at = CASE WHEN ?2 IN ('trash', 'spam') THEN ?3 ELSE NULL END,
    binned_soon = 0
WHERE id = ?1 AND role <> ?2
RETURNING thread
