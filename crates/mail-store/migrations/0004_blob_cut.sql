-- The long base64 parts cut out of a blob (`blob::put`): the blob's kept bytes are the bytes as
-- put without them, and each is put back at `at` of the kept bytes as the base64 of the blob
-- `part`, in lines of `width` characters ending in CRLF (`crlf`) or LF, the last ended too when
-- `tail`. A part is a blob of its own, so the same file in two messages is kept once.
CREATE TABLE blob_cut (
  hash  BLOB NOT NULL REFERENCES blob(hash) ON DELETE CASCADE,
  at    INTEGER NOT NULL CHECK (at >= 0),
  part  BLOB NOT NULL REFERENCES blob(hash) ON DELETE RESTRICT,
  width INTEGER NOT NULL CHECK (width > 0),
  crlf  INTEGER NOT NULL CHECK (crlf IN (0,1)),
  tail  INTEGER NOT NULL CHECK (tail IN (0,1)),
  PRIMARY KEY (hash, at)
) STRICT;
CREATE INDEX blob_cut_part ON blob_cut(part);
