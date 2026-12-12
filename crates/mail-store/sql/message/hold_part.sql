UPDATE attachment SET blob = ?3, remote_section = NULL, size = ?4
WHERE message = ?1 AND remote_section = ?2
