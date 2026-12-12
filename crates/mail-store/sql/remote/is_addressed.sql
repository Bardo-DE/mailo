SELECT EXISTS (SELECT 1 FROM remote_imap WHERE message = ?1)
    OR EXISTS (SELECT 1 FROM remote_pop3 WHERE message = ?1)
    OR EXISTS (SELECT 1 FROM remote_graph WHERE message = ?1)
    OR EXISTS (SELECT 1 FROM remote_jmap WHERE message = ?1) AS addressed
