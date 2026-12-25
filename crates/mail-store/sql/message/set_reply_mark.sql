UPDATE message SET reply_marks = (reply_marks & ~?2) | ?3
WHERE id = ?1 AND (reply_marks & ?2) <> ?3 RETURNING thread
