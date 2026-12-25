SELECT id, kind, account, url, login, enabled, ran_at, done_at, failure, why, failures
FROM contact_source
WHERE id = ?
