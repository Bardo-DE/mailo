INSERT OR IGNORE INTO thread_label (thread, label)
SELECT DISTINCT ?1, l.label FROM message m JOIN message_label l ON l.message = m.id WHERE m.thread = ?1
