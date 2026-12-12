-- A message moved on the server to no known address: looked for afresh, in the folder it was filed into.
INSERT INTO unplaced (message, folder) VALUES (?, ?)
ON CONFLICT (message) DO UPDATE SET folder = excluded.folder, syncs = 0, passes = 0
