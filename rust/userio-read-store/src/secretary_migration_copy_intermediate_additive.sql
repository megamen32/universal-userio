INSERT INTO main.conversation_secretary_jobs
 (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,
  source,account_ref,peer_id,message_id,parent_job_id,attempt,status,
  worker_id,session_id,session_url,result_text,last_error,created_at,updated_at)
SELECT l.user_id,l.job_id,l.conversation_id,l.event_seq,l.triage_request_id,l.actor,
 l.source,l.account_ref,l.peer_id,
 COALESCE(NULLIF(l.message_id,''),(SELECT e.message_id FROM main.workspace_events e
   WHERE e.user_id=l.user_id AND e.seq=l.event_seq),''),
 (SELECT p.job_id FROM main.legacy_conversation_secretary_jobs p
   WHERE p.user_id=l.user_id AND p.conversation_id=l.conversation_id
     AND p.event_seq=l.event_seq AND p.attempt=l.attempt-1),
 l.attempt,l.status,l.worker_id,l.session_id,l.session_url,l.result_text,
 l.last_error,l.created_at,l.updated_at
FROM main.legacy_conversation_secretary_jobs l
