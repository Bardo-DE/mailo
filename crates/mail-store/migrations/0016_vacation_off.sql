-- An account whose vacation reply was switched off here and whose server has not been told.
CREATE TABLE vacation_off (
  account TEXT PRIMARY KEY REFERENCES account(id) ON DELETE CASCADE
) STRICT;
