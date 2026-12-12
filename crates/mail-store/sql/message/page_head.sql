SELECT x.id AS id
FROM message x
JOIN thread t ON t.id = x.thread
JOIN message n ON n.id = t.newest
