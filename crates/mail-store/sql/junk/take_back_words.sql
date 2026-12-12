UPDATE junk_word SET spam = max(spam - ?3, 0), ham = max(ham - ?4, 0)
WHERE account = ?1 AND word IN (SELECT word FROM junk_learned_word WHERE message = ?2)
