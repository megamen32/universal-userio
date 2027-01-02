SELECT user_id,source,message_id,conversation_id,seen_at FROM main.messages
WHERE user_id=?1 AND source=?2 AND message_id=?3 LIMIT 2
