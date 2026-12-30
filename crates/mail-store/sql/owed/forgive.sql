UPDATE server_owed SET failures = 0, again = 'now', retry_at = NULL, detail = NULL,
  refusal = CASE refusal WHEN 'no_service' THEN refusal END
WHERE account = ? AND taken < change
