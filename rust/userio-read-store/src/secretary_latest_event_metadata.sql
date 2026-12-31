SELECT e.seq,e.message_id,e.source,m.received_at,m.conversation_id
FROM main.workspace_events e
JOIN main.messages m ON m.user_id=e.user_id AND m.source=e.source
 AND m.message_id=e.message_id
WHERE e.user_id=?1 AND e.conversation_id=?2
 AND m.direction='incoming' AND m.deleted_at IS NULL
ORDER BY m.received_at DESC,m.rowid DESC LIMIT 1
