SELECT r.role AS member, count(*) AS unread
FROM thread t
JOIN thread_role r ON r.thread = t.id
WHERE t.unread_count > 0
