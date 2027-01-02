SELECT body FROM main.messages WHERE user_id=?1 COLLATE BINARY
AND conversation_id=?2 COLLATE BINARY AND rowid=?3 AND source=?4 COLLATE BINARY
AND message_id=?5 COLLATE BINARY AND deleted_at IS NULL
