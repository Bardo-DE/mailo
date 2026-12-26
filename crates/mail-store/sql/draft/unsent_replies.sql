SELECT message.thread AS thread, draft.state AS state, draft.state_at AS state_at, draft.failed_reason AS failed_reason, draft.failed_retry AS failed_retry, draft.sent_message AS sent_message
FROM draft JOIN message ON message.id = draft.in_reply_to
WHERE draft.state <> 'sent' AND draft.automatic = 0 AND message.account = ?
