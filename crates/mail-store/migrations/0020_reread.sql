-- A message whose bytes are to be read again, because what was made of them was wrong or is not
-- there: a name or a subject with letters lost to a charset its reader did not know, or no words at
-- all, as of mail that is HTML alone. Whoever reads the bytes clears it.
ALTER TABLE message ADD COLUMN reread INTEGER NOT NULL DEFAULT 0 CHECK (reread IN (0,1));
UPDATE message SET reread = 1
WHERE raw IS NOT NULL
  AND (trim(coalesce(body_text, ''), char(9, 10, 13, 32)) = ''
    OR instr(body_text, char(65533)) > 0
    OR instr(subject, char(65533)) > 0
    OR instr(coalesce(from_name, ''), char(65533)) > 0
    OR EXISTS (SELECT 1 FROM message_address a
               WHERE a.message = message.id AND instr(coalesce(a.name, ''), char(65533)) > 0));
CREATE INDEX message_reread ON message(id) WHERE reread = 1;

-- A contact's name learned that way is forgotten: the next message from them teaches it again.
UPDATE contact SET name = NULL, name_rank = 'unnamed', name_at = NULL
WHERE name_rank = 'received' AND instr(coalesce(name, ''), char(65533)) > 0;
