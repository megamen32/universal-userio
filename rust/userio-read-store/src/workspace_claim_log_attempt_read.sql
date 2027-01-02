SELECT id,event_seq,worker_id,action,at,detail
FROM main.workspace_claim_log WHERE user_id=?1 AND event_seq=?2
ORDER BY id
