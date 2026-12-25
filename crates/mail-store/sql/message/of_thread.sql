SELECT id, account, thread, key_rfc, key_gmail, key_synthetic, rfc_message_id, in_reply_to,
       date, subject, from_name, from_email, read, starred, flag_hue, reply_marks, role, raw, body_text,
       size, server_size, stored_at
FROM message
WHERE thread = ?
ORDER BY date, id
