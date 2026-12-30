SELECT job_id,conversation_id,event_seq,triage_request_id,actor,source,account_ref,peer_id,message_id,attempt,status,created_at,updated_at,parent_job_id,session_id,session_url,result_text,last_error,worker_id
FROM conversation_secretary_jobs WHERE user_id=?1 AND status=?2
ORDER BY created_at LIMIT ?3
