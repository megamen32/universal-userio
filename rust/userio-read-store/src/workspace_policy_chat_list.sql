SELECT c.id AS conversation_id,c.source,c.account_ref,c.peer_id,c.sender AS chat_name,
       c.conversation_kind,
       CASE WHEN x.conversation_id IS NOT NULL THEN 'ignore'
            ELSE COALESCE(r.action,'inherit') END AS action,
       COALESCE(r.reason,x.reason,'') AS reason
FROM main.conversations c
LEFT JOIN main.workspace_chat_rules r
  ON r.user_id=c.user_id AND r.conversation_id=c.id
LEFT JOIN main.workspace_exclusions x
  ON x.user_id=c.user_id AND x.conversation_id=c.id
WHERE c.user_id=?1
  AND (?2='' OR c.source=?2)
  AND (?3='' OR c.account_ref=?3)
  AND (?4='' OR c.peer_id=?4)
  AND (?5='' OR c.conversation_kind=?5)
  AND (?6 IS NULL OR c.sender LIKE ?6 OR c.peer_id LIKE ?6)
  AND (?7='' OR CASE WHEN x.conversation_id IS NOT NULL THEN 'ignore'
                     ELSE COALESCE(r.action,'inherit') END=?7)
  AND NOT EXISTS (SELECT 1 FROM main.phone_conversation_aliases a
                  WHERE a.user_id=c.user_id AND a.old_id=c.id)
ORDER BY c.updated_at DESC,c.id LIMIT ?8 OFFSET ?9
