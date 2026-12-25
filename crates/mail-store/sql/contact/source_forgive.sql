UPDATE contact_source SET ran_at = NULL, failure = NULL, why = NULL, failures = 0
WHERE account = ? AND failure IS NOT NULL
