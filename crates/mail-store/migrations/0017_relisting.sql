-- Messages a folder held when the server forgot where its listing had got to, until the folder
-- has been listed again from the start.
CREATE TABLE relisting (
  folder  INTEGER NOT NULL REFERENCES folder(id) ON DELETE CASCADE,
  message BLOB NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  PRIMARY KEY (folder, message)
) STRICT;
CREATE INDEX relisting_message ON relisting(message);
