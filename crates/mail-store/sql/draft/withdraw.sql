-- What is queued under a draft's id: its submission and its upload, with or without a draft row.
DELETE FROM outbox WHERE draft = ?
