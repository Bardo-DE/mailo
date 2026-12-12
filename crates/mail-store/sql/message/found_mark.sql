UPDATE message SET found_at = coalesce(found_at, ?2) WHERE id = ?1
