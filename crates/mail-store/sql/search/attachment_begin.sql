INSERT INTO attachment_text (message, position, tries, done)
SELECT message, position, 1, 0 FROM attachment WHERE message = ? AND position = ?
ON CONFLICT (message, position) DO UPDATE SET tries = tries + 1
