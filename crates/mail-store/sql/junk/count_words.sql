INSERT INTO junk_word (account, word, spam, ham)
SELECT ?1, word, ?3, ?4 FROM junk_learned_word WHERE message = ?2
ON CONFLICT (account, word) DO UPDATE SET spam = spam + excluded.spam, ham = ham + excluded.ham
