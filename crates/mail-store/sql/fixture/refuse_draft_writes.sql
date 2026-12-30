-- A temporary trigger lives on the writing connection, the only one that writes, and goes with it.
CREATE TEMP TRIGGER refuse_draft_writes BEFORE UPDATE ON main.draft
BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;
