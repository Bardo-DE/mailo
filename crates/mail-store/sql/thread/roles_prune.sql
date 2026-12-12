DELETE FROM thread_role
WHERE thread = ?1 AND role NOT IN (SELECT role FROM message WHERE thread = ?1)
