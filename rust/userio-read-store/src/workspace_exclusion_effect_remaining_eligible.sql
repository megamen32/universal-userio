SELECT 1 FROM workspace_events WHERE user_id=?1 AND conversation_id=?2 AND (eligible IS NULL OR eligible<>0) LIMIT 1
