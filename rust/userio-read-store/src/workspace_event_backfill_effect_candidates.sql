SELECT m.user_id,m.source,m.message_id,m.conversation_id,
 CASE
   WHEN x.conversation_id IS NOT NULL OR r.action='ignore' THEN 0
   WHEN r.action='allow' THEN 1
   WHEN COALESCE(d.enabled, CASE WHEN c.conversation_kind='direct' THEN 1 ELSE 0 END)=1 THEN 1
   ELSE 0
 END
FROM main.messages m
JOIN main.conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
LEFT JOIN main.workspace_exclusions x ON x.user_id=c.user_id AND x.conversation_id=c.id
LEFT JOIN main.workspace_chat_rules r ON r.user_id=c.user_id AND r.conversation_id=c.id
LEFT JOIN main.workspace_policy_defaults d ON d.user_id=c.user_id AND d.conversation_kind=c.conversation_kind
WHERE m.direction='incoming' ORDER BY m.received_at,m.rowid
