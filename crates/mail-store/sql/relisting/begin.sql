INSERT OR IGNORE INTO relisting (folder, message)
SELECT folder, message FROM remote_graph WHERE folder = ? AND message IS NOT NULL
