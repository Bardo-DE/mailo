SELECT b.size AS size, substr(i.bytes, 1, ?2) AS bytes
FROM blob b LEFT JOIN blob_inline i ON i.hash = b.hash
WHERE b.hash = ?1
