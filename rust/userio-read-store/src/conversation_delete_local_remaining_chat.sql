SELECT 1 FROM workspace_events WHERE user_id=?1 AND conversation_id=?2 UNION ALL
SELECT 1 FROM drafts WHERE user_id=?1 AND conversation_id=?2 UNION ALL
SELECT 1 FROM poll_observations_v1 WHERE user_id=?1 AND conversation_id=?2 UNION ALL
SELECT 1 FROM messages WHERE user_id=?1 AND conversation_id=?2 UNION ALL
SELECT 1 FROM conversation_summaries WHERE user_id=?1 AND conversation_id=?2 UNION ALL
SELECT 1 FROM workspace_exclusions WHERE user_id=?1 AND conversation_id=?2 UNION ALL
SELECT 1 FROM workspace_chat_rules WHERE user_id=?1 AND conversation_id=?2 UNION ALL
SELECT 1 FROM conversations WHERE user_id=?1 AND id=?2 LIMIT 1
