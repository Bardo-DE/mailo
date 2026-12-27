-- Messages held whole whose list headers have not been read, past the id given.
SELECT id, raw FROM message
WHERE via_list IS NULL AND raw IS NOT NULL AND id > ?1
ORDER BY id
LIMIT ?2
