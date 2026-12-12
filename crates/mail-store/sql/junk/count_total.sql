INSERT INTO junk_total (account, spam, ham) VALUES (?, ?, ?)
ON CONFLICT (account) DO UPDATE SET spam = spam + excluded.spam, ham = ham + excluded.ham
