SELECT hex(l.label) AS member, count(*) AS unread
FROM thread t
JOIN thread_label l ON l.thread = t.id
WHERE t.unread_count > 0
