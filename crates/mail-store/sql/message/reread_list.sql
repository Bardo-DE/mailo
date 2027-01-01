-- Messages whose bytes are to be read again, past the id given.
SELECT id FROM message WHERE reread = 1 AND id > ?1 ORDER BY id LIMIT ?2
