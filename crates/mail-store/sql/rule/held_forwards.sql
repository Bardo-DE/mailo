SELECT id, account, message, recipient, subject, rule, held_at
FROM held_forward WHERE account = ? ORDER BY id
