SELECT a.message, a.name, a.mime, a.size, a.content_id, a.inline, a.blob, a.part_in_raw,
       a.remote_section
FROM message m
JOIN attachment a ON a.message = m.id
WHERE m.thread = ?
ORDER BY a.message, a.position
