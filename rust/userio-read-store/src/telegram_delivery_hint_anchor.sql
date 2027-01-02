SELECT message_id FROM messages WHERE user_id=?1 AND conversation_id=?2
  AND source='telegram' AND received_at>?3 AND deleted_at IS NULL
ORDER BY received_at,message_id LIMIT 1
