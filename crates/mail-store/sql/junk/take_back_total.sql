UPDATE junk_total SET spam = max(spam - ?2, 0), ham = max(ham - ?3, 0) WHERE account = ?1
