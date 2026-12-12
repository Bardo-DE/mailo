DELETE FROM contact_sent WHERE id = (SELECT min(id) FROM contact_sent WHERE fingerprint = ?)
