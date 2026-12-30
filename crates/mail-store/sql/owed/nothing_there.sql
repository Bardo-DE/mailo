UPDATE server_owed SET
  change = taken, failures = 0, again = 'now', retry_at = NULL, refusal = 'no_service', detail = NULL
WHERE account = ? AND what = ? AND change = ? AND taken = 0
