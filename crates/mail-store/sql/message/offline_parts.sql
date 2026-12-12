SELECT count(*) AS parts, coalesce(sum(a.size), 0) AS bytes
FROM attachment a
JOIN message m ON m.id = a.message
WHERE a.remote_section IS NOT NULL AND m.account = ?
