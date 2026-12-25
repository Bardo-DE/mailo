UPDATE contact_source SET claimed_till = ?
WHERE id = ? AND (claimed_till IS NULL OR claimed_till <= ?)
