UPDATE server_owed SET failures = 0, again = 'now', retry_at = NULL, refusal = NULL, detail = NULL
WHERE account = ? AND taken < change
