UPDATE attachment_text SET done = 1 WHERE message = ? AND position = ? RETURNING id
