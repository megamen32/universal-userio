UPDATE main.workspace_events SET eligible=0
WHERE EXISTS (SELECT 1 FROM main.conversations c
 WHERE c.user_id=workspace_events.user_id AND c.id=workspace_events.conversation_id
   AND c.conversation_kind!='direct')
