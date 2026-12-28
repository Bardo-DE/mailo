-- A temporary trigger lives on the writing connection, the only one that writes, and goes with it.
CREATE TEMP TRIGGER refuse_draft_ends BEFORE UPDATE ON main.draft
WHEN NEW.state IN ('sent', 'failed')
BEGIN SELECT RAISE(ABORT, 'draft writes refused'); END
