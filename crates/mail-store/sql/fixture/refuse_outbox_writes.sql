-- A temporary trigger lives on the writing connection, the only one that writes, and goes with it.
CREATE TEMP TRIGGER refuse_outbox_writes BEFORE INSERT ON main.outbox
BEGIN SELECT RAISE(ABORT, 'outbox writes refused'); END
