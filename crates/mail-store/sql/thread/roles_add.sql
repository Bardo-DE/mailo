INSERT OR IGNORE INTO thread_role (thread, role)
SELECT DISTINCT ?1, role FROM message WHERE thread = ?1
