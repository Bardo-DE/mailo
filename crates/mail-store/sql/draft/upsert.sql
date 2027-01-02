INSERT INTO draft (id, account, identity, subject, in_reply_to, forward_of, body_text, body_html, state, state_at, failed_reason, failed_retry, sent_message, updated_at, receipt, openpgp, smime, priority, delivery, automatic)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT (id) DO UPDATE SET
  account = excluded.account, identity = excluded.identity, subject = excluded.subject,
  in_reply_to = excluded.in_reply_to, forward_of = excluded.forward_of,
  body_text = excluded.body_text, body_html = excluded.body_html, state = excluded.state,
  state_at = excluded.state_at, failed_reason = excluded.failed_reason,
  failed_retry = excluded.failed_retry, sent_message = excluded.sent_message,
  updated_at = excluded.updated_at, receipt = excluded.receipt, openpgp = excluded.openpgp,
  smime = excluded.smime, priority = excluded.priority, delivery = excluded.delivery,
  automatic = excluded.automatic,
  -- A draft taken up again, or sent, has its next failure to say.
  failure_said = CASE WHEN excluded.state IN ('editing','queued','scheduled','sent') THEN NULL ELSE failure_said END
