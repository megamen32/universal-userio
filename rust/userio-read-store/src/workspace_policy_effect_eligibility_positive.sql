UPDATE main.workspace_events AS e SET eligible=1
WHERE EXISTS (SELECT 1 FROM main.conversations c
 LEFT JOIN main.workspace_chat_rules r ON r.user_id=c.user_id AND r.conversation_id=c.id
 LEFT JOIN main.workspace_exclusions x ON x.user_id=c.user_id AND x.conversation_id=c.id
 LEFT JOIN main.workspace_policy_defaults d ON d.user_id=c.user_id AND d.conversation_kind=c.conversation_kind
 WHERE c.user_id=e.user_id AND c.id=e.conversation_id
   AND x.conversation_id IS NULL
   AND (r.action='allow' OR (COALESCE(r.action,'inherit')='inherit'
       AND COALESCE(d.enabled, CASE WHEN c.conversation_kind='direct' THEN 1 ELSE 0 END)=1)))
