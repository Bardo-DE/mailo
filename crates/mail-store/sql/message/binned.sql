SELECT id, thread, account, role, binned_at, binned_soon
FROM message
WHERE binned_at IS NOT NULL
ORDER BY binned_at, id
