-- A role given back plays the folder the server called by it, if there is one.
UPDATE folder SET role = ?1
WHERE account = ?2 AND role_picked = 0
  AND path = (SELECT path FROM folder
              WHERE account = ?2 AND special_use = ?3 AND role IS NULL AND role_picked = 0
                AND listed = 1
              ORDER BY path LIMIT 1)
  AND NOT EXISTS (SELECT 1 FROM folder WHERE account = ?2 AND role = ?1 AND listed = 1)
