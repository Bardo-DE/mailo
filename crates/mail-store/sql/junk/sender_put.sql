INSERT OR REPLACE INTO junk_sender (message, address, verdict)
SELECT id, lower(from_email), ?2 FROM message WHERE id = ?1 AND from_email IS NOT NULL
