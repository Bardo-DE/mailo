SELECT id, path, delimiter, special_use, role, role_picked, subscribed, holds_mail, listed
FROM folder
WHERE account = ? AND path = ?
