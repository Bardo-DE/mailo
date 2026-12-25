INSERT OR IGNORE INTO phishing_report (message) SELECT id FROM message WHERE id = ?
