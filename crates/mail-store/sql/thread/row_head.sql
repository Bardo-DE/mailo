SELECT t.id, t.account, t.snoozed_until, t.pin_rank, t.muted, t.follow_up_at, t.follow_up_set,
       t.follow_up_returned, t.message_count, t.unread_count, t.starred_count, t.attached_count,
       t.last_date, t.newest, t.oldest, t.subject, t.sort_subject, t.sort_sender, t.size,
       t.flag_hue, t.reply_marks, n.from_name AS newest_from_name, n.from_email AS newest_from_email,
       substr(n.body_text, 1, 512) AS preview,
       (SELECT group_concat(r.role) FROM thread_role r WHERE r.thread = t.id) AS roles,
       (SELECT group_concat(hex(l.label)) FROM thread_label l WHERE l.thread = t.id) AS labels
FROM thread t
JOIN message n ON n.id = t.newest
