SELECT 1 FROM drafts WHERE user_id=?1 AND conversation_id=?2 AND status IN ('sending','delivery_unknown') LIMIT 1
