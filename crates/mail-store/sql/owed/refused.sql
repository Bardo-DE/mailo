UPDATE server_owed SET
  failures = failures + 1, again = ?, retry_at = ?, refusal = ?, detail = ?
WHERE account = ? AND what = ? AND change = ? AND taken < change
