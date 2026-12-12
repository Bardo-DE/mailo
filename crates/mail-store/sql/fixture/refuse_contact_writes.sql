-- A temporary trigger lives on the writing connection, the only one that writes, and goes with it.
CREATE TEMP TRIGGER refuse_contact_writes BEFORE INSERT ON main.contact
BEGIN SELECT RAISE(ABORT, 'contact writes refused'); END
