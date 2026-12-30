-- The role the server gave a folder, unless the person picked it for another or another folder
-- already has it.
UPDATE folder SET role = ?1
WHERE account = ?2 AND path = ?3 AND role_picked = 0
  AND NOT EXISTS (SELECT 1 FROM folder WHERE account = ?2 AND role = ?1 AND listed = 1)
