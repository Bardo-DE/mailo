INSERT INTO message (
  id, account, thread, key_rfc, key_gmail, key_synthetic, rfc_message_id, in_reply_to,
  date, subject, from_name, from_email, read, starred, flag_hue, role, raw, body_text,
  size, server_size, stored_at, binned_at
) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, NULL, ?, ?)
