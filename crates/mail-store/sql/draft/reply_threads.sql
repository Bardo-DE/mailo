SELECT DISTINCT message.thread
FROM draft JOIN message ON message.id = draft.in_reply_to
WHERE draft.state IN ('editing', 'failed') AND draft.automatic = 0 AND message.account = ?
