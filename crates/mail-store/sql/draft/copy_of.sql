SELECT id, account, draft, remote, version, message_id, put, agreed, wanted
FROM draft_copy WHERE draft = ? ORDER BY id
