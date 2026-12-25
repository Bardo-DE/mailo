UPDATE thread
SET message_count = a.message_count,
    unread_count = a.unread_count,
    starred_count = a.starred_count,
    attached_count = a.attached_count,
    last_date = a.last_date,
    newest = a.newest,
    oldest = a.oldest,
    subject = a.subject,
    sort_subject = ?2,
    sort_sender = ?3,
    size = a.size,
    flag_hue = a.flag_hue,
    reply_marks = coalesce(a.reply_marks, 0)
FROM (
  SELECT count(*) AS message_count,
         coalesce(sum(m.read = 0), 0) AS unread_count,
         coalesce(sum(m.starred), 0) AS starred_count,
         (SELECT count(*)
            FROM message y JOIN attachment x ON x.message = y.id
           WHERE y.thread = ?1 AND x.inline = 0) AS attached_count,
         max(m.date) AS last_date,
         (SELECT id FROM message WHERE thread = ?1 ORDER BY date DESC, id DESC LIMIT 1) AS newest,
         (SELECT id FROM message WHERE thread = ?1 ORDER BY date, id LIMIT 1) AS oldest,
         (SELECT subject FROM message WHERE thread = ?1 ORDER BY date, id LIMIT 1) AS subject,
         (SELECT size FROM message WHERE thread = ?1 ORDER BY date DESC, id DESC LIMIT 1) AS size,
         (SELECT flag_hue FROM message
           WHERE thread = ?1 AND starred = 1 ORDER BY date DESC, id DESC LIMIT 1) AS flag_hue,
         (SELECT reply_marks FROM message
           WHERE thread = ?1 AND reply_marks <> 0
           ORDER BY date DESC, id DESC LIMIT 1) AS reply_marks
    FROM message m
   WHERE m.thread = ?1
) AS a
WHERE thread.id = ?1
