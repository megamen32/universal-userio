SELECT x.conversation_id,x.source,c.sender AS chat_name,x.reason,
       x.created_at,x.updated_at
FROM main.workspace_exclusions AS x
LEFT JOIN main.conversations AS c ON c.user_id=x.user_id
  AND c.id=x.conversation_id
WHERE x.user_id=?1
ORDER BY x.updated_at DESC,x.conversation_id
