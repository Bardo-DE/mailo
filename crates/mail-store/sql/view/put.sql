INSERT INTO saved_view (id, view, position)
VALUES (?, ?, (SELECT coalesce(max(position), 0) + 1 FROM saved_view))
ON CONFLICT (id) DO UPDATE SET view = excluded.view
