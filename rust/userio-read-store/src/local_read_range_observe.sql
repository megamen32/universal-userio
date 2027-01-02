SELECT rowid,source,message_id,received_at,direction,seen_at,provider_read
FROM main.messages WHERE user_id=?1 AND conversation_id=?2
 AND deleted_at IS NULL AND direction!='outgoing'
 AND (received_at<?3 OR (received_at=?3 AND rowid<=?4))
ORDER BY rowid
