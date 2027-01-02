SELECT EXISTS(SELECT 1 FROM main.messages WHERE user_id=?1 COLLATE BINARY
AND conversation_id=?2 COLLATE BINARY AND rowid<=?3 AND deleted_at IS NULL
AND (received_at,rowid)>(SELECT received_at,rowid FROM main.messages WHERE user_id=?1 COLLATE BINARY AND rowid=?4))
