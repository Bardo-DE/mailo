SELECT 1 FROM identity
WHERE account = ? AND lower(email) = lower(?) AND id IS NOT ?
LIMIT 1
