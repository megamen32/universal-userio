SELECT event_seq,status,attempt,created_at,updated_at
FROM main.conversation_secretary_jobs
WHERE user_id=?1 AND conversation_id=?2
ORDER BY created_at DESC,event_seq DESC,attempt DESC LIMIT 1
