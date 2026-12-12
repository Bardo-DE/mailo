INSERT OR IGNORE INTO thread (
  id, account, message_count, unread_count, starred_count, attached_count, last_date,
  newest, oldest, subject, sort_subject, sort_sender, size, flag_hue
) VALUES (?, ?, 0, 0, 0, 0, ?, ?, ?, ?, ?, ?, 0, NULL)
