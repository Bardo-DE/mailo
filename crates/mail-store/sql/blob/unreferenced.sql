SELECT hash, size FROM blob
WHERE stored_at < ?
  AND NOT EXISTS (SELECT 1 FROM message WHERE raw = blob.hash)
  AND NOT EXISTS (SELECT 1 FROM attachment WHERE blob = blob.hash)
  AND NOT EXISTS (SELECT 1 FROM draft_attachment WHERE blob = blob.hash)
  AND NOT EXISTS (SELECT 1 FROM draft_original WHERE html = blob.hash)
  AND NOT EXISTS (SELECT 1 FROM draft_original_picture WHERE blob = blob.hash)
  AND NOT EXISTS (SELECT 1 FROM template_attachment WHERE blob = blob.hash)
  AND NOT EXISTS (SELECT 1 FROM outbox WHERE raw = blob.hash)
  AND NOT EXISTS (SELECT 1 FROM outbox_blob WHERE blob = blob.hash)
  AND NOT EXISTS (SELECT 1 FROM blob_cut WHERE part = blob.hash)
