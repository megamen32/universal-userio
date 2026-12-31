SELECT event_seq,worker_id,status,lease_expires_at,attempts,
       claimed_at,updated_at,completed_at,last_error
FROM main.workspace_claims WHERE user_id=?1 AND event_seq=?2
