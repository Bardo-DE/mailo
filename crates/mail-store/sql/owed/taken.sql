UPDATE server_owed SET
  taken = ?1, failures = 0, again = 'now', retry_at = NULL, refusal = NULL, detail = NULL
WHERE account = ?2 AND what = ?3 AND taken <> ?1
