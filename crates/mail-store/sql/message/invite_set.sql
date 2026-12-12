UPDATE message
SET invite_answer = ?2, invite_sequence = ?3, invite_comment = ?4, invite_at = ?5
WHERE id = ?1
