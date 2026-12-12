SELECT id, account, identity, subject, in_reply_to, forward_of, body_text, body_html, state, state_at, failed_reason, failed_retry, sent_message, updated_at, receipt, openpgp, smime, priority, delivery, automatic
FROM draft
WHERE account = ?
ORDER BY updated_at DESC, id
