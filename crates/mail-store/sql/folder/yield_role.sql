-- A picked folder that is listed again takes its role back from the one that played it meanwhile.
UPDATE folder SET role = NULL
WHERE account = ?1 AND role_picked = 0
  AND role = (SELECT role FROM folder WHERE account = ?1 AND path = ?2 AND role_picked = 1)
