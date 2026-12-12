SELECT id, address, description, incoming, outgoing, auth, caps, send_limit, paused, keep_labels,
       notify_from, pass_done_at, pass_failed_at, pass_failed_why, created_at
FROM account
ORDER BY created_at, id
