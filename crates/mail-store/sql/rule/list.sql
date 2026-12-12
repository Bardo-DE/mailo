SELECT id, account, name, position, state, filter, actions, after, made_at, reply_days
FROM rule
WHERE account = ?
ORDER BY position, name
