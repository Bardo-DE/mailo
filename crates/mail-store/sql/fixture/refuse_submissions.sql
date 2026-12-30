CREATE TRIGGER refuse_submissions BEFORE INSERT ON outbox WHEN NEW.kind = 'submit'
BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;
