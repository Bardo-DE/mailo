INSERT INTO thread (id, account, message_count, unread_count, starred_count, attached_count,
  last_date, newest, oldest, subject, sort_subject, sort_sender, size)
VALUES (?1, ?2, 0, 0, 0, 0, 0, ?1, ?1, '', '', '', 0)
