SELECT message, name, mime, size, content_id, inline, blob, part_in_raw, remote_section
FROM attachment WHERE message = ? ORDER BY position
