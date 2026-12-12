UPDATE message
SET rfc_message_id = ?2, in_reply_to = ?3, date = ?4, subject = ?5, from_name = ?6, from_email = ?7,
    raw = coalesce(?8, raw),
    body_text = CASE WHEN ?8 IS NULL THEN body_text ELSE ?9 END
WHERE id = ?1
RETURNING thread
