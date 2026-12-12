UPDATE message SET binned_soon = 1, binned_at = coalesce(binned_at, ?2)
WHERE id = ?1 AND role = 'trash'
