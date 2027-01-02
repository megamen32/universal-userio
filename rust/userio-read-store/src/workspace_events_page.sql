SELECT e.seq,e.source,e.message_id,e.conversation_id,
       m.sender,m.body,m.received_at,m.direction,m.sender_is_bot,
       c.route_id,c.account_ref,c.peer_id,c.conversation_kind
FROM workspace_events AS e
JOIN messages AS m ON m.user_id=e.user_id
    AND m.source=e.source AND m.message_id=e.message_id
JOIN conversations AS c ON c.user_id=e.user_id
    AND c.id=e.conversation_id
LEFT JOIN workspace_chat_rules AS wr ON wr.user_id=e.user_id
    AND wr.conversation_id=e.conversation_id
LEFT JOIN workspace_policy_defaults AS wd ON wd.user_id=e.user_id
    AND wd.conversation_kind=c.conversation_kind
WHERE e.user_id=?1 AND e.seq>?2 AND m.direction='incoming' AND e.eligible=1
  AND NOT EXISTS (SELECT 1 FROM workspace_exclusions wx
    WHERE wx.user_id=e.user_id AND wx.conversation_id=e.conversation_id)
  AND (wr.action='allow' OR (wr.action IS NULL AND
    COALESCE(wd.enabled,CASE WHEN c.conversation_kind='direct' THEN 1 ELSE 0 END)=1))
ORDER BY e.seq LIMIT ?3
