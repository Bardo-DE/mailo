-- The messages reported as phishing. A reported message keeps its links and remote pictures off
-- wherever it is filed, so this is apart from the role that says it is in Spam.
CREATE TABLE phishing_report (
  message BLOB PRIMARY KEY REFERENCES message(id) ON DELETE CASCADE
) STRICT;
