SELECT wt.event_seq,wt.status,wt.attempts
FROM main.workspace_triage wt JOIN main.workspace_events we
 ON we.user_id=wt.user_id AND we.seq=wt.event_seq
WHERE wt.user_id=?1 AND we.conversation_id=?2
ORDER BY wt.event_seq DESC LIMIT 1
