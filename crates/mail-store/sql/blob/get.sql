SELECT b.size AS size, i.bytes AS bytes
FROM blob b LEFT JOIN blob_inline i ON i.hash = b.hash
WHERE b.hash = ?
