-- Short text may only stand in for a message that is written in HTML ("EDM HTML"), and was kept as
-- all it says. Read again, it gives way to the words of the HTML where those say far more.
UPDATE message SET reread = 1
WHERE raw IS NOT NULL AND length(body_text) < 400;
